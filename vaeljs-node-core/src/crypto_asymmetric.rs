//! Bounded asymmetric primitives for both Node compatibility adapters.
//!
//! Keys cross the engine boundary as canonical PKCS#8 or SPKI; no global
//! key table or engine-specific handles are needed. JS owns usage policy.

use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, BlockSizeUser, KeyInit, consts::U16};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use getrandom::SysRng;
use p256::elliptic_curve::sec1::ToSec1Point;
use pkcs8::der::{
    Decode, Encode, SecretDocument,
    asn1::{BitStringRef, ObjectIdentifier, OctetStringRef, UintRef},
    pem::LineEnding,
};
use pkcs8::spki::{AlgorithmIdentifierRef, SubjectPublicKeyInfoRef};
use pkcs8::{
    DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, PrivateKeyInfoRef,
};
use rsa::{
    BoxedUint, Oaep, Pkcs1v15Encrypt, Pkcs1v15Sign, PrivateKey as RsaPrivateKey, Pss,
    PublicKey as RsaPublicKey,
    pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPrivateKey, EncodeRsaPublicKey},
    traits::{PrivateKeyParts, PublicKeyParts},
};
use serde_json::{Value, json};
use sha2::Digest;
use signature::hazmat::{PrehashSigner, PrehashVerifier};
use subtle::{Choice, ConstantTimeEq};
use zeroize::{Zeroize, Zeroizing};

/// Maximum encoded key size, in bytes.
pub const MAX_KEY: usize = 16 * 1024;
/// Maximum operation input size, in bytes.
pub const MAX_DATA: usize = 64 * 1024 * 1024;
const MAX_RSA_BYTES: usize = 1024;
const X25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.110");
const ED25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const RSA_PSS: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.10");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");
const P521: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.35");

/// Failure at the shared asymmetric primitive boundary.
#[derive(Debug, thiserror::Error)]
pub enum AsymmetricError {
    /// The requested combination is not supported.
    #[error("unsupported asymmetric operation, key type, format or parameters")]
    Unsupported,
    /// Key material is malformed or inconsistent.
    #[error("invalid asymmetric key or encoding")]
    Key,
    /// The cryptographic primitive failed.
    #[error("asymmetric operation failed")]
    Operation,
    /// A configured input or generation limit was exceeded.
    #[error("asymmetric input exceeds the permitted size")]
    Limit,
}

use AsymmetricError::{Key as InvalidKey, Limit, Operation, Unsupported};
impl AsymmetricError {
    /// Stable code consumed by the shared JavaScript compatibility layer.
    pub fn code(&self) -> &'static str {
        match self {
            Unsupported => "ERR_CRYPTO_UNSUPPORTED_OPERATION",
            InvalidKey => "ERR_CRYPTO_INVALID_KEY_OBJECT",
            Operation => "ERR_CRYPTO_OPERATION_FAILED",
            Limit => "ERR_OUT_OF_RANGE",
        }
    }
}
type Result<T> = std::result::Result<T, AsymmetricError>;
type Bytes = Zeroizing<Vec<u8>>;

fn key_ok<T, E>(result: std::result::Result<T, E>) -> Result<T> {
    result.map_err(|_| InvalidKey)
}

fn op_ok<T, E>(result: std::result::Result<T, E>) -> Result<T> {
    result.map_err(|_| Operation)
}

fn bytes(value: &[u8]) -> Bytes {
    Zeroizing::new(value.to_vec())
}

fn text<'a>(options: &'a Value, member: &str) -> Result<&'a str> {
    options[member].as_str().ok_or(Unsupported)
}

macro_rules! curves {
    ($macro:ident) => {
        $macro! {
            (NistP256, p256, P256, "P-256", "prime256v1", 32),
            (NistP384, p384, P384, "P-384", "secp384r1", 48),
            (NistP521, p521, P521, "P-521", "secp521r1", 66),
        }
    };
}

