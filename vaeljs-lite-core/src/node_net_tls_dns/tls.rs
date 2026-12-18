//! Verified TLS configuration and connection construction for the Lite driver.

use super::*;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject as _};

const MAX_PEM: usize = 1024 * 1024;
const MAX_CERTS: usize = 128;
const MAX_ALPN: usize = 65535;
// Includes rustls's bounded handshake reassembly, records, and plaintext.
pub(crate) const CONNECTION_BYTES: usize = 512 * 1024;

const BAD_CERT: NetError = NetError("ERR_TLS_CERT_INVALID", "Invalid TLS certificate PEM");
const BAD_KEY: NetError = NetError("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid or encrypted TLS key");
const BAD_VERSION: NetError = NetError(
    "ERR_TLS_INVALID_PROTOCOL_VERSION",
    "Invalid TLS version range",
);

/// Reject unrelated PEM blocks rather than letting the PEM decoder skip them.
fn pem_shape(bytes: &[u8], labels: &[&[u8]]) -> bool {
    let mut lines = bytes.split(|byte| *byte == b'\n').map(<[u8]>::trim_ascii);
    let mut found = false;
    while let Some(line) = lines.find(|line| !line.is_empty()) {
        let Some(label) = line
            .strip_prefix(b"-----BEGIN ")
            .and_then(|line| line.strip_suffix(b"-----"))
        else {
            return false;
        };
        if !labels.contains(&label) {
            return false;
        }
        let mut end = false;
        for line in lines.by_ref() {
            if let Some(label_end) = line
                .strip_prefix(b"-----END ")
                .and_then(|line| line.strip_suffix(b"-----"))
            {
                end = label_end == label;
                break;
            }
            if !line
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b))
            {
                return false;
            }
        }
        if !end {
            return false;
        }
        found = true;
    }
    found
}

/// Verification inputs captured when a client config is built, used to
/// re-verify `conn.peer_certificates()` at handshake completion (C1).
/// There is deliberately NO shared side-channel outcome map: rustls skips
/// the verifier callback on session resumption and a leaf-keyed map races
/// between concurrent same-leaf handshakes — both previously reported
/// `authorized: true` for untrusted certs.
#[derive(Clone)]
pub(crate) struct ClientAuthContext {
    pub(crate) reject_unauthorized: bool,
    pub(crate) skip_name_check: bool,
    pub(crate) verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
}

/// Server-side counterpart captured at listen time (C1).
#[derive(Clone)]
pub(crate) struct ServerAuthContext {
    pub(crate) request_cert: bool,
    pub(crate) verifier: Option<Arc<dyn rustls::server::danger::ClientCertVerifier>>,
    /// True only for `requestCert` + no CA + `rejectUnauthorized: false`,
    /// where the handshake accepts any cert and completion must re-verify.
    pub(crate) permissive_accept_any: bool,
}

#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<dyn rustls::client::danger::ServerCertVerifier>,
    allow_invalid: bool,
    skip_name_check: bool,
}

