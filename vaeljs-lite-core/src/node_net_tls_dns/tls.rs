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

#[derive(Debug, Default, Clone)]
pub(crate) struct VerifyOutcome {
    pub(crate) authorized: bool,
    pub(crate) authorization_error: Option<String>,
}

/// Records the real WebPKI verification result while optionally letting the
/// handshake continue when `rejectUnauthorized: false` was requested.
#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<dyn rustls::client::danger::ServerCertVerifier>,
    allow_invalid: bool,
    outcome: Arc<Mutex<VerifyOutcome>>,
}

impl RecordingVerifier {
    fn record(&self, authorized: bool, error: Option<&rustls::Error>) {
        if let Ok(mut outcome) = self.outcome.lock() {
            outcome.authorized = authorized;
            outcome.authorization_error = error.map(|err| authorization_error_code(err).to_owned());
        }
    }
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
            Ok(verified) => {
                self.record(true, None);
                Ok(verified)
            }
            Err(err) => {
                self.record(false, Some(&err));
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

fn authorization_error_code(err: &rustls::Error) -> &'static str {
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

pub(crate) struct Client {
    config: Arc<rustls::ClientConfig>,
    name: Option<ServerName<'static>>,
    bytes: Arc<Vec<ByteReservation>>,
    outcome: Arc<Mutex<VerifyOutcome>>,
}

pub(crate) struct Server {
    config: Arc<rustls::ServerConfig>,
    bytes: Arc<Vec<ByteReservation>>,
}

pub(crate) enum Side<'a> {
    Client(&'a Client, Option<&'a str>),
    Server(&'a Server),
}

impl Side<'_> {
    pub(crate) fn auth_outcome(&self) -> Option<Arc<Mutex<VerifyOutcome>>> {
        match self {
            Self::Client(client, _) => Some(client.outcome.clone()),
            Self::Server(_) => None,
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
            "ERR_TLS_CERT_INVALID",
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
    static BOTH: &[&rustls::SupportedProtocolVersion] =
        &[&rustls::version::TLS13, &rustls::version::TLS12];
    static TLS13: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];
    static TLS12: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
    let min = opts.text("minVersion", 16)?;
    let max = opts.text("maxVersion", 16)?;
    match (min.as_deref(), max.as_deref()) {
        (None | Some("TLSv1.2"), None | Some("TLSv1.3")) => Ok(BOTH),
        (Some("TLSv1.3"), None | Some("TLSv1.3")) => Ok(TLS13),
        (None | Some("TLSv1.2"), Some("TLSv1.2")) => Ok(TLS12),
        _ => Err(BAD_VERSION.throw(&opts.0)),
    }
}

#[allow(deprecated)] // Lite deliberately uses the already-locked ring provider.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl Client {
    pub(crate) fn parse(opts: &Options<'_>, control: &Control) -> Result<Self> {
        Self::parse_with_alpn(opts, control, None)
    }

    /// Parses client TLS options. `alpn` overrides the caller's
    /// `ALPNProtocols`; the HTTP/2 transport forces `h2`.
    pub(crate) fn parse_with_alpn(
        opts: &Options<'_>,
        control: &Control,
        alpn: Option<Vec<Vec<u8>>>,
    ) -> Result<Self> {
        let ctx = &opts.0;
        if !absent(&opts.value("ciphers")?) {
            return Err(UNSUPPORTED.throw(ctx));
        }
        let reject_unauthorized = opts.get::<bool>("rejectUnauthorized")? != Some(false);
        let sni = opts.text("servername", 253)?;
        let name = opts
            .text("peerIdentity", 253)?
            .or_else(|| sni.clone().filter(|name| !name.is_empty()))
            .map(ServerName::try_from)
            .transpose()
            .map_err(|_| INVALID.throw(ctx))?;
        let mut material = Material::new(control);
        let provider = provider();
        let roots = Arc::new(material.roots(opts)?);
        let native =
            rustls::client::WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
                .build()
                .map_err(|_| BAD_CERT.throw(ctx))?;
        let outcome = Arc::new(Mutex::new(VerifyOutcome::default()));
        let inner: Arc<dyn rustls::client::danger::ServerCertVerifier> = native;
        let verifier = Arc::new(RecordingVerifier {
            inner,
            allow_invalid: !reject_unauthorized,
            outcome: outcome.clone(),
        });
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions(opts)?)
            .map_err(|_| BAD_VERSION.throw(ctx))?
            .dangerous()
            .with_custom_certificate_verifier(verifier);
        let mut config = if let Some((certs, key)) = material.identity(opts)? {
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|_| BAD_KEY.throw(ctx))?
        } else {
            builder.with_no_client_auth()
        };
        config.alpn_protocols = match alpn {
            Some(alpn) => alpn,
            None => material.alpn(opts)?,
        };
        config.enable_sni = sni.as_deref() != Some("");
        config.resumption = rustls::client::Resumption::disabled();
        Ok(Self {
            config: Arc::new(config),
            name,
            bytes: Arc::new(material.held),
            outcome,
        })
    }
}

impl Server {
    pub(crate) fn parse(opts: &Options<'_>, control: &Control) -> Result<Self> {
        Self::parse_with_alpn(opts, control, None)
    }

    /// Parses server TLS options. `alpn` overrides the caller's
    /// `ALPNProtocols`; the HTTP/2 transport offers `h2` and, when
    /// `allowHTTP1` is set, `http/1.1`.
    pub(crate) fn parse_with_alpn(
        opts: &Options<'_>,
        control: &Control,
        alpn: Option<Vec<Vec<u8>>>,
    ) -> Result<Self> {
        let ctx = &opts.0;
        if !absent(&opts.value("passphrase")?) {
            return Err(BAD_KEY.throw(ctx));
        }
        if !absent(&opts.value("ciphers")?) {
            return Err(UNSUPPORTED.throw(ctx));
        }
        let request = opts.get::<bool>("requestCert")?.unwrap_or(false);
        let mut material = Material::new(control);
        let provider = provider();
        let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions(opts)?)
            .map_err(|_| BAD_VERSION.throw(ctx))?;
        let builder = if request {
            if absent(&opts.value("ca")?) {
                return Err(INVALID.throw(ctx));
            }
            let roots = material.roots(opts)?;
            let mut verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider,
            );
            if opts.get::<bool>("rejectUnauthorized")? == Some(false) {
                // Allow omission, never accept a presented invalid cert.
                verifier = verifier.allow_unauthenticated();
            }
            builder.with_client_cert_verifier(verifier.build().map_err(|_| BAD_CERT.throw(ctx))?)
        } else {
            material.certs(opts, "ca")?;
            builder.with_no_client_auth()
        };
        let (certs, key) = material.identity(opts)?.ok_or_else(|| INVALID.throw(ctx))?;
        let mut config = builder
            .with_single_cert(certs, key)
            .map_err(|_| BAD_KEY.throw(ctx))?;
        config.alpn_protocols = match alpn {
            Some(alpn) => alpn,
            None => material.alpn(opts)?,
        };
        config.send_tls13_tickets = 0;
        Ok(Self {
            config: Arc::new(config),
            bytes: Arc::new(material.held),
        })
    }
}