macro_rules! key_types {
    ($(($variant:ident,$curve:ident,$oid:ident,$name:literal,$node:literal,$size:literal),)*) => {
        enum Key {
            Rsa(Part<RsaPrivateKey, RsaPublicKey>, PssPolicy),
            $($variant(Part<$curve::SecretKey, $curve::PublicKey>),)*
            Ed(Part<ed25519_dalek::SigningKey, ed25519_dalek::VerifyingKey>),
            X(Part<x25519_dalek::StaticSecret, x25519_dalek::PublicKey>),
        }

        impl Key {
            fn is_private(&self) -> bool {
                match self {
                    Self::Rsa(part, _) => part.is_private(),
                    $(Self::$variant(part) => part.is_private(),)*
                    Self::Ed(part) => part.is_private(),
                    Self::X(part) => part.is_private(),
                }
            }

            fn public(&self) -> Self {
                match self {
                    Self::Rsa(p, policy) => Self::Rsa(Part::Public(p.to_public(|key| RsaPublicKey::from(key))), *policy),
                    $(Self::$variant(p) => Self::$variant(Part::Public(p.to_public($curve::SecretKey::public_key))),)*
                    Self::Ed(p) => Self::Ed(Part::Public(p.to_public(ed25519_dalek::SigningKey::verifying_key))),
                    Self::X(p) => Self::X(Part::Public(p.to_public(|key| x25519_dalek::PublicKey::from(key)))),
                }
            }

            fn generate(options: &Value) -> Result<Self> {
                Ok(match text(options, "kind")? {
                    "rsa" | "rsa-pss" => {
                        let bits = options["bits"].as_u64().filter(|n| (1024..=(MAX_RSA_BYTES * 8) as u64).contains(n)).ok_or(Limit)? as usize;
                        let e = options["exponent"].as_u64().filter(|n| matches!(n, 3 | 65537)).ok_or(Unsupported)?;
                        let policy = if options["kind"] == "rsa-pss" { PssPolicy::generate(options)? } else { PssPolicy::Rsa };
                        if !policy.fits_modulus(bits) { return Err(Operation); }
                        let k = op_ok(RsaPrivateKey::new_with_exp(&mut SysRng, bits, BoxedUint::from(e)))?;
                        if !policy.fits_modulus(modulus_bits(&k)) { return Err(Operation); }
                        Self::Rsa(Part::Private(k), policy)
                    }
                    $($name => {
                        let mut scalar = Zeroizing::new([0u8; $size]);
                        let secret = loop {
                            op_ok(getrandom::fill(scalar.as_mut()))?;
                            if $size == 66 { scalar[0] &= 1; }
                            if let Ok(secret) = $curve::SecretKey::from_slice(scalar.as_ref()) { break secret; }
                        };
                        Self::$variant(Part::Private(secret))
                    },)*
                    "Ed25519" => Self::seed("Ed25519", random_32()?.as_ref())?,
                    "X25519" => Self::X(Part::Private(x25519_dalek::StaticSecret::from(*random_32()?))),
                    _ => return Err(Unsupported),
                })
            }

            fn raw(kind: &str, data: &[u8]) -> Result<Self> {
                Ok(match kind {
                    $($name => Self::$variant(Part::Public(key_ok($curve::PublicKey::from_sec1_bytes(data))?)),)*
                    "Ed25519" => {
                        let key = key_ok(ed25519_dalek::VerifyingKey::from_bytes(key_ok(data.try_into())?))?;
                        if key.is_weak() { return Err(InvalidKey); }
                        Self::Ed(Part::Public(key))
                    }
                    "X25519" => Self::X(Part::Public(x25519_dalek::PublicKey::from(<[u8; 32]>::try_from(data).map_err(|_| InvalidKey)?))),
                    _ => return Err(Unsupported),
                })
            }

            fn from_der(format: &str, data: &[u8], kind: &str) -> Result<Self> {
                Ok(match format {
                    "pkcs8" => {
                        let info = key_ok(PrivateKeyInfoRef::from_der(data))?;
                        let key = if info.algorithm.oid == EC {
                            match curve_oid(info.algorithm)? {
                                $($oid => Self::$variant(Part::Private(key_ok($curve::SecretKey::from_pkcs8_der(data))?)),)*
                                _ => return Err(Unsupported),
                            }
                        } else {
                            match info.algorithm.oid {
                                RSA | RSA_PSS => {
                                    let key = rsa_private(info.private_key.as_bytes())?;
                                    let policy = PssPolicy::decode(info.algorithm, modulus_bits(&key))?;
                                    Self::Rsa(Part::Private(key), policy)
                                }
                                ED25519 | X25519 => {
                                    if info.algorithm.parameters.is_some() { return Err(InvalidKey); }
                                    let seed: &OctetStringRef = key_ok(Decode::from_der(info.private_key.as_bytes()))?;
                                    let kind = if info.algorithm.oid == ED25519 {"Ed25519"} else {"X25519"};
                                    Self::seed(kind, seed.as_bytes())?
                                }
                                _ => return Err(Unsupported),
                            }
                        };
                        if let Some(public) = info.public_key {
                            let declared = spki(info.algorithm.oid, info.algorithm.parameters, public.as_bytes().ok_or(InvalidKey)?)?;
                            let normalized = Self::from_der("spki", &declared, "")?.encode("spki")?;
                            if *normalized != *key.public().encode("spki")? { return Err(InvalidKey); }
                        }
                        key
                    }
                    "spki" => {
                        let info = key_ok(SubjectPublicKeyInfoRef::from_der(data))?;
                        let raw = info.subject_public_key.as_bytes().ok_or(InvalidKey)?;
                        match info.algorithm.oid {
                            RSA | RSA_PSS => {
                                let key = rsa_public(raw)?;
                                let policy = PssPolicy::decode(info.algorithm, modulus_bits(&key))?;
                                Self::Rsa(Part::Public(key), policy)
                            }
                            EC => match curve_oid(info.algorithm)? {
                                $($oid => Self::$variant(Part::Public(key_ok($curve::PublicKey::from_public_key_der(data))?)),)*
                                _ => return Err(Unsupported),
                            },
                            ED25519 | X25519 => {
                                if info.algorithm.parameters.is_some() { return Err(InvalidKey); }
                                Self::raw(if info.algorithm.oid == ED25519 {"Ed25519"} else {"X25519"}, raw)?
                            }
                            _ => return Err(Unsupported),
                        }
                    }
                    "pkcs1" => match rsa_public(data) {
                        Ok(key) => Self::Rsa(Part::Public(key), PssPolicy::Rsa),
                        Err(_) => Self::Rsa(Part::Private(rsa_private(data)?), PssPolicy::Rsa),
                    },
                    "sec1" => match sec1_oid(data)? {
                        $($oid => Self::$variant(Part::Private(key_ok($curve::SecretKey::from_sec1_der(data))?)),)*
                        _ => return Err(Unsupported),
                    },
                    "raw" => Self::raw(kind, data)?,
                    _ => return Err(Unsupported),
                })
            }

            fn details(&self) -> Value {
                let (kind, details) = match self {
                    Self::Rsa(part, policy) => {
                        let public: &dyn PublicKeyParts = match part {
                            Part::Private(k) => k,
                            Part::Public(k) => k,
                        };
                        let mut details = json!({
                            "modulusLength": modulus_bits(public),
                            "publicExponent": exponent(public.e()),
                        });
                        if let PssPolicy::Restricted { hash, salt } = policy {
                            details["hashAlgorithm"] = json!(hash.name());
                            details["mgf1HashAlgorithm"] = json!(hash.name());
                            details["saltLength"] = json!(salt);
                        }
                        (if matches!(policy, PssPolicy::Rsa) { "rsa" } else { "rsa-pss" }, details)
                    }
                    $(Self::$variant(_) => ($name, json!({"namedCurve": $node})),)*
                    Self::Ed(_) => ("Ed25519", json!({})),
                    Self::X(_) => ("X25519", json!({})),
                };
                json!({"kind": kind, "type": if self.is_private() {"private"} else {"public"}, "details": details})
            }

            fn raw_public(&self) -> Result<Bytes> {
                Ok(match self {
                    $(Self::$variant(Part::Public(key)) => bytes(key.to_sec1_point(false).as_bytes()),)*
                    Self::Ed(Part::Public(key)) => bytes(key.as_bytes()),
                    Self::X(Part::Public(key)) => bytes(key.as_bytes()),
                    _ => return Err(Unsupported),
                })
            }

            fn encode(&self, format: &str) -> Result<Bytes> {
                match (self, format) {
                    (_, "raw") => self.raw_public(),
                    (_, "jwk") => self.export_jwk(),
                    (Self::Rsa(part, policy), _) => rsa_encode(part, *policy, format),
                    $(
                        (Self::$variant(Part::Private(k)), "pkcs8") => Ok(bytes(key_ok(k.to_pkcs8_der())?.as_bytes())),
                        (Self::$variant(Part::Private(k)), "sec1") => key_ok(k.to_sec1_der()),
                        (Self::$variant(Part::Public(k)), "spki") => Ok(bytes(key_ok(k.to_public_key_der())?.as_bytes())),
                    )*
                    (Self::Ed(Part::Private(k)), "pkcs8") => okp_private(ED25519, k.as_bytes()),
                    (Self::Ed(Part::Public(k)), "spki") => spki(ED25519, None, k.as_bytes()),
                    (Self::X(Part::Private(k)), "pkcs8") => okp_private(X25519, k.as_bytes()),
                    (Self::X(Part::Public(k)), "spki") => spki(X25519, None, k.as_bytes()),
                    _ => Err(Unsupported),
                }
            }

            fn import_jwk(data: &[u8]) -> Result<Self> {
                let jwk = Jwk(key_ok(serde_json::from_slice(data))?);
                let private = jwk.0.get("d").is_some();
                Ok(match jwk.0["kty"].as_str() {
                    Some("RSA") => rsa_jwk(&jwk, private)?,
                    Some("EC") => match jwk.0["crv"].as_str() {
                        $(Some($name) => {
                            let x = jwk.field("x", $size)?;
                            let y = jwk.field("y", $size)?;
                            if x.len() != $size || y.len() != $size { return Err(InvalidKey); }
                            let mut point = vec![4];
                            point.extend_from_slice(&x);
                            point.extend_from_slice(&y);
                            let public = key_ok($curve::PublicKey::from_sec1_bytes(&point))?;
                            let part = if private {
                                let d = jwk.field("d", $size)?;
                                if d.len() != $size { return Err(InvalidKey); }
                                let secret = key_ok($curve::SecretKey::from_slice(&d))?;
                                if secret.public_key() != public { return Err(InvalidKey); }
                                Part::Private(secret)
                            } else { Part::Public(public) };
                            Self::$variant(part)
                        },)*
                        _ => return Err(Unsupported),
                    },
                    Some("OKP") => {
                        let kind = text(&jwk.0, "crv")?;
                        let x = jwk.field("x", 32)?;
                        if private {
                            let d = jwk.field("d", 32)?;
                            let expected = Self::seed(kind, &d)?.public().raw_public()?;
                            if x.as_slice() != expected.as_slice() { return Err(InvalidKey); }
                            Self::seed(kind, &d)?
                        } else { Self::raw(kind, &x)? }
                    }
                    _ => return Err(InvalidKey),
                })
            }

            fn export_jwk(&self) -> Result<Bytes> {
                match self {
                    Self::Rsa(part, PssPolicy::Rsa) => rsa_export_jwk(part),
                    Self::Rsa(..) => Err(Unsupported),
                    $(Self::$variant(part) => {
                        let (point, private) = match part {
                            Part::Private(k) => (k.public_key().to_sec1_point(false), Some(Zeroizing::new(k.to_bytes()))),
                            Part::Public(k) => (k.to_sec1_point(false), None),
                        };
                        let mut jwk = Jwk(json!({
                            "kty": "EC", "crv": $name,
                            "x": URL_SAFE_NO_PAD.encode(point.x().ok_or(InvalidKey)?),
                            "y": URL_SAFE_NO_PAD.encode(point.y().ok_or(InvalidKey)?),
                        }));
                        if let Some(secret) = private { jwk.set("d", secret.as_slice()); }
                        jwk.encode()
                    },)*
                    Self::Ed(part) => match part {
                        Part::Private(k) => okp_jwk("Ed25519", k.verifying_key().as_bytes(), Some(k.as_bytes())),
                        Part::Public(k) => okp_jwk("Ed25519", k.as_bytes(), None),
                    },
                    Self::X(part) => match part {
                        Part::Private(k) => okp_jwk("X25519", x25519_dalek::PublicKey::from(k).as_bytes(), Some(k.as_bytes())),
                        Part::Public(k) => okp_jwk("X25519", k.as_bytes(), None),
                    },
                }
            }

            fn sign(&self, options: &Value, input: &[u8]) -> Result<Bytes> {
                Ok(match self {
                    Self::Rsa(Part::Private(k), policy) => rsa_sign(k, *policy, options, input)?,
                    $(Self::$variant(Part::Private(k)) => {
                        let hash = if prehashed(options) { bytes(input) } else { Hash::from_options(options)?.digest(input) };
                        let signer = key_ok($curve::ecdsa::SigningKey::from_slice(Zeroizing::new(k.to_bytes()).as_slice()))?;
                        let sig: $curve::ecdsa::Signature = op_ok(signer.sign_prehash(&hash))?;
                        if options["der"] == true { bytes(sig.to_der().as_bytes()) } else { bytes(&sig.to_bytes()) }
                    },)*
                    Self::Ed(Part::Private(k)) if options["hash"].is_null() => bytes(&signature::Signer::sign(k, input).to_bytes()),
                    _ => return Err(Unsupported),
                })
            }

            fn verify(&self, options: &Value, input: &[u8], sig: &[u8]) -> Result<bool> {
                Ok(match self {
                    Self::Rsa(Part::Public(k), policy) => rsa_verify(k, *policy, options, input, sig)?,
                    $(Self::$variant(Part::Public(k)) => {
                        let hash = if prehashed(options) { bytes(input) } else { Hash::from_options(options)?.digest(input) };
                        let verifier = key_ok($curve::ecdsa::VerifyingKey::from_sec1_bytes(k.to_sec1_point(false).as_bytes()))?;
                        let sig = if options["der"] == true { $curve::ecdsa::Signature::from_der(sig) } else { $curve::ecdsa::Signature::from_slice(sig) };
                        sig.is_ok_and(|sig| verifier.verify_prehash(&hash, &sig).is_ok())
                    },)*
                    Self::Ed(Part::Public(k)) if options["hash"].is_null() =>
                        ed25519_dalek::Signature::from_slice(sig).is_ok_and(|sig| k.verify_strict(input, &sig).is_ok()),
                    _ => return Err(Unsupported),
                })
            }

            fn derive(&self, peer: &Self) -> Result<Bytes> {
                match (self, peer) {
                    $((Self::$variant(Part::Private(k)), Self::$variant(Part::Public(p))) =>
                        Ok(bytes($curve::ecdh::diffie_hellman(k.to_nonzero_scalar(), p.as_affine()).raw_secret_bytes())),)*
                    (Self::X(Part::Private(k)), Self::X(Part::Public(p))) => {
                        let shared = k.diffie_hellman(p);
                        if !shared.was_contributory() { return Err(Operation); }
                        Ok(bytes(shared.as_bytes()))
                    }
                    _ => Err(Unsupported),
                }
            }
        }
    }
}

curves!(key_types);

enum Part<Private, Public> {
    Private(Private),
    Public(Public),
}

impl<Private, Public: Clone> Part<Private, Public> {
    fn is_private(&self) -> bool {
        matches!(self, Self::Private(_))
    }

    fn to_public(&self, derive: impl FnOnce(&Private) -> Public) -> Public {
        match self {
            Self::Public(key) => key.clone(),
            Self::Private(key) => derive(key),
        }
    }
}

fn random_32() -> Result<Zeroizing<[u8; 32]>> {
    let mut result = Zeroizing::new([0; 32]);
    op_ok(getrandom::fill(result.as_mut()))?;
    Ok(result)
}

fn curve_oid(alg: AlgorithmIdentifierRef<'_>) -> Result<ObjectIdentifier> {
    key_ok(alg.parameters_oid())
}

fn sec1_oid(data: &[u8]) -> Result<ObjectIdentifier> {
    let key = key_ok(sec1::EcPrivateKey::from_der(data))?;
    key.parameters
        .and_then(|param| param.named_curve())
        .ok_or(InvalidKey)
}

fn encode_secret(value: &impl Encode) -> Result<Bytes> {
    Ok(bytes(key_ok(SecretDocument::encode_msg(value))?.as_bytes()))
}

impl Key {
    fn seed(kind: &str, raw: &[u8]) -> Result<Self> {
        Ok(match kind {
            "Ed25519" => Self::Ed(Part::Private(ed25519_dalek::SigningKey::from_bytes(
                key_ok(raw.try_into())?,
            ))),
            "X25519" => Self::X(Part::Private(x25519_dalek::StaticSecret::from(
                *Zeroizing::new(<[u8; 32]>::try_from(raw).map_err(|_| InvalidKey)?),
            ))),
            _ => return Err(Unsupported),
        })
    }
}

fn spki(
    oid: ObjectIdentifier,
    parameters: Option<pkcs8::der::asn1::AnyRef<'_>>,
    raw: &[u8],
) -> Result<Bytes> {
    let info = SubjectPublicKeyInfoRef {
        algorithm: AlgorithmIdentifierRef { oid, parameters },
        subject_public_key: key_ok(BitStringRef::from_bytes(raw))?,
    };
    encode_secret(&info)
}

fn pkcs8(algorithm: AlgorithmIdentifierRef<'_>, raw: &[u8]) -> Result<Bytes> {
    encode_secret(&PrivateKeyInfoRef::new(
        algorithm,
        key_ok(OctetStringRef::new(raw))?,
    ))
}

fn okp_private(oid: ObjectIdentifier, seed: &[u8]) -> Result<Bytes> {
    let inner = Zeroizing::new(key_ok(
        OctetStringRef::new(seed).and_then(|seed| seed.to_der()),
    )?);
    pkcs8(
        AlgorithmIdentifierRef {
            oid,
            parameters: None,
        },
        &inner,
    )
}