impl rustls::client::danger::ServerCertVerifier for RecordingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => Ok(verified),
            Err(err) => {
                if self.skip_name_check && is_name_mismatch(&err) {
                    return Ok(rustls::client::danger::ServerCertVerified::assertion());
                }
                if self.allow_invalid {
                    Ok(rustls::client::danger::ServerCertVerified::assertion())
                } else {
                    Err(err)
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

pub(crate) fn is_name_mismatch(err: &rustls::Error) -> bool {
    use rustls::{CertificateError, Error};
    matches!(
        err,
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        )
    )
}

/// Normalized IANA suite name for a rustls suite (`TLS13_AES_*` -> `TLS_AES_*`).
pub(crate) fn cipher_suite_name(suite: &rustls::SupportedCipherSuite) -> String {
    let raw = format!("{:?}", suite.suite());
    match raw.strip_prefix("TLS13_") {
        Some(rest) => format!("TLS_{rest}"),
        None => raw,
    }
}

/// OpenSSL-style suite name (`TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` ->
/// `ECDHE-RSA-AES128-GCM-SHA256`) as returned by Node `getCipher().name`.
pub(crate) fn openssl_cipher_name(iana: &str) -> String {
    let compact = |rest: &str| {
        rest.replace('_', "-")
            .replace("AES-128-", "AES128-")
            .replace("AES-256-", "AES256-")
    };
    if let Some(rest) = iana.strip_prefix("TLS_ECDHE_RSA_WITH_") {
        format!("ECDHE-RSA-{}", compact(rest))
    } else if let Some(rest) = iana.strip_prefix("TLS_ECDHE_ECDSA_WITH_") {
        format!("ECDHE-ECDSA-{}", compact(rest))
    } else if let Some(rest) = iana.strip_prefix("TLS_RSA_WITH_") {
        format!("RSA-{}", compact(rest))
    } else {
        iana.to_owned()
    }
}

/// Restricts the ring provider to the OpenSSL cipher names in `ciphers`;
/// unknown names fail closed (NTLS-05).
fn provider_with_ciphers<'js>(
    ctx: &Ctx<'js>,
    ciphers: Option<&str>,
) -> Result<Arc<rustls::crypto::CryptoProvider>> {
    #[allow(deprecated)]
    let base = rustls::crypto::ring::default_provider();
    let Some(spec) = ciphers else {
        return Ok(Arc::new(base));
    };
    fn normalize(name: &str) -> String {
        match name.strip_prefix("TLS13_") {
            Some(rest) => format!("TLS_{rest}"),
            None => name.to_owned(),
        }
    }
    fn candidates(openssl: &str) -> Vec<String> {
        let mut list = vec![openssl.to_owned()];
        let push_with = |list: &mut Vec<String>, prefix: &str, rest: &str| {
            let underscored = rest.replace('-', "_");
            list.push(format!("{prefix}{underscored}"));
            if underscored.ends_with("_CHACHA20_POLY1305") {
                list.push(format!("{prefix}{underscored}_SHA256"));
            }
        };
        if let Some(rest) = openssl.strip_prefix("ECDHE-RSA-") {
            push_with(&mut list, "TLS_ECDHE_RSA_WITH_", rest);
        }
        if let Some(rest) = openssl.strip_prefix("ECDHE-ECDSA-") {
            push_with(&mut list, "TLS_ECDHE_ECDSA_WITH_", rest);
        }
        if let Some(rest) = openssl.strip_prefix("RSA-") {
            push_with(&mut list, "TLS_RSA_WITH_", rest);
        }
        let mapped = match openssl {
            "ECDHE-RSA-AES128-GCM-SHA256" => Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256"),
            "ECDHE-RSA-AES256-GCM-SHA384" => Some("TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384"),
            "ECDHE-RSA-CHACHA20-POLY1305" => Some("TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256"),
            "ECDHE-ECDSA-AES128-GCM-SHA256" => Some("TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256"),
            "ECDHE-ECDSA-AES256-GCM-SHA384" => Some("TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384"),
            "ECDHE-ECDSA-CHACHA20-POLY1305" => {
                Some("TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256")
            }
            "AES128-GCM-SHA256" => Some("TLS_RSA_WITH_AES_128_GCM_SHA256"),
            "AES256-GCM-SHA384" => Some("TLS_RSA_WITH_AES_256_GCM_SHA384"),
            "CHACHA20-POLY1305" => Some("TLS_RSA_WITH_CHACHA20_POLY1305_SHA256"),
            _ => None,
        };
        if let Some(mapped) = mapped {
            list.push(mapped.to_owned());
        }
        list
    }
    let mut suites: Vec<rustls::SupportedCipherSuite> = Vec::new();
    // OpenSSL `!suite` exclusions (M5) applied to the resolved list.
    let mut excluded: Vec<String> = Vec::new();
    for token in spec.split(':') {
        let token = token.trim();
        if token.is_empty()
            || matches!(token, "DEFAULT" | "ALL" | "HIGH" | "MEDIUM" | "LOW" | "EXP")
            || token.starts_with('@')
        {
            continue;
        }
        let (token, negated) = match token.strip_prefix('!') {
            Some(rest) => (rest.trim(), true),
            None => (token, false),
        };
        if token.is_empty()
            || matches!(token, "DEFAULT" | "ALL" | "HIGH" | "MEDIUM" | "LOW" | "EXP")
            || token.starts_with('@')
        {
            continue;
        }
        let wanted = candidates(token);
        let found = base.cipher_suites.iter().find(|suite| {
            let name = cipher_suite_name(suite);
            wanted.iter().any(|candidate| name == normalize(candidate))
        });
        match found {
            Some(suite) => {
                if negated {
                    excluded.push(cipher_suite_name(suite));
                } else if !suites
                    .iter()
                    .any(|existing| cipher_suite_name(existing) == cipher_suite_name(suite))
                {
                    suites.push(*suite);
                }
            }
            None => return Err(UNSUPPORTED.throw(ctx)),
        }
    }
    if !excluded.is_empty() {
        suites.retain(|suite| !excluded.contains(&cipher_suite_name(suite)));
    }
    if suites.is_empty() {
        return Err(UNSUPPORTED.throw(ctx));
    }
    Ok(Arc::new(rustls::crypto::CryptoProvider {
        cipher_suites: suites,
        kx_groups: base.kx_groups.clone(),
        signature_verification_algorithms: base.signature_verification_algorithms,
        secure_random: base.secure_random,
        key_provider: base.key_provider,
    }))
}

/// RFC 5077 ticketer driven by a 48-byte OpenSSL ticket key. Key material
/// is zeroized on drop (M6).
#[derive(Clone)]
struct Rfc5077Ticketer {
    key: zeroize::Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Rfc5077Ticketer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rfc5077Ticketer(..)")
    }
}

impl rustls::server::ProducesTickets for Rfc5077Ticketer {
    fn enabled(&self) -> bool {
        true
    }
    fn lifetime(&self) -> u32 {
        86_400
    }
    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        vaeljs_node_core::net::rfc5077_encrypt_ticket(&self.key, plain)
    }
    fn decrypt(&self, cipher: &[u8]) -> Option<Vec<u8>> {
        vaeljs_node_core::net::rfc5077_decrypt_ticket(&self.key, cipher)
    }
}

