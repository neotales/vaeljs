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
    traits::PublicKeyParts,
};
use serde_json::{Value, json};
use sha2::Digest;
use signature::hazmat::{PrehashSigner, PrehashVerifier};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

/// Maximum encoded key size, in bytes.
pub const MAX_KEY: usize = 16 * 1024;
/// Maximum operation input size, in bytes.
pub const MAX_DATA: usize = 64 * 1024 * 1024;
const MAX_RSA_BYTES: usize = 512;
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
                        let bits = options["bits"].as_u64().filter(|n| (2048..=(MAX_RSA_BYTES * 8) as u64).contains(n)).ok_or(Limit)? as usize;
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
                        let hash = Hash::from_options(options)?.digest(input);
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
                        let hash = Hash::from_options(options)?.digest(input);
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

fn rsa_sign(
    key: &RsaPrivateKey,
    policy: PssPolicy,
    options: &Value,
    input: &[u8],
) -> Result<Bytes> {
    let hash = Hash::from_options(options)?;
    let digest = hash.digest(input);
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
    let digest = hash.digest(input);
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
        (Key::Rsa(Part::Private(k), PssPolicy::Rsa), false, None)
            if padding == "pkcs1" && label.is_empty() =>
        {
            if input.len() != k.size() {
                return Err(Operation);
            }
            k.pkcs1v15_decrypt(input)
        }
        _ => return Err(Unsupported),
    };
    Ok(Zeroizing::new(op_ok(output)?))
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
        "derive" => key.derive(&Key::from_der("spki", extra, "")?),
        _ => Err(Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoke(op: &str, options: Value, key: &[u8], data: &[u8], extra: &[u8]) -> Bytes {
        run(op, &options.to_string(), key, data, extra).unwrap()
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
}