struct Jwk(Value);

impl Jwk {
    fn field(&self, name: &str, max: usize) -> Result<Bytes> {
        let value = self.0[name].as_str().ok_or(InvalidKey)?;
        if value.is_empty() || value.len() > (max * 4).div_ceil(3) {
            return Err(InvalidKey);
        }
        let decoded = Zeroizing::new(key_ok(URL_SAFE_NO_PAD.decode(value))?);
        if decoded.len() > max {
            return Err(InvalidKey);
        }
        Ok(decoded)
    }
    fn set(&mut self, name: &str, value: &[u8]) {
        self.0[name] = Value::String(URL_SAFE_NO_PAD.encode(value));
    }
    fn encode(&self) -> Result<Bytes> {
        Ok(Zeroizing::new(key_ok(serde_json::to_vec(&self.0))?))
    }
}

impl Drop for Jwk {
    fn drop(&mut self) {
        if let Some(fields) = self.0.as_object_mut() {
            for field in ["d", "p", "q", "dp", "dq", "qi"] {
                if let Some(Value::String(mut value)) = fields.remove(field) {
                    value.zeroize();
                }
            }
        }
    }
}

fn okp_jwk(kind: &str, public: &[u8], private: Option<&[u8]>) -> Result<Bytes> {
    let mut jwk = Jwk(json!({"kty": "OKP", "crv": kind, "x": URL_SAFE_NO_PAD.encode(public)}));
    if let Some(private) = private {
        jwk.set("d", private);
    }
    jwk.encode()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

macro_rules! with_hash {
    ($hash:expr, $f:ident) => {
        match $hash {
            Hash::Sha1 => $f!(sha1::Sha1),
            Hash::Sha256 => $f!(sha2::Sha256),
            Hash::Sha384 => $f!(sha2::Sha384),
            Hash::Sha512 => $f!(sha2::Sha512),
        }
    };
}

impl Hash {
    fn from_options(options: &Value) -> Result<Self> {
        Self::parse(text(options, "hash")?)
    }
    fn parse(hash: &str) -> Result<Self> {
        match hash {
            "sha1" => Ok(Self::Sha1),
            "sha256" => Ok(Self::Sha256),
            "sha384" => Ok(Self::Sha384),
            "sha512" => Ok(Self::Sha512),
            _ => Err(Unsupported),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
        }
    }
    fn digest(self, data: &[u8]) -> Bytes {
        macro_rules! digest {
            ($hash:ty) => {
                bytes(&<$hash>::digest(data))
            };
        }
        with_hash!(self, digest)
    }
    fn len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

#[derive(Clone, Copy)]
enum PssPolicy {
    Rsa,
    Unrestricted,
    Restricted { hash: Hash, salt: u8 },
}

impl PssPolicy {
    fn generate(options: &Value) -> Result<Self> {
        if options["hash"].is_null()
            && options["saltLength"].is_null()
            && options["mgf1Hash"].is_null()
        {
            return Ok(Self::Unrestricted);
        }
        let hash = if options["hash"].is_null() {
            Hash::Sha1
        } else {
            Hash::from_options(options)?
        };
        if !options["mgf1Hash"].is_null() && Hash::parse(text(options, "mgf1Hash")?)? != hash {
            return Err(Unsupported);
        }
        let salt = if options["saltLength"].is_null() {
            hash.len() as u8
        } else {
            options["saltLength"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(Unsupported)?
        };
        Ok(Self::Restricted { hash, salt })
    }

    fn fits_modulus(self, bits: usize) -> bool {
        match self {
            Self::Restricted { hash, salt } => usize::from(salt) <= max_pss_salt(bits, hash),
            _ => true,
        }
    }

    fn decode(alg: AlgorithmIdentifierRef<'_>, bits: usize) -> Result<Self> {
        if alg.oid == RSA {
            if alg
                .parameters
                .is_some_and(|p| p != pkcs8::der::asn1::AnyRef::NULL)
            {
                return Err(InvalidKey);
            }
            return Ok(Self::Rsa);
        }
        let Some(params) = alg.parameters else {
            return Ok(Self::Unrestricted);
        };
        let der = key_ok(params.to_der())?;
        let params = key_ok(rsa::pkcs1::RsaPssParamsOwned::from_der(&der))?;
        for hash in [Hash::Sha1, Hash::Sha256, Hash::Sha384, Hash::Sha512] {
            macro_rules! params {
                ($d:ty) => {
                    rsa::pkcs1::RsaPssParamsRef::new::<$d>(params.salt_len)
                };
            }
            let expected = with_hash!(hash, params);
            if params.hash.oid == expected.hash.oid
                && params.hash.parameters.as_ref().is_none_or(|p| p.is_null())
                && params.mask_gen.oid == expected.mask_gen.oid
                && params.mask_gen.parameters.as_ref().is_some_and(|p| {
                    p.oid == expected.hash.oid
                        && p.parameters.as_ref().is_none_or(|param| param.is_null())
                })
                && params.trailer_field == expected.trailer_field
            {
                let policy = Self::Restricted {
                    hash,
                    salt: params.salt_len,
                };
                return if policy.fits_modulus(bits) {
                    Ok(policy)
                } else {
                    Err(InvalidKey)
                };
            }
        }
        Err(Unsupported)
    }

    fn algorithm(self, params: &mut Vec<u8>) -> Result<AlgorithmIdentifierRef<'_>> {
        use pkcs8::der::asn1::AnyRef;
        Ok(match self {
            Self::Rsa => AlgorithmIdentifierRef {
                oid: RSA,
                parameters: Some(AnyRef::NULL),
            },
            Self::Unrestricted => AlgorithmIdentifierRef {
                oid: RSA_PSS,
                parameters: None,
            },
            Self::Restricted { hash, salt } => {
                macro_rules! encode {
                    ($d:ty) => {
                        key_ok(rsa::pkcs1::RsaPssParamsRef::new::<$d>(salt).to_der())?
                    };
                }
                *params = with_hash!(hash, encode);
                AlgorithmIdentifierRef {
                    oid: RSA_PSS,
                    parameters: Some(key_ok(AnyRef::from_der(params))?),
                }
            }
        })
    }
}

fn exponent(e: &BoxedUint) -> u64 {
    match e.to_be_bytes_trimmed_vartime().as_ref() {
        [3] => 3,
        [1, 0, 1] => 65537,
        _ => 0,
    }
}

fn rsa_fields(n: UintRef<'_>, e: UintRef<'_>) -> Result<()> {
    if !(128..=MAX_RSA_BYTES).contains(&n.as_bytes().len())
        || !matches!(e.as_bytes(), [3] | [1, 0, 1])
    {
        return Err(InvalidKey);
    }
    if n.as_bytes().len() == 128 && n.as_bytes()[0] < 128 {
        return Err(InvalidKey);
    }
    Ok(())
}

fn rsa_private(data: &[u8]) -> Result<RsaPrivateKey> {
    let key = key_ok(rsa::pkcs1::RsaPrivateKeyRef::from_der(data))?;
    rsa_fields(key.modulus, key.public_exponent)?;
    if key.other_prime_infos.is_some()
        || [
            key.private_exponent,
            key.prime1,
            key.prime2,
            key.exponent1,
            key.exponent2,
            key.coefficient,
        ]
        .iter()
        .any(|field| field.as_bytes().len() > key.modulus.as_bytes().len())
    {
        return Err(InvalidKey);
    }
    let private = key_ok(RsaPrivateKey::from_pkcs1_der(data))?;
    // The RSA decoder does not use the caller-supplied CRT exponents.
    // Refuse inconsistent encodings instead of silently replacing fields.
    let canonical = key_ok(private.to_pkcs1_der())?;
    if canonical.as_bytes() != data {
        return Err(InvalidKey);
    }
    Ok(private)
}

fn rsa_public(data: &[u8]) -> Result<RsaPublicKey> {
    let key = key_ok(rsa::pkcs1::RsaPublicKeyRef::from_der(data))?;
    rsa_fields(key.modulus, key.public_exponent)?;
    key_ok(RsaPublicKey::from_pkcs1_der(data))
}

fn rsa_encode(
    part: &Part<RsaPrivateKey, RsaPublicKey>,
    policy: PssPolicy,
    format: &str,
) -> Result<Bytes> {
    let mut params = Vec::new();
    let alg = policy.algorithm(&mut params)?;
    match part {
        Part::Private(key) => {
            let inner = key_ok(key.to_pkcs1_der())?;
            match format {
                "pkcs1" if matches!(policy, PssPolicy::Rsa) => Ok(bytes(inner.as_bytes())),
                "pkcs8" => pkcs8(alg, inner.as_bytes()),
                _ => Err(Unsupported),
            }
        }
        Part::Public(key) => {
            let inner = key_ok(key.to_pkcs1_der())?;
            match format {
                "pkcs1" if matches!(policy, PssPolicy::Rsa) => Ok(bytes(inner.as_bytes())),
                "spki" => spki(alg.oid, alg.parameters, inner.as_bytes()),
                _ => Err(Unsupported),
            }
        }
    }
}

fn rsa_jwk(jwk: &Jwk, private: bool) -> Result<Key> {
    fn uint(bytes: &[u8]) -> Result<UintRef<'_>> {
        if bytes[0] == 0 {
            return Err(InvalidKey);
        }
        key_ok(UintRef::new(bytes))
    }
    let n = jwk.field("n", 512)?;
    let e = jwk.field("e", 3)?;
    let modulus = uint(&n)?;
    let public_exponent = uint(&e)?;
    if jwk.0.get("oth").is_some() {
        return Err(Unsupported);
    }
    let part = if private {
        let d = jwk.field("d", n.len())?;
        let p = jwk.field("p", n.len())?;
        let q = jwk.field("q", n.len())?;
        let dp = jwk.field("dp", n.len())?;
        let dq = jwk.field("dq", n.len())?;
        let qi = jwk.field("qi", n.len())?;
        let der = encode_secret(&rsa::pkcs1::RsaPrivateKey {
            modulus,
            public_exponent,
            private_exponent: uint(&d)?,
            prime1: uint(&p)?,
            prime2: uint(&q)?,
            exponent1: uint(&dp)?,
            exponent2: uint(&dq)?,
            coefficient: uint(&qi)?,
            other_prime_infos: None,
        })?;
        Part::Private(rsa_private(&der)?)
    } else {
        if ["p", "q", "dp", "dq", "qi"]
            .iter()
            .any(|name| jwk.0.get(name).is_some())
        {
            return Err(InvalidKey);
        }
        let der = encode_secret(&rsa::pkcs1::RsaPublicKey {
            modulus,
            public_exponent,
        })?;
        Part::Public(rsa_public(&der)?)
    };
    Ok(Key::Rsa(part, PssPolicy::Rsa))
}

fn rsa_export_jwk(part: &Part<RsaPrivateKey, RsaPublicKey>) -> Result<Bytes> {
    let mut jwk = Jwk(json!({"kty": "RSA"}));
    match part {
        Part::Private(key) => {
            let der = key_ok(key.to_pkcs1_der())?;
            let p = key_ok(rsa::pkcs1::RsaPrivateKeyRef::from_der(der.as_bytes()))?;
            for (name, value) in [
                ("n", p.modulus),
                ("e", p.public_exponent),
                ("d", p.private_exponent),
                ("p", p.prime1),
                ("q", p.prime2),
                ("dp", p.exponent1),
                ("dq", p.exponent2),
                ("qi", p.coefficient),
            ] {
                jwk.set(name, value.as_bytes());
            }
        }
        Part::Public(key) => {
            let der = key_ok(key.to_pkcs1_der())?;
            let p = key_ok(rsa::pkcs1::RsaPublicKeyRef::from_der(der.as_bytes()))?;
            jwk.set("n", p.modulus.as_bytes());
            jwk.set("e", p.public_exponent.as_bytes());
        }
    }
    jwk.encode()
}

fn modulus_bits(key: &(impl PublicKeyParts + ?Sized)) -> usize {
    key.n().bit_width() as usize
}

fn max_pss_salt(bits: usize, hash: Hash) -> usize {
    (bits - 1).div_ceil(8) - hash.len() - 2
}

fn pss_salt(
    policy: PssPolicy,
    key: &impl PublicKeyParts,
    hash: Hash,
    options: &Value,
) -> Result<usize> {
    let max = max_pss_salt(modulus_bits(key), hash);
    let salt = match options["saltLength"].as_i64().ok_or(Unsupported)? {
        -1 => hash.len(),
        -2 if matches!(policy, PssPolicy::Restricted { .. }) => return Err(Unsupported),
        -2 => max,
        n => usize::try_from(n).map_err(|_| Unsupported)?,
    };
    if salt > max {
        return Err(Operation);
    }
    if let PssPolicy::Restricted {
        hash: required,
        salt: min,
    } = policy
        && (hash != required || salt < usize::from(min))
    {
        return Err(Operation);
    }
    Ok(salt)
}

/// Whether `options` marks `input` as an already-computed digest
/// (incremental `Sign`/`Verify` streams in the JS layer).
fn prehashed(options: &Value) -> bool {
    options["prehash"].as_bool().unwrap_or(false)
}

fn rsa_sign(
    key: &RsaPrivateKey,
    policy: PssPolicy,
    options: &Value,
    input: &[u8],
) -> Result<Bytes> {
    let hash = Hash::from_options(options)?;
    let digest = if prehashed(options) {
        bytes(input)
    } else {
        hash.digest(input)
    };
    let output = match text(options, "padding")? {
        "pkcs1" if matches!(policy, PssPolicy::Rsa) => {
            macro_rules! sign {
                ($d:ty) => {
                    key.sign_with_rng(&mut SysRng, Pkcs1v15Sign::new::<$d>(), &digest)
                };
            }
            with_hash!(hash, sign)
        }
        "pss" => {
            let salt = pss_salt(policy, key, hash, options)?;
            macro_rules! sign {
                ($d:ty) => {
                    key.sign_with_rng(&mut SysRng, Pss::<$d>::new_blinded_with_salt(salt), &digest)
                };
            }
            with_hash!(hash, sign)
        }
        _ => return Err(Unsupported),
    };
    Ok(Zeroizing::new(op_ok(output)?))
}

fn rsa_verify(
    key: &RsaPublicKey,
    policy: PssPolicy,
    options: &Value,
    input: &[u8],
    sig: &[u8],
) -> Result<bool> {
    let hash = Hash::from_options(options)?;
    if sig.len() != key.size() {
        return Ok(false);
    }
    let digest = if prehashed(options) {
        bytes(input)
    } else {
        hash.digest(input)
    };
    Ok(match text(options, "padding")? {
        "pkcs1" if matches!(policy, PssPolicy::Rsa) => {
            macro_rules! verify {
                ($d:ty) => {
                    key.verify(Pkcs1v15Sign::new::<$d>(), &digest, sig).is_ok()
                };
            }
            with_hash!(hash, verify)
        }
        "pss" => {
            if options["saltLength"] == -2 && !matches!(policy, PssPolicy::Restricted { .. }) {
                macro_rules! auto {
                    ($d:ty) => {{
                        let mut padding = Pss::<$d>::new();
                        padding.salt_len = None;
                        key.verify(padding, &digest, sig).is_ok()
                    }};
                }
                return Ok(with_hash!(hash, auto));
            }
            let salt = pss_salt(policy, key, hash, options)?;
            macro_rules! verify {
                ($d:ty) => {
                    key.verify(Pss::<$d>::new_with_salt(salt), &digest, sig)
                        .is_ok()
                };
            }
            with_hash!(hash, verify)
        }
        _ => return Err(Unsupported),
    })
}

fn rsa_crypt(
    key: &Key,
    options: &Value,
    input: &[u8],
    label: &[u8],
    encrypt: bool,
) -> Result<Bytes> {
    let padding = text(options, "padding")?;
    let hash = if padding == "oaep" {
        Some(Hash::from_options(options)?)
    } else {
        None
    };
    if !encrypt
        && hash.is_none()
        && padding == "pkcs1"
        && label.is_empty()
        && let Key::Rsa(Part::Private(k), PssPolicy::Rsa) = key
    {
        if input.len() != k.size() {
            return Err(Operation);
        }
        // Raw blinded CRT private exponentiation produces the encoded
        // block; a full constant-time scan extracts the message, so no
        // secret-dependent early exit can leak padding validity.
        let em = rsa_private_em(k, input)?;
        return pkcs1v15_ct_extract(&em);
    }
    let output = match (key, encrypt, hash) {
        (Key::Rsa(Part::Public(k), PssPolicy::Rsa), true, Some(hash)) => {
            macro_rules! encrypt {
                ($d:ty) => {
                    k.encrypt(&mut SysRng, Oaep::<$d>::new_with_label(label), input)
                };
            }
            with_hash!(hash, encrypt)
        }
        (Key::Rsa(Part::Private(k), PssPolicy::Rsa), false, Some(hash)) => {
            if input.len() != k.size() {
                return Err(Operation);
            }
            macro_rules! decrypt {
                ($d:ty) => {
                    k.decrypt_blinded(&mut SysRng, Oaep::<$d>::new_with_label(label), input)
                };
            }
            with_hash!(hash, decrypt)
        }
        (Key::Rsa(Part::Public(k), PssPolicy::Rsa), true, None)
            if padding == "pkcs1" && label.is_empty() =>
        {
            k.encrypt(&mut SysRng, Pkcs1v15Encrypt, input)
        }
        _ => return Err(Unsupported),
    };
    Ok(Zeroizing::new(op_ok(output)?))
}

/// Raw RSA public operation (m^e mod n) for `publicDecrypt`, whose
/// PKCS#1 v1.5 block the caller then parses explicitly. The public
/// exponent is only ever 3 or 65537 for validated keys, so the
/// square-and-multiply loop is short.
fn rsa_public_raw(key: &RsaPublicKey, input: &[u8]) -> Result<Vec<u8>> {
    let size = key.size();
    if input.len() != size {
        return Err(Operation);
    }
    let nonzero_n = key.n();
    let ciphertext = BoxedUint::from_be_slice_vartime(input);
    if ciphertext >= **nonzero_n {
        return Err(Operation);
    }
    let mut exponent = exponent(key.e());
    if exponent == 0 {
        return Err(Operation);
    }
    let precision = nonzero_n.bits_precision();
    let mut result = BoxedUint::from_be_slice(&[1], precision).map_err(|_| Operation)?;
    let mut base = ciphertext.rem_vartime(nonzero_n);
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = result.mul_mod(&base, nonzero_n);
        }
        exponent >>= 1;
        if exponent > 0 {
            base = base.mul_mod(&base.clone(), nonzero_n);
        }
    }
    let trimmed = result.to_be_bytes_trimmed_vartime();
    if trimmed.len() > size {
        return Err(Operation);
    }
    let mut em = vec![0u8; size];
    em[size - trimmed.len()..].copy_from_slice(&trimmed);
    Ok(em)
}