/// Accepts any presented client certificate for the handshake (NTLS-02).
/// Nothing is recorded: `authorized` is re-derived at completion by
/// re-running the inner verifier (retained in `ServerAuthContext`)
/// against `conn.peer_certificates()` (C1).
#[derive(Debug)]
struct AcceptAnyClientVerifier {
    inner: Arc<dyn rustls::server::danger::ClientCertVerifier>,
}

impl rustls::server::danger::ClientCertVerifier for AcceptAnyClientVerifier {
    fn client_auth_mandatory(&self) -> bool {
        false
    }
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        self.inner.root_hint_subjects()
    }
    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        Ok(rustls::server::danger::ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Per-SNI certificate selection for `Server.addContext`.
#[derive(Debug)]
struct SniCertResolver {
    default: Arc<rustls::sign::CertifiedKey>,
    by_name: std::collections::HashMap<String, Arc<rustls::sign::CertifiedKey>>,
}

impl rustls::server::ResolvesServerCert for SniCertResolver {
    fn resolve(
        &self,
        client_hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        // Non-SNI clients get the default certificate (M5).
        let Some(name) = client_hello.server_name() else {
            return Some(self.default.clone());
        };
        let name = name.to_ascii_lowercase();
        if let Some(key) = self.by_name.get(&name) {
            return Some(key.clone());
        }
        let mut labels = name.splitn(2, '.');
        if let (Some(_first), Some(rest)) = (labels.next(), labels.next())
            && let Some(key) = self.by_name.get(&format!("*.{rest}"))
        {
            return Some(key.clone());
        }
        Some(self.default.clone())
    }
}

pub(crate) fn authorization_error_code(err: &rustls::Error) -> &'static str {
    use rustls::{CertificateError, Error};
    match err {
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        ) => "ERR_TLS_CERT_ALTNAME_INVALID",
        Error::InvalidCertificate(CertificateError::UnknownIssuer) => {
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE"
        }
        Error::InvalidCertificate(
            CertificateError::Expired | CertificateError::ExpiredContext { .. },
        ) => "CERT_HAS_EXPIRED",
        Error::InvalidCertificate(
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. },
        ) => "CERT_NOT_YET_VALID",
        Error::InvalidCertificate(CertificateError::Revoked) => "CERT_REVOKED",
        Error::InvalidCertificate(_) => "ERR_TLS_CERT_INVALID",
        _ => "ERR_TLS_HANDSHAKE_FAILED",
    }
}

#[derive(Clone)]
pub(crate) struct Client {
    config: Arc<rustls::ClientConfig>,
    name: Option<ServerName<'static>>,
    bytes: Arc<Vec<ByteReservation>>,
    auth: Arc<ClientAuthContext>,
    /// Per-connection session store selected from the supplied `session`
    /// token (REV-3); registered under the issued token on completion.
    pub(crate) session_store: Arc<rustls::client::ClientSessionMemoryCache>,
}

pub(crate) struct Server {
    config: Arc<rustls::ServerConfig>,
    bytes: Arc<Vec<ByteReservation>>,
    pub(crate) auth: Option<Arc<ServerAuthContext>>,
    pub(crate) own_leaf_der: Option<Vec<u8>>,
}

pub(crate) enum Side<'a> {
    Client(&'a Client, Option<&'a str>),
    Server(&'a Server),
}

impl Side<'_> {
    pub(crate) fn client_auth(&self) -> Option<Arc<ClientAuthContext>> {
        match self {
            Self::Client(client, _) => Some(client.auth.clone()),
            Self::Server(_) => None,
        }
    }

    pub(crate) fn server_auth(&self) -> Option<Arc<ServerAuthContext>> {
        match self {
            Self::Client(_, _) => None,
            Self::Server(server) => server.auth.clone(),
        }
    }

    pub(crate) fn client_session_store(
        &self,
    ) -> Option<Arc<rustls::client::ClientSessionMemoryCache>> {
        match self {
            Self::Client(client, _) => Some(client.session_store.clone()),
            Self::Server(_) => None,
        }
    }

    pub(crate) fn own_leaf_der(&self) -> Option<Vec<u8>> {
        match self {
            Self::Client(_, _) => None,
            Self::Server(server) => server.own_leaf_der.clone(),
        }
    }

    /// The effective peer name this connection will verify against (the
    /// same resolution `connection()` performs), retained on the socket
    /// for completion-time re-verification (C1).
    pub(crate) fn client_name(&self, tcp: &TcpStream) -> NetResult<Option<ServerName<'static>>> {
        match self {
            Self::Client(client, host) => {
                if let Some(name) = &client.name {
                    return Ok(Some(name.clone()));
                }
                let name: ServerName<'static> = match host {
                    Some(host) => {
                        let owned: String = (*host).to_owned();
                        ServerName::try_from(owned).map_err(|_| INVALID)?
                    }
                    None => ServerName::from(tcp.peer_addr().map_err(NetError::io)?.ip()),
                };
                Ok(Some(name))
            }
            Self::Server(_) => Ok(None),
        }
    }

    pub(crate) fn connection(
        self,
        tcp: &TcpStream,
    ) -> NetResult<(rustls::Connection, Arc<Vec<ByteReservation>>)> {
        match self {
            Self::Client(client, host) => {
                let name = match (&client.name, host) {
                    (Some(name), _) => name.clone(),
                    (None, Some(host)) => {
                        ServerName::try_from(host.to_owned()).map_err(|_| INVALID)?
                    }
                    (None, None) => ServerName::from(tcp.peer_addr().map_err(NetError::io)?.ip()),
                };
                let conn = rustls::ClientConnection::new(client.config.clone(), name)
                    .map_err(protocol_error)?;
                Ok((rustls::Connection::Client(conn), client.bytes.clone()))
            }
            Self::Server(server) => {
                let conn =
                    rustls::ServerConnection::new(server.config.clone()).map_err(protocol_error)?;
                Ok((rustls::Connection::Server(conn), server.bytes.clone()))
            }
        }
    }
}

