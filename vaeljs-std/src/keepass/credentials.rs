//! Master-key assembly for `vael:keepass`.
//!
//! The password and key-file bytes live only for the `KdbxCredentials` value
//! passed to `KdbxFile::load` / `KdbxFile::save`. That type zeroizes on drop.
//! The handle never retains a credential.

use std::fmt;

use neotales_keepass::{KdbxCredentials, KdbxKeyFile};
use zeroize::Zeroize;

use super::error::{KeePassError, KeePassErrorCode};
use super::limits::MAX_KEY_FILE_BYTES;

/// Master-key material supplied by the caller.
///
/// `Debug` never prints the password or key-file bytes, and both are zeroized
/// when the value is dropped.
#[derive(Clone, Default)]
pub struct CredentialInput {
    /// Master password. An empty string is rejected.
    pub password: Option<String>,
    /// Raw key-file bytes. Parsed by the crate; never returned.
    pub key_file: Option<Vec<u8>>,
    /// Key-file path. Read inside [`build_credentials`] so async open/save can
    /// perform the I/O off the JavaScript thread. Mutually exclusive with
    /// `key_file`.
    pub key_file_path: Option<String>,
}

impl fmt::Debug for CredentialInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialInput")
            .field(
                "password",
                &self
                    .password
                    .as_ref()
                    .map(|value| format!("<redacted:{} bytes>", value.len())),
            )
            .field(
                "key_file",
                &self
                    .key_file
                    .as_ref()
                    .map(|value| format!("<redacted:{} bytes>", value.len())),
            )
            .field(
                "key_file_path",
                &self
                    .key_file_path
                    .as_ref()
                    .map(|value| format!("<path:{} bytes>", value.len())),
            )
            .finish()
    }
}

impl Zeroize for CredentialInput {
    fn zeroize(&mut self) {
        if let Some(password) = &mut self.password {
            password.zeroize();
        }
        if let Some(key_file) = &mut self.key_file {
            key_file.zeroize();
        }
        if let Some(path) = &mut self.key_file_path {
            path.zeroize();
        }
    }
}

impl Drop for CredentialInput {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl CredentialInput {
    /// Returns whether neither a password nor a key file was supplied.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.key_file.is_none() && self.key_file_path.is_none()
    }
}

/// Builds crate credentials from caller input.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_INVALID` when both components are missing, the
/// password is empty, or the key file is empty. A key file above 64 KiB is
/// `VAEL_KEEPASS_LIMIT`; a malformed key file is `VAEL_KEEPASS_MALFORMED`.
pub fn build_credentials(input: &CredentialInput) -> Result<KdbxCredentials, KeePassError> {
    if input.is_empty() {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "a password or keyFile is required",
        ));
    }
    let password = match input.password.as_deref() {
        Some("") => {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "master password must not be empty",
            ));
        }
        Some(password) if password.len() > super::limits::MAX_SECRET_BYTES => {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "master password exceeds the configured limit",
            ));
        }
        Some(password) => Some(zeroize::Zeroizing::new(password.as_bytes().to_vec())),
        None => None,
    };
    let mut providers: Vec<Box<dyn neotales_keepass::CredentialProvider + Send>> = Vec::new();
    let path_bytes = if let Some(path) = &input.key_file_path {
        Some(zeroize::Zeroizing::new(super::file::read_key_file(path)?))
    } else {
        None
    };
    let key_bytes = input
        .key_file
        .as_deref()
        .or(path_bytes.as_deref().map(Vec::as_slice));
    if let Some(bytes) = key_bytes {
        if bytes.is_empty() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "key file must not be empty",
            ));
        }
        if bytes.len() > MAX_KEY_FILE_BYTES {
            return Err(KeePassError::new(
                KeePassErrorCode::Limit,
                "key file exceeds the configured limit",
            ));
        }
        let key_file = KdbxKeyFile::parse(bytes).map_err(KeePassError::from_kdbx)?;
        providers.push(Box::new(key_file));
    }
    let credentials =
        KdbxCredentials::from_parts(password.as_deref().map(Vec::as_slice), providers);
    // Zeroizing drops wipe the password and key-file copies, including on error.
    drop(password);
    drop(path_bytes);
    credentials.map_err(KeePassError::from_kdbx)
}