/// Montgomery-backed modular operations on boxed integers. The
/// `crypto-bigint` types are reached through the `elliptic-curve`
/// re-export (`p256::elliptic_curve::bigint`, the same `crypto-bigint`
/// version the `rsa` crate uses) so no new direct dependency edge is
/// introduced.
mod monty_boxed {
    use p256::elliptic_curve::bigint::modular::{BoxedMontyForm, BoxedMontyParams};
    use p256::elliptic_curve::bigint::{BoxedUint, NonZero, Odd};

    /// `(base ^ exponent) mod modulus` for odd `modulus`, via
    /// `BoxedMontyForm::pow_bounded_exp` at the exponent's full storage
    /// precision.
    pub(super) fn pow_mod(
        base: &BoxedUint,
        exponent: &BoxedUint,
        modulus: &BoxedUint,
    ) -> Option<BoxedUint> {
        let odd = Odd::new(modulus.clone());
        if !bool::from(odd.is_some()) {
            return None;
        }
        let params = BoxedMontyParams::new(odd.unwrap());
        Some(
            BoxedMontyForm::new(base.clone(), &params)
                .pow_bounded_exp(exponent, exponent.bits_precision())
                .retrieve(),
        )
    }

    /// Multiplicative inverse modulo `modulus` (constant-time inverter).
    pub(super) fn invert_mod(value: &BoxedUint, modulus: &BoxedUint) -> Option<BoxedUint> {
        let nz_ct = NonZero::new(modulus.clone());
        if !bool::from(nz_ct.is_some()) {
            return None;
        }
        let nz = nz_ct.unwrap();
        let inverse = value.invert_mod(&nz);
        bool::from(inverse.is_some()).then(|| inverse.unwrap())
    }

    /// `value mod modulus` for a nonzero modulus. Constant-time: callers
    /// reduce secret CRT components (`p`, `q`) through this helper, so the
    /// variable-time `rem_vartime` must never be used here.
    pub(super) fn rem(value: &BoxedUint, modulus: &BoxedUint) -> Option<BoxedUint> {
        let nz_ct = NonZero::new(modulus.clone());
        if !bool::from(nz_ct.is_some()) {
            return None;
        }
        let nz = nz_ct.unwrap();
        // The constant-time divider assumes the dividend is at least as
        // wide as the divisor; widen a narrower dividend to the modulus
        // precision first (value-preserving) instead of falling back to
        // the variable-time remainder.
        let wide = if value.bits_precision() < modulus.bits_precision() {
            BoxedUint::from_be_slice(&value.to_be_bytes(), modulus.bits_precision())
                .unwrap_or_else(|_| value.clone())
        } else {
            value.clone()
        };
        Some(wide.rem(&nz))
    }

    /// `(a * b) mod modulus`.
    pub(super) fn mul_mod(a: &BoxedUint, b: &BoxedUint, modulus: &BoxedUint) -> Option<BoxedUint> {
        let nz_ct = NonZero::new(modulus.clone());
        if !bool::from(nz_ct.is_some()) {
            return None;
        }
        let nz = nz_ct.unwrap();
        Some(a.mul_mod(b, &nz))
    }