pub(super) fn protocol_error(error: rustls::Error) -> NetError {
    use rustls::{CertificateError, Error};
    match error {
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        ) => NetError(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "TLS peer name is not covered by the certificate",
        ),
        Error::InvalidCertificate(CertificateError::UnknownIssuer) => NetError(
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            "TLS peer issuer is not trusted",
        ),
        Error::InvalidCertificate(_) => NetError(
            authorization_error_code(&error),
            "TLS peer certificate failed verification",
        ),
        _ => NetError(
            "ERR_TLS_HANDSHAKE_FAILED",
            "TLS protocol negotiation failed",
        ),
    }
}

struct Material<'a> {
    control: &'a Control,
    held: Vec<ByteReservation>,
    pem: usize,
    certs: usize,
}

impl<'a> Material<'a> {
    fn new(control: &'a Control) -> Self {
        Self {
            control,
            held: Vec::new(),
            pem: 0,
            certs: 0,
        }
    }

    fn charge(&mut self, ctx: &Ctx<'_>, len: usize, pem: bool) -> Result<()> {
        if pem {
            self.pem = self.pem.saturating_add(len);
            if self.pem > MAX_PEM {
                return Err(NetError("ERR_OUT_OF_RANGE", "TLS PEM input exceeds 1 MiB").throw(ctx));
            }
        }
        self.held
            .push(self.control.reserve(len).map_err(|e| e.throw(ctx))?);
        Ok(())
    }