    /// `(a - b) mod modulus`.
    pub(super) fn sub_mod(a: &BoxedUint, b: &BoxedUint, modulus: &BoxedUint) -> Option<BoxedUint> {
        let nz_ct = NonZero::new(modulus.clone());
        if !bool::from(nz_ct.is_some()) {
            return None;
        }
        let nz = nz_ct.unwrap();
        Some(a.sub_mod(b, &nz))
    }

    /// `(a + b) mod modulus`.
    pub(super) fn add_mod(a: &BoxedUint, b: &BoxedUint, modulus: &BoxedUint) -> Option<BoxedUint> {
        let nz_ct = NonZero::new(modulus.clone());
        if !bool::from(nz_ct.is_some()) {
            return None;
        }
        let nz = nz_ct.unwrap();
        Some(a.add_mod(b, &nz))
    }
}

/// Resizes a boxed integer to `precision` bits via its fixed-width
/// big-endian encoding.
fn boxed_resize(value: &BoxedUint, precision: u32) -> Result<BoxedUint> {
    let bytes = Zeroizing::new(value.to_be_bytes());
    BoxedUint::from_be_slice(&bytes, precision).map_err(|_| Operation)
}

/// Serializes `value` as exactly `size` big-endian bytes (constant width,
/// never a trimmed variable-time encoding).
fn boxed_fixed_be(value: &BoxedUint, size: usize) -> Result<Bytes> {
    let full = Zeroizing::new(value.to_be_bytes());
    if full.len() > size {
        if full[..full.len() - size].iter().any(|&byte| byte != 0) {
            return Err(Operation);
        }
        return Ok(Zeroizing::new(full[full.len() - size..].to_vec()));
    }
    if full.len() == size {
        return Ok(Zeroizing::new(full.to_vec()));
    }
    let mut out = Zeroizing::new(vec![0u8; size]);
    out[size - full.len()..].copy_from_slice(&full);
    Ok(out)
}

/// Masks the unused leading bits of a fixed-width big-endian buffer so the
/// encoded value is below `2^bit_width`. For byte-aligned widths this is a
/// no-op; for non-byte-aligned moduli (e.g. 1025- or 2049-bit) it keeps the
/// blinding factor in range without rejecting most samples.
fn mask_to_bit_width(bytes: &mut [u8], bit_width: u32) {
    let total_bits = u32::try_from(bytes.len().saturating_mul(8)).unwrap_or(u32::MAX);
    if bytes.is_empty() || bit_width >= total_bits {
        return;
    }
    let excess_bits = total_bits - bit_width;
    if excess_bits >= 8 {
        bytes[0] = 0;
    } else {
        bytes[0] &= 0xffu8 >> excess_bits;
    }
}

/// Raw RSA private operation (`c^d mod n`) with per-operation blinding and
/// CRT (Garner) exponentiation through `crypto-bigint` Montgomery modular
/// exponentiation (`BoxedUint::pow_mod`), falling back to blinded
/// `c^d mod n` only when CRT components are unavailable. The blinding
/// factor `r` is fresh CSPRNG output coprime to `n`; `c` is blinded as
/// `c * r^e mod n`, exponentiated at full storage precision (never
/// `d.bit_width()`), and unblinded by `r^-1`. The encoded block is
/// serialized at the fixed modulus width.
fn rsa_private_em(key: &RsaPrivateKey, input: &[u8]) -> Result<Bytes> {
    let size = key.size();
    if input.len() != size {
        return Err(Operation);
    }
    let public_exp = exponent(key.e());
    if public_exp == 0 {
        return Err(Operation);
    }
    let n_val = (**key.n()).clone();
    let n_prec = n_val.bits_precision();
    let ciphertext = BoxedUint::from_be_slice_vartime(input);
    if ciphertext >= n_val {
        return Err(Operation);
    }
    // Fresh blinding factor coprime to n. Mask the unused leading bits
    // to the modulus width so non-byte-aligned moduli (1025/2049-bit)
    // decode reliably at fixed precision instead of usually exceeding n.
    let mut blinding: Option<(Zeroizing<BoxedUint>, Zeroizing<BoxedUint>)> = None;
    for _ in 0..32 {
        let mut r_bytes = Zeroizing::new(vec![0u8; size]);
        getrandom::fill(&mut r_bytes).map_err(|_| Operation)?;
        mask_to_bit_width(&mut r_bytes, n_val.bit_width());
        if size > 0 {
            r_bytes[size - 1] |= 1;
        }
        let Ok(r) = BoxedUint::from_be_slice(&r_bytes, n_prec) else {
            continue;
        };
        let r = Zeroizing::new(r);
        let two = BoxedUint::from_be_slice_vartime(&[2]);
        if *r < two || *r >= n_val {
            continue;
        }
        if let Some(inverse) = monty_boxed::invert_mod(&r, &n_val) {
            blinding = Some((r, Zeroizing::new(inverse)));
            break;
        }
    }
    let (r_val, r_inv) = blinding.ok_or(Operation)?;
    let e_boxed = boxed_resize(
        &BoxedUint::from_be_slice_vartime(&public_exp.to_be_bytes()),
        n_prec,
    )?;
    let r_e =
        monty_boxed::pow_mod(&boxed_resize(&r_val, n_prec)?, &e_boxed, &n_val).ok_or(Operation)?;
    let blinded =
        monty_boxed::mul_mod(&boxed_resize(&ciphertext, n_prec)?, &r_e, &n_val).ok_or(Operation)?;
    // CRT exponentiation of the blinded ciphertext when the key carries
    // its prime components; otherwise blinded c^d mod n.
    let blinded_plain = Zeroizing::new(match (key.p(), key.q(), key.dp(), key.dq(), key.qinv()) {
        (Some(p_params), Some(q_params), Some(dp), Some(dq), Some(qinv_form)) => {
            let p_val = Zeroizing::new((**p_params.modulus()).clone());
            let q_val = Zeroizing::new((**q_params.modulus()).clone());
            let p_prec = p_val.bits_precision();
            let q_prec = q_val.bits_precision();
            // Reductions and exponentiations run in constant time at full
            // prime storage precision; CRT intermediates are secret and
            // stay in `Zeroizing` wrappers until they drop.
            let c_p = monty_boxed::rem(&blinded, &p_val).ok_or(Operation)?;
            let c_q = monty_boxed::rem(&blinded, &q_val).ok_or(Operation)?;
            let m1 = Zeroizing::new(
                monty_boxed::pow_mod(&boxed_resize(&c_p, p_prec)?, dp, &p_val).ok_or(Operation)?,
            );
            let m2 = Zeroizing::new(
                monty_boxed::pow_mod(&boxed_resize(&c_q, q_prec)?, dq, &q_val).ok_or(Operation)?,
            );
            let qinv_val = Zeroizing::new(qinv_form.retrieve());
            let m2_mod_p = Zeroizing::new(boxed_resize(
                &monty_boxed::rem(&m2, &p_val).ok_or(Operation)?,
                p_prec,
            )?);
            let diff = Zeroizing::new(
                monty_boxed::sub_mod(&boxed_resize(&m1, p_prec)?, &m2_mod_p, &p_val)
                    .ok_or(Operation)?,
            );
            let h = Zeroizing::new(
                monty_boxed::mul_mod(&boxed_resize(&qinv_val, p_prec)?, &diff, &p_val)
                    .ok_or(Operation)?,
            );
            let h_n = Zeroizing::new(boxed_resize(&h, n_prec)?);
            let q_n = Zeroizing::new(boxed_resize(&q_val, n_prec)?);
            let m2_n = Zeroizing::new(boxed_resize(&m2, n_prec)?);
            let hq = Zeroizing::new(monty_boxed::mul_mod(&h_n, &q_n, &n_val).ok_or(Operation)?);
            monty_boxed::add_mod(&hq, &m2_n, &n_val).ok_or(Operation)?
        }
        _ => monty_boxed::pow_mod(&boxed_resize(&blinded, n_prec)?, key.d(), &n_val)
            .ok_or(Operation)?,
    });
    let plain = Zeroizing::new(
        monty_boxed::mul_mod(&boxed_resize(&blinded_plain, n_prec)?, &r_inv, &n_val)
            .ok_or(Operation)?,
    );
    boxed_fixed_be(&plain, size)
}

/// Maximum bit width accepted by the native prime/DH operations.
const MAX_PRIME_BITS: usize = 8192;

/// Miller-Rabin primality test over `crypto-bigint` Montgomery arithmetic:
/// small-prime trial division, deterministic Sinclair bases below 2^64,
/// and fixed prime bases plus random bases above it. Deterministic for
/// the sizes `checkPrime` accepts in practice (error < 4^-32 beyond
/// 2^64).
fn miller_rabin(n: &BoxedUint) -> bool {
    const SMALL_PRIMES: [u64; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
    let prec = n.bits_precision();
    let bytes = Zeroizing::new(n.to_be_bytes());
    let trimmed: &[u8] = {
        let mut start = 0;
        while start < bytes.len() && bytes[start] == 0 {
            start += 1;
        }
        &bytes[start..]
    };
    if trimmed.is_empty() || (trimmed.len() == 1 && trimmed[0] < 2) {
        return false;
    }
    for &prime in &SMALL_PRIMES {
        if trimmed.len() == 1 && u64::from(trimmed[0]) == prime {
            return true;
        }
        let mut rem: u64 = 0;
        for &byte in trimmed {
            rem = (rem * 256 + u64::from(byte)) % prime;
        }
        if rem == 0 {
            return false;
        }
    }
    if trimmed.len() <= 8 {
        // Deterministic for every n < 2^64 (Sinclair's bases).
        let n_u64 = trimmed
            .iter()
            .fold(0u64, |acc, &byte| (acc << 8) | u64::from(byte));
        let _ = n_u64;
        return miller_rabin_bases(n, prec, &[2, 325, 9375, 28178, 450775, 9780504, 1795265022]);
    }
    let mut bases: Vec<BoxedUint> = SMALL_PRIMES
        .iter()
        .map(|&prime| BoxedUint::from_be_slice_vartime(&prime.to_be_bytes()))
        .collect();
    for _ in 0..20 {
        let mut random = Zeroizing::new(vec![0u8; trimmed.len()]);
        if getrandom::fill(&mut random).is_err() {
            return false;
        }
        let candidate = BoxedUint::from_be_slice_vartime(&random);
        let Some(reduced) = monty_boxed::rem(&candidate, n) else {
            return false;
        };
        let two = BoxedUint::from_be_slice_vartime(&[2]);
        bases.push(reduced + two);
    }
    bases.iter().all(|base| miller_rabin_round(n, prec, base))
}

fn miller_rabin_bases(n: &BoxedUint, prec: u32, u64_bases: &[u64]) -> bool {
    u64_bases.iter().all(|&base| {
        miller_rabin_round(
            n,
            prec,
            &BoxedUint::from_be_slice_vartime(&base.to_be_bytes()),
        )
    })
}

fn miller_rabin_round(n: &BoxedUint, prec: u32, base: &BoxedUint) -> bool {
    let Ok(one) = boxed_resize(&BoxedUint::from_be_slice_vartime(&[1]), prec) else {
        return false;
    };
    let Some(base_reduced) = monty_boxed::rem(base, n) else {
        return false;
    };
    if base_reduced == BoxedUint::zero_with_precision(prec) {
        return true;
    }
    let n_minus_one = n.clone() - one.clone();
    // d = (n - 1) >> r with r = trailing zeros of (n - 1).
    let mut r: u32 = 0;
    while r < prec && !bool::from(n_minus_one.bit(r)) {
        r += 1;
    }
    let d = n_minus_one.clone() >> r;
    let Ok(base_resized) = boxed_resize(&base_reduced, prec) else {
        return false;
    };
    let Ok(d_resized) = boxed_resize(&d, prec) else {
        return false;
    };
    let Some(mut x) = monty_boxed::pow_mod(&base_resized, &d_resized, n) else {
        return false;
    };
    if x == one || x == n_minus_one {
        return true;
    }
    for _ in 1..r {
        let Some(next) = monty_boxed::mul_mod(&x, &x, n) else {
            return false;
        };
        x = next;
        if x == n_minus_one {
            return true;
        }
    }
    false
}

/// `primeCheck` op: candidate bytes in `key`; returns `[1]` or `[0]`.
/// Input bit width is capped at 8192 bits before any work.
fn prime_check(candidate: &[u8]) -> Result<Bytes> {
    let trimmed_len = candidate.iter().skip_while(|&&byte| byte == 0).count();
    if trimmed_len * 8 > MAX_PRIME_BITS {
        return Err(Limit);
    }
    let n = BoxedUint::from_be_slice_vartime(candidate);
    Ok(bytes(&[u8::from(miller_rabin(&n))]))
}

fn decode_hex_bytes(hex: &str) -> Result<Bytes> {
    if hex.len() > 4096 {
        return Err(Operation);
    }
    // Odd-length hex strings are left-padded with a zero nibble.
    let padded;
    let hex: &str = if hex.len() % 2 == 1 {
        padded = format!("0{hex}");
        &padded
    } else {
        hex
    };
    let mut out = Zeroizing::new(Vec::with_capacity(hex.len() / 2));
    let raw = hex.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        let hi = (raw[i] as char).to_digit(16).ok_or(Operation)?;
        let lo = (raw[i + 1] as char).to_digit(16).ok_or(Operation)?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Ok(out)
}

/// `primeGenerate` op: options `{ size, safe, add, rem }` (add/rem as hex
/// strings or null). Samples odd candidates of exactly `size` bits,
/// adjusts them constructively to the requested congruence
/// `candidate % add == rem`, and Miller-Rabin tests each candidate (and
/// `(candidate - 1) / 2` for safe primes) within a bounded attempt
/// budget. Unsatisfiable combinations are rejected by the JS layer up
/// front; exhaustion here surfaces as `Limit`.
fn prime_generate(options: &Value) -> Result<Bytes> {
    let size = options["size"].as_u64().ok_or(Operation)?;
    if !(2..=8192).contains(&size) {
        return Err(Limit);
    }
    let size = size as usize;
    let safe = options["safe"].as_bool().unwrap_or(false);
    let add_bytes = match &options["add"] {
        Value::String(hex) => Some(decode_hex_bytes(hex)?),
        _ => None,
    };
    let rem_bytes = match &options["rem"] {
        Value::String(hex) => Some(decode_hex_bytes(hex)?),
        _ => None,
    };
    let add_val = add_bytes
        .as_ref()
        .map(|bytes| BoxedUint::from_be_slice_vartime(bytes));
    let rem_val = rem_bytes
        .as_ref()
        .map(|bytes| BoxedUint::from_be_slice_vartime(bytes));
    // Reject impossible constraints up front, then work at a precision
    // that covers the candidate, `add`, and `rem` plus 64 bits of
    // headroom. `add`/`rem` wider than the candidate (e.g. a 65-bit add
    // for a 64-bit prime) must never reach a panicking `+=` at the
    // candidate's narrower precision.
    if let Some(add) = &add_val
        && bool::from(add.is_zero())
    {
        return Err(Operation);
    }
    if let (Some(add), Some(rem)) = (&add_val, &rem_val)
        && *rem >= *add
    {
        return Err(Operation);
    }
    let byte_length = size.div_ceil(8);
    let excess_bits = u32::try_from(byte_length * 8 - size).map_err(|_| Operation)?;
    let mut work_prec = u32::try_from(byte_length * 8).map_err(|_| Operation)?;
    if let Some(add) = &add_val {
        work_prec = work_prec.max(add.bits_precision());
    }
    if let Some(rem) = &rem_val {
        work_prec = work_prec.max(rem.bits_precision());
    }
    work_prec = work_prec.saturating_add(64);
    let add_val = match &add_val {
        Some(add) => Some(boxed_resize(add, work_prec)?),
        None => None,
    };
    let rem_val = match &rem_val {
        Some(rem) => Some(boxed_resize(rem, work_prec)?),
        None => None,
    };
    for _ in 0..100_000 {
        let mut candidate_bytes = Zeroizing::new(vec![0u8; byte_length]);
        getrandom::fill(&mut candidate_bytes).map_err(|_| Operation)?;
        candidate_bytes[0] &= 0xffu8 >> excess_bits;
        candidate_bytes[0] |= 0x80u8 >> excess_bits;
        candidate_bytes[byte_length - 1] |= 1;
        let mut candidate =
            BoxedUint::from_be_slice(&candidate_bytes, work_prec).map_err(|_| Operation)?;
        if let (Some(add), Some(rem)) = (&add_val, &rem_val) {
            let Some(current) = monty_boxed::rem(&candidate, add) else {
                return Err(Operation);
            };
            // delta = (rem - current) mod add, at the widened precision.
            let delta = if *rem >= current {
                rem.clone() - current.clone()
            } else {
                (add.clone() - current.clone()) + rem.clone()
            };
            // Non-panicking adds: an overflow (or a wider-than-size
            // result) simply rejects this candidate and retries.
            if bool::from(candidate.overflowing_add_assign(&delta)) {
                continue;
            }
            if !bool::from(candidate.bit(0)) && bool::from(candidate.overflowing_add_assign(add)) {
                continue;
            }
            if candidate.bit_width() as usize != size {
                continue;
            }
        }
        if !miller_rabin(&candidate) {
            continue;
        }
        if safe {
            let half = (candidate.clone() - 1u32) >> 1;
            if !miller_rabin(&half) {
                continue;
            }
        }
        let encoded = Zeroizing::new(candidate.to_be_bytes());
        let trimmed: &[u8] = {
            let mut start = 0;
            while start < encoded.len() && encoded[start] == 0 {
                start += 1;
            }
            &encoded[start..]
        };
        return Ok(bytes(trimmed));
    }
    Err(Limit)
}

/// `dhModPow` op: `key` = base, `data` = exponent, `extra` = modulus
/// (big-endian byte strings). Constant-time Montgomery exponentiation at
/// full modulus storage precision; the (public) base is reduced first,
/// the (secret) exponent is never exposed to variable-time loops.
fn dh_mod_pow(base: &[u8], exponent: &[u8], modulus: &[u8]) -> Result<Bytes> {
    if base.is_empty() || exponent.is_empty() || modulus.is_empty() || modulus.len() > 1024 {
        return Err(Limit);
    }
    if modulus[modulus.len() - 1] & 1 == 0 {
        return Err(Operation);
    }
    let modulus_val = BoxedUint::from_be_slice_vartime(modulus);
    let prec = modulus_val.bits_precision();
    let base_val = BoxedUint::from_be_slice_vartime(base);
    let exp_val = Zeroizing::new(BoxedUint::from_be_slice_vartime(exponent));
    let Some(base_reduced) = monty_boxed::rem(&base_val, &modulus_val) else {
        return Err(Operation);
    };
    let base_resized = boxed_resize(&base_reduced, prec)?;
    let exp_resized = Zeroizing::new(boxed_resize(&exp_val, prec)?);
    let result = Zeroizing::new(
        monty_boxed::pow_mod(&base_resized, &exp_resized, &modulus_val).ok_or(Operation)?,
    );
    boxed_fixed_be(&result, modulus.len())
}

/// Constant-time PKCS#1 v1.5 block-type-2 extraction: scans every byte of
/// the encoded block with `subtle` comparisons, accumulating validity
/// (`0x00 0x02`, no zero padding byte in `em[2..10]`, a separator zero in
/// `em[10..]`) without secret-dependent branches or early exits, then
/// copies out the message only when the whole block validated.
fn pkcs1v15_ct_extract(em: &[u8]) -> Result<Bytes> {
    if em.len() < 11 {
        return Err(Operation);
    }
    let mut valid: Choice = em[0].ct_eq(&0u8) & em[1].ct_eq(&2u8);
    let mut sep_found: u8 = 0;
    let mut sep_idx: usize = 0;
    for (i, &byte) in em.iter().enumerate().skip(2) {
        let is_zero = byte.ct_eq(&0u8).unwrap_u8();
        if i < 10 {
            valid &= Choice::from(1u8.wrapping_sub(is_zero));
        }
        let take = is_zero & (1 - sep_found);
        sep_idx = sep_idx * (1 - usize::from(take)) + i * usize::from(take);
        sep_found |= is_zero;
    }
    valid &= Choice::from(sep_found);
    if !bool::from(valid) {
        return Err(Operation);
    }
    Ok(Zeroizing::new(em[sep_idx + 1..].to_vec()))
}

/// Parses a PKCS#1 v1.5 block (`0x00 type PS(>=8 nonzero) 0x00 M`),
/// returning the message slice when the framing is valid. Type `0x01` is
/// the signature/private-encrypt block; type `0x02` is the encryption block.
fn pkcs1v15_block_message(em: &[u8], block_type: u8) -> Option<&[u8]> {
    if em.len() < 11 || em[0] != 0 || em[1] != block_type {
        return None;
    }
    let separator = em[2..]
        .iter()
        .position(|&byte| byte == 0)
        .map(|pos| pos + 2)?;
    if separator < 10 {
        return None;
    }
    Some(&em[separator + 1..])
}

fn rsa_crypt_raw(key: &Key, input: &[u8], encrypt: bool) -> Result<Bytes> {
    match (key, encrypt) {
        (Key::Rsa(Part::Private(k), PssPolicy::Rsa), true) => {
            if input.len() > k.size().saturating_sub(11) {
                return Err(Operation);
            }
            let output = k.sign_with_rng(&mut SysRng, Pkcs1v15Sign::new_unprefixed(), input);
            Ok(Zeroizing::new(op_ok(output)?))
        }
        (Key::Rsa(Part::Public(k), PssPolicy::Rsa), false) => {
            let em = rsa_public_raw(k, input)?;
            let message = pkcs1v15_block_message(&em, 1).ok_or(Operation)?;
            Ok(Zeroizing::new(message.to_vec()))
        }
        _ => Err(Unsupported),
    }
}

fn pem_label(format: &str, private: bool) -> Result<&'static str> {
    match (format, private) {
        ("pkcs8", true) => Ok("PRIVATE KEY"),
        ("pkcs1", true) => Ok("RSA PRIVATE KEY"),
        ("pkcs1", false) => Ok("RSA PUBLIC KEY"),
        ("spki", false) => Ok("PUBLIC KEY"),
        ("sec1", true) => Ok("EC PRIVATE KEY"),
        _ => Err(Unsupported),
    }
}