    fn bytes<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        value: Value<'js>,
        limit: usize,
        pem: bool,
    ) -> Result<Vec<u8>> {
        let len_error =
            || NetError("ERR_OUT_OF_RANGE", "TLS data exceeds its length limit").throw(ctx);
        if let Some(text) = value.as_string() {
            // String length is queried without allocating UTF-8 on the host.
            // Allow four bytes per UTF-16 code unit temporarily, then charge
            // the exact UTF-8 length for the owned provider inputs.
            let len = crate::node_compat::network_string_length(ctx, text)?;
            if len > limit {
                return Err(len_error());
            }
            let _temporary = self.control.reserve(len * 4).map_err(|e| e.throw(ctx))?;
            let bytes = text.to_string()?.into_bytes();
            if bytes.len() > limit {
                return Err(len_error());
            }
            self.charge(ctx, bytes.len(), pem)?;
            return Ok(bytes);
        }
        with_uint8_array_bytes_non_shared(ctx, &value, "Expected TLS text or a byte view", |view| {
            if view.len() > limit {
                return Err(len_error());
            }
            self.charge(ctx, view.len(), pem)?;
            Ok(view.to_vec())
        })
    }

    fn certs<'js>(
        &mut self,
        opts: &Options<'js>,
        name: &str,
    ) -> Result<Option<Vec<CertificateDer<'static>>>> {
        let value = opts.value(name)?;
        if absent(&value) {
            return Ok(None);
        }
        let ctx = &opts.0;
        let mut result = Vec::new();
        let mut one = |value| {
            let pem = self.bytes(ctx, value, MAX_PEM, true)?;
            if !pem_shape(&pem, &[b"CERTIFICATE"]) {
                return Err(BAD_CERT.throw(ctx));
            }
            let before = result.len();
            for cert in CertificateDer::pem_slice_iter(&pem) {
                self.certs += 1;
                if self.certs > MAX_CERTS {
                    return Err(
                        NetError("ERR_OUT_OF_RANGE", "TLS input exceeds 128 certificates")
                            .throw(ctx),
                    );
                }
                result.push(cert.map_err(|_| BAD_CERT.throw(ctx))?);
            }
            if result.len() == before {
                return Err(BAD_CERT.throw(ctx));
            }
            Ok(())
        };
        if let Some(list) = value.as_array() {
            if list.len() > MAX_CERTS {
                return Err(BAD_CERT.throw(ctx));
            }
            for i in 0..list.len() {
                one(list.get(i)?)?;
            }
        } else {
            one(value)?;
        }
        Ok(Some(result))
    }

    fn alpn(&mut self, opts: &Options<'_>) -> Result<Vec<Vec<u8>>> {
        let value = opts.value("ALPNProtocols")?;
        if absent(&value) {
            return Ok(Vec::new());
        }
        let ctx = &opts.0;
        let mut protocols = Vec::new();
        if let Some(list) = value.as_array() {
            if list.len() > MAX_ALPN / 2 {
                return Err(INVALID.throw(ctx));
            }
            let mut len = 0;
            for i in 0..list.len() {
                let protocol = self.bytes(ctx, list.get(i)?, 255, false)?;
                len += protocol.len() + 1;
                if protocol.is_empty() || len > MAX_ALPN {
                    return Err(INVALID.throw(ctx));
                }
                self.charge(ctx, 32, false)?;
                protocols.push(protocol);
            }
        } else {
            let packed = self.bytes(ctx, value, MAX_ALPN, false)?;
            let mut rest = packed.as_slice();
            while let Some((&length, next)) = rest.split_first() {
                let length = usize::from(length);
                if length == 0 || length > next.len() {
                    return Err(INVALID.throw(ctx));
                }
                let (protocol, tail) = next.split_at(length);
                self.charge(ctx, length + 32, false)?;
                protocols.push(protocol.to_vec());
                rest = tail;
            }
        }
        Ok(protocols)
    }

    fn identity(
        &mut self,
        opts: &Options<'_>,
    ) -> Result<Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>> {
        let certs = self.certs(opts, "cert")?;
        let key = opts.value("key")?;
        match (certs, absent(&key)) {
            (None, true) => Ok(None),
            (Some(certs), false) if !certs.is_empty() => {
                let pem = zeroize::Zeroizing::new(self.bytes(&opts.0, key, MAX_PEM, true)?);
                if !pem_shape(
                    &pem,
                    &[b"PRIVATE KEY", b"RSA PRIVATE KEY", b"EC PRIVATE KEY"],
                ) {
                    return Err(BAD_KEY.throw(&opts.0));
                }
                let mut keys = PrivateKeyDer::pem_slice_iter(&pem);
                let key = keys
                    .next()
                    .and_then(std::result::Result::ok)
                    .filter(|_| keys.next().is_none())
                    .ok_or_else(|| BAD_KEY.throw(&opts.0))?;
                Ok(Some((certs, key)))
            }
            _ => Err(INVALID.throw(&opts.0)),
        }
    }

    fn roots(&mut self, opts: &Options<'_>) -> Result<rustls::RootCertStore> {
        let mut roots = rustls::RootCertStore::empty();
        if let Some(certs) = self.certs(opts, "ca")? {
            for cert in certs {
                roots.add(cert).map_err(|_| BAD_CERT.throw(&opts.0))?;
            }
        } else {
            self.charge(
                &opts.0,
                webpki_roots::TLS_SERVER_ROOTS.len()
                    * std::mem::size_of_val(&webpki_roots::TLS_SERVER_ROOTS[0]),
                false,
            )?;
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        Ok(roots)
    }
}

fn versions(opts: &Options<'_>) -> Result<&'static [&'static rustls::SupportedProtocolVersion]> {
    let min = opts.text("minVersion", 16)?;
    let max = opts.text("maxVersion", 16)?;
    versions_from(&opts.0, min.as_deref(), max.as_deref())
}

fn versions_from(
    ctx: &Ctx<'_>,
    min: Option<&str>,
    max: Option<&str>,
) -> Result<&'static [&'static rustls::SupportedProtocolVersion]> {
    static BOTH: &[&rustls::SupportedProtocolVersion] =
        &[&rustls::version::TLS13, &rustls::version::TLS12];
    static TLS13: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];
    static TLS12: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
    match (min, max) {
        (None | Some("TLSv1.2"), None | Some("TLSv1.3")) => Ok(BOTH),
        (Some("TLSv1.3"), None | Some("TLSv1.3")) => Ok(TLS13),
        (None | Some("TLSv1.2"), Some("TLSv1.2")) => Ok(TLS12),
        _ => Err(BAD_VERSION.throw(ctx)),
    }
}

/// Fresh per-connection session store (REV-3).
pub(crate) fn fresh_session_store() -> Arc<rustls::client::ClientSessionMemoryCache> {
    Arc::new(rustls::client::ClientSessionMemoryCache::new(1024))
}

/// Selects the session store for a supplied token: the store registered
/// for that exact `getSession()` token, or a fresh store for omitted /
/// bogus tokens (which therefore can never resume).
pub(crate) fn select_session_store(
    control: &Control,
    session: Option<&[u8]>,
) -> Arc<rustls::client::ClientSessionMemoryCache> {
    if let Some(token) = session
        && let Ok(sessions) = control.tls_sessions.lock()
        && let Some(store) = sessions.get(token)
    {
        return store.clone();
    }
    fresh_session_store()
}