fn canonical(key: &Key) -> Result<Bytes> {
    key.encode(if key.is_private() { "pkcs8" } else { "spki" })
}

fn decode_canonical(data: &[u8]) -> Result<Key> {
    Key::from_der("pkcs8", data, "").or_else(|_| Key::from_der("spki", data, ""))
}

fn aes_kw(key: &[u8], data: &[u8], wrap: bool) -> Result<Bytes> {
    fn transform<C>(cipher: &C, data: &[u8], wrap: bool) -> Result<Bytes>
    where
        C: BlockCipherEncrypt + BlockCipherDecrypt + BlockSizeUser<BlockSize = U16>,
    {
        // RFC 3394 §2.2: A is the first 64-bit register; R[i] holds the rest.
        const IV: [u8; 8] = [0xa6; 8];
        let mut r = Zeroizing::new(Vec::with_capacity(data.len() + 8));
        let mut block = Zeroizing::new(aes::Block::default());
        if wrap {
            r.extend_from_slice(&IV);
        }
        r.extend_from_slice(data);
        block[..8].copy_from_slice(&r[..8]);
        let count = (r.len() / 8) - 1;
        for round in 0..6 {
            for position in 1..=count {
                let (offset, counter) = if wrap {
                    (position * 8, round * count + position)
                } else {
                    (
                        (count + 1 - position) * 8,
                        6 * count + 1 - round * count - position,
                    )
                };
                let t = (counter as u64).to_be_bytes();
                block[8..].copy_from_slice(&r[offset..offset + 8]);
                if wrap {
                    cipher.encrypt_block(&mut block);
                }
                for i in 0..8 {
                    block[i] ^= t[i];
                }
                if !wrap {
                    cipher.decrypt_block(&mut block);
                }
                r[offset..offset + 8].copy_from_slice(&block[8..]);
            }
        }
        if wrap {
            r[..8].copy_from_slice(&block[..8]);
            Ok(r)
        } else if bool::from(block[..8].ct_eq(&IV)) {
            Ok(bytes(&r[8..]))
        } else {
            Err(Operation)
        }
    }
    match key.len() {
        16 => transform(&key_ok(aes::Aes128::new_from_slice(key))?, data, wrap),
        24 => transform(&key_ok(aes::Aes192::new_from_slice(key))?, data, wrap),
        32 => transform(&key_ok(aes::Aes256::new_from_slice(key))?, data, wrap),
        _ => Err(InvalidKey),
    }
}

/// Checks operand lengths before either engine makes owned copies.
pub fn validate_input_sizes(
    operation: &str,
    options_len: usize,
    key: usize,
    data: usize,
    extra: usize,
) -> Result<()> {
    let (data_max, extra_max) = match operation {
        "verify" => (MAX_DATA, MAX_RSA_BYTES),
        "derive" => (0, MAX_KEY),
        "encrypt" | "decrypt" => (MAX_RSA_BYTES, MAX_DATA),
        "aesKwWrap" | "aesKwUnwrap" => {
            let wrap = operation == "aesKwWrap";
            if data > if wrap { MAX_KEY - 8 } else { MAX_KEY } {
                return Err(Limit);
            }
            if !data.is_multiple_of(8) || data < if wrap { 16 } else { 24 } {
                return Err(Operation);
            }
            (MAX_KEY, 0)
        }
        "sign" => (MAX_DATA, 0),
        "dhModPow" => (1024, 1024),
        "primeCheck" => (0, 0),
        "primeGenerate" => (0, 0),
        "privateEncrypt" => (MAX_RSA_BYTES, 0),
        "publicDecrypt" => (MAX_RSA_BYTES, 0),
        _ => (0, 0),
    };
    if options_len > 2048
        || key > MAX_KEY
        || data > data_max
        || extra > extra_max
        || key + data + extra > MAX_DATA
    {
        return Err(Limit);
    }
    Ok(())
}

/// Dispatches a compatibility operation. Options are a bounded JSON object;
/// key, data and peer/signature/label are separately borrowed byte slices.
/// Output is zeroized on drop (the adapter copies it into engine-owned bytes).
pub fn run(operation: &str, options: &str, key: &[u8], data: &[u8], extra: &[u8]) -> Result<Bytes> {
    validate_input_sizes(operation, options.len(), key.len(), data.len(), extra.len())?;
    let options: Value = key_ok(serde_json::from_str(options))?;
    if operation == "aesKwWrap" || operation == "aesKwUnwrap" {
        return aes_kw(key, data, operation == "aesKwWrap");
    }
    if operation == "generate" {
        return canonical(&Key::generate(&options)?);
    }
    if operation == "import" {
        let format = text(&options, "format")?;
        let imported = match format {
            "jwk" => Key::import_jwk(key)?,
            "pem" => {
                let (label, document) = key_ok(SecretDocument::from_pem(
                    key_ok(std::str::from_utf8(key))?.trim(),
                ))?;
                let format = match label {
                    "PRIVATE KEY" => "pkcs8",
                    "PUBLIC KEY" => "spki",
                    "RSA PRIVATE KEY" | "RSA PUBLIC KEY" => "pkcs1",
                    "EC PRIVATE KEY" => "sec1",
                    _ => return Err(Unsupported),
                };
                let imported = Key::from_der(format, document.as_bytes(), "")?;
                if pem_label(format, imported.is_private())? != label {
                    return Err(InvalidKey);
                }
                imported
            }
            _ => Key::from_der(format, key, options["kind"].as_str().unwrap_or_default())?,
        };
        return canonical(&imported);
    }
    if operation == "primeCheck" {
        return prime_check(key);
    }
    if operation == "primeGenerate" {
        return prime_generate(&options);
    }
    if operation == "dhModPow" {
        return dh_mod_pow(key, data, extra);
    }
    let key = decode_canonical(key)?;
    match operation {
        "public" => canonical(&key.public()),
        "inspect" => Ok(Zeroizing::new(key_ok(serde_json::to_vec(&key.details()))?)),
        "export" => {
            let format = text(&options, "format")?;
            let encoded = key.encode(format)?;
            if options["pem"] == true {
                let doc = key_ok(SecretDocument::try_from(encoded.as_slice()))?;
                let pem = key_ok(doc.to_pem(pem_label(format, key.is_private())?, LineEnding::LF))?;
                Ok(bytes(pem.as_bytes()))
            } else {
                Ok(encoded)
            }
        }
        "sign" => key.sign(&options, data),
        "verify" => Ok(bytes(&[u8::from(key.verify(&options, data, extra)?)])),
        "encrypt" | "decrypt" => rsa_crypt(&key, &options, data, extra, operation == "encrypt"),
        "privateEncrypt" => rsa_crypt_raw(&key, data, true),
        "publicDecrypt" => rsa_crypt_raw(&key, data, false),
        "derive" => key.derive(&Key::from_der("spki", extra, "")?),
        _ => Err(Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_byte(byte: u8) -> [u8; 1] {
        std::array::from_fn(|_| byte)
    }

    #[track_caller]
    fn invoke(op: &str, options: Value, key: &[u8], data: &[u8], extra: &[u8]) -> Bytes {
        match run(op, &options.to_string(), key, data, extra) {
            Ok(bytes) => bytes,
            Err(error) => panic!("{op}: {error}"),
        }
    }

    // Exercise exact encoding and tamper rejection at the native boundary,
    // independently of the engine adapters and JS policy checks.
    #[test]
    fn asymmetric_formats_and_signatures_round_trip() {
        for (kind, hash, padding) in [
            ("rsa", "sha1", "pkcs1"),
            ("P-256", "sha384", ""),
            ("P-384", "sha256", ""),
            ("P-521", "sha512", ""),
            ("Ed25519", "", ""),
            ("X25519", "", ""),
        ] {
            let private = invoke(
                "generate",
                json!({"kind": kind, "bits": 2048, "exponent": 3}),
                &[],
                &[],
                &[],
            );
            let public = invoke("public", json!({}), &private, &[], &[]);
            for (key, encoding) in [(&private, "pkcs8"), (&public, "spki")] {
                for (format, pem) in [(encoding, false), (encoding, true), ("jwk", false)] {
                    let exported = invoke(
                        "export",
                        json!({"format": format, "pem": pem}),
                        key,
                        &[],
                        &[],
                    );
                    let imported = invoke(
                        "import",
                        json!({"format": if pem { "pem" } else { format }}),
                        &exported,
                        &[],
                        &[],
                    );
                    assert!(key.as_slice() == imported.as_slice(), "{kind} {format}");
                }
            }
            if kind == "X25519" {
                continue;
            }
            let options = json!({"hash": if hash.is_empty() { None } else { Some(hash) }, "padding": padding, "der": true});
            let signature = invoke("sign", options.clone(), &private, b"message", &[]);
            assert_eq!(
                invoke("verify", options.clone(), &public, b"message", &signature)[0],
                1
            );
            assert_eq!(
                invoke("verify", options, &public, b"tampered", &signature)[0],
                0
            );
        }
    }

    #[test]
    fn native_prime_and_dh_ops_match_known_values() {
        let check = |bytes: &[u8]| invoke("primeCheck", json!({}), bytes, &[], &[])[0];
        assert_eq!(check(&single_byte(97)), 1);
        assert_eq!(check(&4611686018427388039u64.to_be_bytes()), 1);
        assert_eq!(check(&single_byte(91)), 0);
        assert_eq!(check(&single_byte(2)), 1);
        assert_eq!(check(&single_byte(1)), 0);
        assert_eq!(check(&single_byte(0)), 0);
        // 2^61 - 1 is prime; its even neighbor is not.
        let mersenne = BoxedUint::from_be_slice_vartime(&((1u64 << 61) - 1).to_be_bytes());
        let mersenne_bytes = Zeroizing::new(mersenne.to_be_bytes());
        assert_eq!(check(&mersenne_bytes), 1);
        // primeGenerate with add/rem congruence and safe-prime shape.
        let generated = invoke(
            "primeGenerate",
            json!({"size": 64, "safe": true, "add": "04b1", "rem": "03"}),
            &[],
            &[],
            &[],
        );
        assert_eq!(check(&generated), 1);
        let value = BoxedUint::from_be_slice_vartime(&generated);
        let add = BoxedUint::from_be_slice_vartime(&[0x04, 0xb1]);
        let rem = monty_boxed::rem(&value, &add).unwrap();
        assert_eq!(rem, BoxedUint::from_be_slice_vartime(&[3]));
        let half: BoxedUint = (value.clone() - 1u32) >> 1;
        let half_bytes = Zeroizing::new(half.to_be_bytes());
        assert_eq!(check(&half_bytes), 1);
        assert_eq!(value.bit_width(), 64);
        // dhModPow: 5^6 mod 23 == 8.
        let secret = invoke(
            "dhModPow",
            json!({}),
            &single_byte(5),
            &single_byte(6),
            &single_byte(23),
        );
        assert_eq!(secret.as_slice(), &[8]);

        // H-1 regression: `add` at the edge of the 64-bit candidate
        // space must not panic in `BoxedUint::add_assign`. (2^63 + 1,
        // rem 1) admits no odd 64-bit prime (the only in-range residue
        // candidate is 2^63 + 2, even), so generation must exhaust
        // cleanly with `Limit` rather than panic on overflow.
        let wide_add = run(
            "primeGenerate",
            r#"{"size":64,"safe":false,"add":"8000000000000001","rem":"01"}"#,
            &[],
            &[],
            &[],
        );
        assert!(matches!(wide_add, Err(Limit)));

        // H-1 regression: (2^64 + 1, 2^63 + 1) admits no 64-bit prime
        // (the only in-range residue candidate is the composite
        // 2^63 + 1 itself); generation must exhaust cleanly with an
        // error, never panic.
        let impossible = run(
            "primeGenerate",
            r#"{"size":64,"safe":false,"add":"10000000000000001","rem":"8000000000000001"}"#,
            &[],
            &[],
            &[],
        );
        assert!(matches!(impossible, Err(Limit)));

        // H-1 regression: the small-add congruence path.
        let small_add = invoke(
            "primeGenerate",
            json!({"size": 64, "safe": false, "add": "04b1", "rem": "03"}),
            &[],
            &[],
            &[],
        );
        assert_eq!(check(&small_add), 1);
        let small_value = BoxedUint::from_be_slice_vartime(&small_add);
        let small_modulus = BoxedUint::from_be_slice_vartime(&[0x04, 0xb1]);
        assert_eq!(
            monty_boxed::rem(&small_value, &small_modulus).unwrap(),
            BoxedUint::from_be_slice_vartime(&[3])
        );
    }

    #[test]
    fn blinding_mask_covers_non_byte_aligned_moduli() {
        // 1025-bit modulus in 129 bytes: only the low bit of the first
        // byte may survive.
        let mut bytes = [0xffu8; 129];
        mask_to_bit_width(&mut bytes, 1025);
        assert_eq!(bytes[0], 0x01);
        assert!(bytes[1..].iter().all(|&byte| byte == 0xff));
        // 2049-bit modulus in 257 bytes.
        let mut bytes = [0xffu8; 257];
        mask_to_bit_width(&mut bytes, 2049);
        assert_eq!(bytes[0], 0x01);
        // Byte-aligned widths are untouched.
        let mut bytes = [0xffu8; 256];
        mask_to_bit_width(&mut bytes, 2048);
        assert_eq!(bytes[0], 0xff);
        // A width more than a byte inside the buffer clears the
        // leading byte entirely (RSA moduli never need this: their
        // width is always within the final byte).
        let mut bytes = [0xffu8; 2];
        mask_to_bit_width(&mut bytes, 4);
        assert_eq!(bytes[0], 0x00);
    }

    #[test]
    fn rsa_pkcs1_private_decrypt_blinded_round_trip() {
        let private = invoke(
            "generate",
            json!({"kind": "rsa", "bits": 2048, "exponent": 65537}),
            &[],
            &[],
            &[],
        );
        let public = invoke("public", json!({}), &private, &[], &[]);
        let message = b"blinded crt secret";
        let ciphertext = invoke(
            "encrypt",
            json!({"padding": "pkcs1"}),
            &public,
            message,
            &[],
        );
        let decrypted = invoke(
            "decrypt",
            json!({"padding": "pkcs1"}),
            &private,
            &ciphertext,
            &[],
        );
        assert_eq!(decrypted.as_slice(), message);
        let mut tampered = ciphertext.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(
            run(
                "decrypt",
                r#"{"padding":"pkcs1"}"#,
                &private,
                &tampered,
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn rsa_pkcs1_decrypt_succeeds_on_non_byte_aligned_modulus() {
        // 1025-bit modulus (129 bytes): without masking the blinding
        // factor's unused leading bits, most samples decode >= n and
        // decryption spuriously fails.
        let private = invoke(
            "generate",
            json!({"kind": "rsa", "bits": 1025, "exponent": 65537}),
            &[],
            &[],
            &[],
        );
        let public = invoke("public", json!({}), &private, &[], &[]);
        let message = b"odd width modulus";
        let ciphertext = invoke(
            "encrypt",
            json!({"padding": "pkcs1"}),
            &public,
            message,
            &[],
        );
        assert_eq!(ciphertext.len(), 129);
        for _ in 0..3 {
            let decrypted = invoke(
                "decrypt",
                json!({"padding": "pkcs1"}),
                &private,
                &ciphertext,
                &[],
            );
            assert_eq!(decrypted.as_slice(), message);
        }
    }

    // Strict length and format guards are directly tested at the parser boundary.
    #[test]
    fn malformed_or_oversized_asymmetric_import_is_rejected() {
        for (format, data) in [
            ("spki", &[0x30, 0x80, 0, 0][..]),
            ("jwk", br#"{"kty":"RSA","n":"ZA","e":"AQAB"}"#),
            ("jwk", br#"{"kty":"OKP","crv":"X25519","x":"AQ=="}"#),
            ("raw", &[0; 31]),
        ] {
            let options = json!({"format": format, "kind": "X25519"}).to_string();
            assert!(matches!(
                run("import", &options, data, &[], &[]),
                Err(InvalidKey)
            ));
        }
        assert!(matches!(
            run(
                "import",
                r#"{"format":"spki"}"#,
                &[0; MAX_KEY + 1],
                &[],
                &[]
            ),
            Err(Limit)
        ));
    }

    #[test]
    fn rsa_pss_rejects_unusable_salt_policy_on_generate_and_import() {
        let opts = |salt| {
            json!({
                "kind": "rsa-pss", "bits": 2048, "exponent": 65537,
                "hash": "sha512", "saltLength": salt
            })
        };
        // A 2048-bit modulus with SHA-512 allows at most 190 salt bytes.
        assert!(matches!(
            run("generate", &opts(191).to_string(), &[], &[], &[]),
            Err(Operation)
        ));
        let valid = invoke("generate", opts(190), &[], &[], &[]);
        let Key::Rsa(part, _) = decode_canonical(&valid).unwrap() else {
            panic!("expected RSA-PSS key");
        };
        let invalid = Key::Rsa(
            part,
            PssPolicy::Restricted {
                hash: Hash::Sha512,
                salt: 191,
            },
        );
        for (key, format) in [(invalid.public(), "spki"), (invalid, "pkcs8")] {
            assert!(matches!(
                run(
                    "import",
                    &json!({"format": format}).to_string(),
                    &key.encode(format).unwrap(),
                    &[],
                    &[]
                ),
                Err(InvalidKey)
            ));
        }
    }

    #[test]
    fn asymmetric_operands_have_operation_specific_size_limits() {
        for (op, data, extra) in [
            ("verify", 0, MAX_RSA_BYTES + 1),
            ("derive", 0, MAX_KEY + 1),
            ("encrypt", MAX_RSA_BYTES + 1, 0),
            ("decrypt", MAX_RSA_BYTES + 1, 0),
            ("aesKwWrap", MAX_KEY, 0),
            ("aesKwUnwrap", MAX_KEY + 8, 0),
        ] {
            assert!(
                matches!(validate_input_sizes(op, 2, 0, data, extra), Err(Limit)),
                "{op}"
            );
            assert!(
                matches!(
                    run(op, "{}", &[], &vec![0; data], &vec![0; extra]),
                    Err(Limit)
                ),
                "{op}"
            );
        }
        assert!(matches!(
            validate_input_sizes("sign", 2, 1, MAX_DATA, 0),
            Err(Limit)
        ));
        assert!(matches!(
            validate_input_sizes("aesKwWrap", 2, 16, 17, 0),
            Err(Operation)
        ));
        assert!(validate_input_sizes("aesKwWrap", 2, 16, MAX_KEY - 8, 0).is_ok());
        assert!(validate_input_sizes("aesKwUnwrap", 2, 16, MAX_KEY, 0).is_ok());
    }

    #[test]
    fn pkcs1_private_decrypt_rejects_invalid_padding_and_raw_crypt_round_trips() {
        let private = invoke(
            "generate",
            json!({"kind": "rsa", "bits": 2048, "exponent": 65537}),
            &[],
            &[],
            &[],
        );
        let public = invoke("public", json!(null), &private, &[], &[]);

        // Valid PKCS#1 v1.5 encrypt/decrypt round-trip.
        let options = json!({"padding": "pkcs1"});
        let ciphertext = invoke("encrypt", options.clone(), &public, b"hello padding", &[]);
        assert_eq!(
            &*invoke("decrypt", options.clone(), &private, &ciphertext, &[]),
            b"hello padding"
        );

        // Tampered ciphertext: implicit rejection must surface as an
        // operation failure, never as synthetic plaintext.
        let mut tampered = ciphertext.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(matches!(
            run("decrypt", &options.to_string(), &private, &tampered, &[]),
            Err(Operation)
        ));
        let garbage = vec![0x42u8; ciphertext.len()];
        assert!(matches!(
            run("decrypt", &options.to_string(), &private, &garbage, &[]),
            Err(Operation)
        ));

        // Raw privateEncrypt/publicDecrypt round-trip.
        let encrypted = invoke("privateEncrypt", json!(null), &private, b"raw block", &[]);
        assert_eq!(encrypted.len(), ciphertext.len());
        assert_eq!(
            &*invoke("publicDecrypt", json!(null), &public, &encrypted, &[]),
            b"raw block"
        );
        let mut bad = encrypted.to_vec();
        bad[3] ^= 0x01;
        assert!(matches!(
            run("publicDecrypt", "null", &public, &bad, &[]),
            Err(Operation)
        ));
    }

    #[test]
    fn prehashed_sign_and_verify_match_message_signatures() {
        let private = invoke(
            "generate",
            json!({"kind": "rsa", "bits": 1024, "exponent": 65537}),
            &[],
            &[],
            &[],
        );
        let public = invoke("public", json!(null), &private, &[], &[]);
        let options = json!({"hash": "sha256", "padding": "pkcs1", "saltLength": -2, "der": true});
        let direct = invoke("sign", options.clone(), &private, b"digest me", &[]);
        let digest = {
            use sha2::Digest as _;
            sha2::Sha256::digest(b"digest me").to_vec()
        };
        let mut prehash_options = options.clone();
        prehash_options["prehash"] = json!(true);
        let prehashed = invoke("sign", prehash_options.clone(), &private, &digest, &[]);
        assert_eq!(&*prehashed, &*direct);
        assert_eq!(
            invoke("verify", prehash_options, &public, &digest, &direct)[0],
            1
        );
        assert_eq!(
            invoke("verify", options, &public, b"digest me", &direct)[0],
            1
        );
    }
}