/// Registers `store` under the token issued for a completed connection
/// (REV-3), bounded to 64 entries.
pub(crate) fn register_session_store(
    control: &Control,
    token: &[u8],
    store: Arc<rustls::client::ClientSessionMemoryCache>,
) {
    if token.is_empty() {
        return;
    }
    if let Ok(mut sessions) = control.tls_sessions.lock() {
        if !sessions.contains_key(token)
            && sessions.len() >= 64
            && let Some(oldest) = sessions.keys().next().cloned()
        {
            sessions.remove(&oldest);
        }
        sessions.insert(token.to_vec(), store);
    }
}

impl Client {
    pub(crate) fn parse(opts: &Options<'_>, control: &Control) -> Result<Self> {
        Self::parse_with_alpn(opts, control, None)
    }

    /// Validation-only parse for `tlsValidateSecureContext` (H5): builds a
    /// throwaway config without reading or populating the client cache.
    pub(crate) fn parse_for_validation(opts: &Options<'_>, control: &Control) -> Result<Self> {
        Self::parse_with_alpn_inner(opts, control, None, false)
    }

    /// Parses client TLS options. `alpn` overrides the caller's
    /// `ALPNProtocols`; the HTTP/2 transport forces `h2`.
    pub(crate) fn parse_with_alpn(
        opts: &Options<'_>,
        control: &Control,
        alpn: Option<Vec<Vec<u8>>>,
    ) -> Result<Self> {
        Self::parse_with_alpn_inner(opts, control, alpn, true)
    }

    fn parse_with_alpn_inner(
        opts: &Options<'_>,
        control: &Control,
        alpn: Option<Vec<Vec<u8>>>,
        use_cache: bool,
    ) -> Result<Self> {
        // L3/H5: every option is read and every PEM parsed exactly ONCE
        // into locals / a single Material; the fingerprint and the built
        // config both consume those same values (no TOCTOU re-reads, no
        // double budget reservations).
        let ctx = &opts.0;
        let ciphers = opts.text("ciphers", 8192)?;
        let reject_unauthorized = opts.get::<bool>("rejectUnauthorized")? != Some(false);
        let check_identity = opts.get::<bool>("checkServerIdentity")?.unwrap_or(false);
        let sni = opts.text("servername", 253)?;
        let peer_identity = opts.text("peerIdentity", 253)?;
        let name = peer_identity
            .clone()
            .or_else(|| sni.clone().filter(|name| !name.is_empty()))
            .map(ServerName::try_from)
            .transpose()
            .map_err(|_| INVALID.throw(ctx))?;
        let min_version = opts.text("minVersion", 16)?;
        let max_version = opts.text("maxVersion", 16)?;

        let mut material = Material::new(control);
        let ca_certs = material.certs(opts, "ca")?;
        let identity = material.identity(opts)?;
        let alpn_list = match alpn {
            Some(list) => list,
            None => material.alpn(opts)?,
        };
        let session_value = opts.value("session")?;
        let session_bytes: Option<Vec<u8>> = if absent(&session_value) {
            None
        } else {
            Some(material.bytes(ctx, session_value, 64 * 1024, false)?)
        };
        let session_store = select_session_store(control, session_bytes.as_deref());

        // H5: SHA-256 fingerprint over length-prefixed, domain-separated
        // fields. `servername`/`peerIdentity` are excluded (only the
        // derived `enable_sni` bool shapes the config), `ca: None` is
        // discriminated from an empty CA list, and the private key
        // contributes only its SHA-256 digest — never raw key bytes/hex.
        let fingerprint = {
            fn feed(buf: &mut Vec<u8>, label: &str, value: &[u8]) {
                buf.extend_from_slice(label.as_bytes());
                buf.push(0);
                buf.extend_from_slice(&(value.len() as u64).to_le_bytes());
                buf.extend_from_slice(value);
            }
            let buf = zeroize::Zeroizing::new({
                let mut buf: Vec<u8> = Vec::new();
                feed(
                    &mut buf,
                    "ciphers",
                    ciphers.as_deref().unwrap_or("").as_bytes(),
                );
                feed(
                    &mut buf,
                    "minVersion",
                    min_version.as_deref().unwrap_or("").as_bytes(),
                );
                feed(
                    &mut buf,
                    "maxVersion",
                    max_version.as_deref().unwrap_or("").as_bytes(),
                );
                feed(
                    &mut buf,
                    "enable_sni",
                    &[u8::from(sni.as_deref() != Some(""))],
                );
                feed(
                    &mut buf,
                    "rejectUnauthorized",
                    &[u8::from(reject_unauthorized)],
                );
                feed(&mut buf, "checkServerIdentity", &[u8::from(check_identity)]);
                for proto in &alpn_list {
                    feed(&mut buf, "alpn", proto);
                }
                feed(&mut buf, "has_ca", &[u8::from(ca_certs.is_some())]);
                if let Some(ca) = &ca_certs {
                    for cert in ca {
                        feed(&mut buf, "ca_cert", cert.as_ref());
                    }
                }
                feed(&mut buf, "has_identity", &[u8::from(identity.is_some())]);
                if let Some((certs, key_der)) = &identity {
                    for cert in certs {
                        feed(&mut buf, "client_cert", cert.as_ref());
                    }
                    let key_hash = vaeljs_node_core::net::sha256_digest(key_der.secret_der());
                    feed(&mut buf, "key_sha256", &key_hash);
                }
                buf
            });
            let digest = vaeljs_node_core::net::sha256_digest(&buf);
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };

        // rustls resumes only for the *same* verifier/creds instances, so
        // equivalent configs are cached per Control (NTLS-08). A hit
        // clones the cached config (sharing those Arcs), swaps in this
        // connection's session store (REV-3), this connection's peer
        // name, and this parse's byte reservations — cached entries pin
        // no ByteReservations indefinitely (H5).
        if use_cache
            && let Ok(cache) = control.tls_clients.lock()
            && let Some(cached) = cache.map.get(&fingerprint)
        {
            let mut hit = (**cached).clone();
            hit.name = name.clone();
            hit.bytes = Arc::new(material.held);
            hit.session_store = session_store.clone();
            let mut cfg = (*cached.config).clone();
            cfg.resumption = rustls::client::Resumption::store(session_store);
            hit.config = Arc::new(cfg);
            return Ok(hit);
        }

        let provider = provider_with_ciphers(ctx, ciphers.as_deref())?;
        let roots = {
            let mut store = rustls::RootCertStore::empty();
            match &ca_certs {
                Some(certs) => {
                    for cert in certs {
                        store.add(cert.clone()).map_err(|_| BAD_CERT.throw(ctx))?;
                    }
                }
                None => {
                    material.charge(
                        ctx,
                        webpki_roots::TLS_SERVER_ROOTS.len()
                            * std::mem::size_of_val(&webpki_roots::TLS_SERVER_ROOTS[0]),
                        false,
                    )?;
                    store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                }
            }
            Arc::new(store)
        };
        let native =
            rustls::client::WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
                .build()
                .map_err(|_| BAD_CERT.throw(ctx))?;
        let inner: Arc<dyn rustls::client::danger::ServerCertVerifier> = native;
        let auth = Arc::new(ClientAuthContext {
            reject_unauthorized,
            skip_name_check: check_identity,
            verifier: inner.clone(),
        });
        let verifier = Arc::new(RecordingVerifier {
            inner,
            allow_invalid: !reject_unauthorized,
            skip_name_check: check_identity,
        });
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions_from(
                ctx,
                min_version.as_deref(),
                max_version.as_deref(),
            )?)
            .map_err(|_| BAD_VERSION.throw(ctx))?
            .dangerous()
            .with_custom_certificate_verifier(verifier);
        let mut config = if let Some((certs, key)) = identity {
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|_| BAD_KEY.throw(ctx))?
        } else {
            builder.with_no_client_auth()
        };
        config.alpn_protocols = alpn_list;
        config.enable_sni = sni.as_deref() != Some("");
        config.resumption = rustls::client::Resumption::store(session_store.clone());
        let client = Self {
            config: Arc::new(config),
            name,
            bytes: Arc::new(material.held),
            auth,
            session_store,
        };
        if use_cache && let Ok(mut cache) = control.tls_clients.lock() {
            // H5: bounded FIFO cache (64); cached entries hold no
            // ByteReservations (the config already owns its parsed
            // material; per-connection clones re-charge via Material).
            if !cache.map.contains_key(&fingerprint) {
                cache.order.push_back(fingerprint.clone());
                while cache.map.len() >= 64
                    && let Some(oldest) = cache.order.pop_front()
                {
                    cache.map.remove(&oldest);
                }
                let mut cached = client.clone();
                cached.bytes = Arc::new(Vec::new());
                cache.map.insert(fingerprint, Arc::new(cached));
            }
        }
        Ok(client)
    }
}

impl Server {
    pub(crate) fn parse(opts: &Options<'_>, control: &Control) -> Result<Self> {
        Self::parse_with_alpn(opts, control, None)
    }

    /// Parses server TLS options. `alpn` overrides the caller's
    /// `ALPNProtocols`; the HTTP/2 transport offers `h2` and, when
    /// `allowHTTP1` is set, `http/1.1`.
    #[allow(unused_assignments)]
    pub(crate) fn parse_with_alpn(
        opts: &Options<'_>,
        control: &Control,
        alpn: Option<Vec<Vec<u8>>>,
    ) -> Result<Self> {
        let ctx = &opts.0;
        // A passphrase for an unencrypted key is ignored; encrypted keys
        // fail in identity() with BAD_KEY (JS decrypts supported forms).
        let ciphers = opts.text("ciphers", 8192)?;
        let request = opts.get::<bool>("requestCert")?.unwrap_or(false);
        let mut material = Material::new(control);
        let provider = provider_with_ciphers(ctx, ciphers.as_deref())?;
        let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions(opts)?)
            .map_err(|_| BAD_VERSION.throw(ctx))?;
        let mut auth: Option<Arc<ServerAuthContext>> = None;
        let builder = if request {
            if absent(&opts.value("ca")?) {
                if opts.get::<bool>("rejectUnauthorized")? != Some(false) {
                    return Err(INVALID.throw(ctx));
                }
                // NTLS-02: no client CA configured — accept any presented
                // certificate for the handshake; re-verify at completion.
                let mut roots = rustls::RootCertStore::empty();
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                let inner = rustls::server::WebPkiClientVerifier::builder_with_provider(
                    Arc::new(roots),
                    provider.clone(),
                )
                .allow_unauthenticated()
                .build()
                .map_err(|_| BAD_CERT.throw(ctx))?;
                let inner_dyn: Arc<dyn rustls::server::danger::ClientCertVerifier> = inner;
                auth = Some(Arc::new(ServerAuthContext {
                    request_cert: true,
                    verifier: Some(inner_dyn.clone()),
                    permissive_accept_any: true,
                }));
                let verifier = Arc::new(AcceptAnyClientVerifier { inner: inner_dyn });
                builder.with_client_cert_verifier(verifier)
            } else {
                let roots = material.roots(opts)?;
                let mut verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                    Arc::new(roots),
                    provider.clone(),
                );
                if opts.get::<bool>("rejectUnauthorized")? == Some(false) {
                    // Allow omission, never accept a presented invalid cert.
                    verifier = verifier.allow_unauthenticated();
                }
                let built = verifier.build().map_err(|_| BAD_CERT.throw(ctx))?;
                auth = Some(Arc::new(ServerAuthContext {
                    request_cert: true,
                    verifier: Some(built.clone()),
                    permissive_accept_any: false,
                }));
                builder.with_client_cert_verifier(built)
            }
        } else {
            material.certs(opts, "ca")?;
            auth = Some(Arc::new(ServerAuthContext {
                request_cert: false,
                verifier: None,
                permissive_accept_any: false,
            }));
            builder.with_no_client_auth()
        };
        let (certs, key) = material.identity(opts)?.ok_or_else(|| INVALID.throw(ctx))?;
        let own_leaf_der = certs.first().map(|cert| cert.as_ref().to_vec());
        // Per-SNI contexts (`addContext`) select a certified key by hostname.
        let sni_value = opts.value("sniContexts")?;
        let mut cfg = if !absent(&sni_value) {
            let Some(list) = sni_value.as_array() else {
                return Err(INVALID.throw(ctx));
            };
            if list.is_empty() {
                builder
                    .with_single_cert(certs, key)
                    .map_err(|_| BAD_KEY.throw(ctx))?
            } else if list.len() > 64 {
                // M5: bound SNI contexts (cumulative PEM is already
                // capped at 1 MiB by Material on this engine).
                return Err(
                    NetError("ERR_OUT_OF_RANGE", "TLS SNI context count exceeds 64 limit")
                        .throw(ctx),
                );
            } else {
                let make_key = |certs: Vec<CertificateDer<'static>>,
                                key: PrivateKeyDer<'static>|
                 -> Result<Arc<rustls::sign::CertifiedKey>> {
                    let signing = provider
                        .key_provider
                        .load_private_key(key)
                        .map_err(|_| BAD_KEY.throw(ctx))?;
                    Ok(Arc::new(rustls::sign::CertifiedKey::new(certs, signing)))
                };
                let default_key = make_key(certs, key)?;
                let mut by_name: std::collections::HashMap<
                    String,
                    Arc<rustls::sign::CertifiedKey>,
                > = std::collections::HashMap::new();
                for index in 0..list.len() {
                    let entry: Value<'_> = list.get(index)?;
                    let entry_obj = rquickjs::Object::from_js(ctx, entry.clone())
                        .map_err(|_| INVALID.throw(ctx))?;
                    let entry_opts = Options(ctx.clone(), Some(entry_obj));
                    let hostname = entry_opts
                        .text("hostname", 253)?
                        .ok_or_else(|| INVALID.throw(ctx))?;
                    let (entry_certs, entry_key) = material
                        .identity(&entry_opts)?
                        .ok_or_else(|| INVALID.throw(ctx))?;
                    let certified = make_key(entry_certs, entry_key)?;
                    by_name.insert(hostname.trim().to_ascii_lowercase(), certified);
                }
                builder.with_cert_resolver(Arc::new(SniCertResolver {
                    default: default_key,
                    by_name,
                }))
            }
        } else {
            builder
                .with_single_cert(certs, key)
                .map_err(|_| BAD_KEY.throw(ctx))?
        };
        cfg.alpn_protocols = match alpn {
            Some(alpn) => alpn,
            None => material.alpn(opts)?,
        };
        cfg.send_tls13_tickets = 1;
        let ticket_keys = opts.value("ticketKeys")?;
        if !absent(&ticket_keys) {
            let mut key_material = Material::new(control);
            let raw = key_material.bytes(ctx, ticket_keys, 48, false)?;
            if raw.len() != 48 {
                return Err(NetError(
                    "ERR_OUT_OF_RANGE",
                    "TLS ticket keys must be exactly 48 bytes",
                )
                .throw(ctx));
            }
            cfg.ticketer = Arc::new(Rfc5077Ticketer {
                key: zeroize::Zeroizing::new(raw),
            });
        }
        Ok(Self {
            config: Arc::new(cfg),
            bytes: Arc::new(material.held),
            auth,
            own_leaf_der,
        })
    }
}
