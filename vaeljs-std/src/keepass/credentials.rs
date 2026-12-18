//! Master-key assembly for `vael:keepass`.
//!
//! The password and key-file bytes live only for the `KdbxCredentials` value
//! passed to `KdbxFile::load` / `KdbxFile::save`. That type zeroizes on drop.
//! Since the pre-0.1.0 constructable-`Database` overhaul, a handle *does*
//! retain one [`CredentialInput`] in Rust (see [`HandleEntry`]) so zero-arg
//! `save()` / `toBytes()` work after `open()` / `openFile()`. That retained
//! value lives strictly inside the Rust handle table — never on a JS
//! property, closure, or plain JS string — and its `Drop` zeroizes it on
//! `close()`, dispose, async dispose, or `FinalizationRegistry` cleanup.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use neotales_keepass::{KdbxCredentials, KdbxKeyFile};
use zeroize::{Zeroize, Zeroizing};

use super::database::Vault;
use super::error::{KeePassError, KeePassErrorCode};
use super::limits::{Limits, MAX_KEY_FILE_BYTES};

/// Master-key material supplied by the caller.
///
/// `Debug` never prints the password or key-file bytes, and both are zeroized
/// when the value is dropped.
#[derive(Clone, Default)]
pub struct CredentialInput {
    /// Master password. An empty string is rejected.
    pub password: Option<String>,
    /// Raw key-file bytes. Parsed by the crate; never returned. Zeroized on
    /// drop (including when this input is replaced or the handle closes).
    pub key_file: Option<Zeroizing<Vec<u8>>>,
    /// Key-file path. Resolved exactly once by [`resolve_key_file_once`]
    /// into [`CredentialInput::key_file`] before the input is retained, so a
    /// later modification or deletion of the file cannot change the key
    /// between `open()` and `save()`. Retained inputs never carry a path.
    /// Mutually exclusive with `key_file`.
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

    /// Resolves a `key_file_path` into owned key bytes exactly once.
    ///
    /// See [`resolve_key_file_once`].
    ///
    /// # Errors
    ///
    /// Same errors as [`resolve_key_file_once`].
    pub fn resolve_key_file_once(&mut self) -> Result<(), KeePassError> {
        resolve_key_file_once(self)
    }
}

/// Reads and validates a `keyFilePath` key file exactly once, storing the
/// bytes in `input.key_file` and clearing `input.key_file_path`.
///
/// Hosts call this when parsing credentials that may be retained by a
/// handle, so the retained [`CredentialInput`] never carries a path: a
/// key file modified or deleted after `open()` (or after a pending handle
/// is constructed) cannot substitute a different key at `save()` time,
/// and `toBytes()` never performs unexpected disk I/O for a path the
/// caller supplied earlier. The stored bytes live in a
/// `Zeroizing<Vec<u8>>` and are wiped when the input drops.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_INVALID` for an empty key file and the mapped
/// [`super::file::read_key_file`] error (I/O, unsafe path, or limit)
/// otherwise.
pub fn resolve_key_file_once(input: &mut CredentialInput) -> Result<(), KeePassError> {
    if input.key_file.is_some() {
        // Parsing already rejects path+bytes together; defensively drop
        // any path so a retained input never re-reads the file.
        if let Some(mut path) = input.key_file_path.take() {
            path.zeroize();
        }
        return Ok(());
    }
    if let Some(mut path) = input.key_file_path.take() {
        let result = super::file::read_key_file(&path);
        path.zeroize();
        let bytes = result?;
        if bytes.is_empty() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "key file must not be empty",
            ));
        }
        input.key_file = Some(Zeroizing::new(bytes));
    }
    Ok(())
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
        .as_ref()
        .map(|bytes| bytes.as_slice())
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

/// A validated pending source for `new Database(path, credentials, options?)`
/// or `new Database(bytes, credentials, options?)`.
///
/// The byte form owns a cloned `Zeroizing<Vec<u8>>` that is wiped when the
/// pending handle is opened, closed, disposed, or collected.
#[derive(Clone)]
pub enum PendingSource {
    /// Open the vault file at this path.
    File(String),
    /// Open from these in-memory KDBX bytes.
    Bytes(Zeroizing<Vec<u8>>),
}

impl fmt::Debug for PendingSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => formatter
                .debug_tuple("File")
                .field(&format!("<path:{} bytes>", path.len()))
                .finish(),
            Self::Bytes(bytes) => formatter
                .debug_tuple("Bytes")
                .field(&format!("<redacted:{} bytes>", bytes.len()))
                .finish(),
        }
    }
}

impl PendingSource {
    /// Approximate reserved bytes for async-job admission accounting.
    #[must_use]
    pub fn reserved_bytes(&self) -> usize {
        match self {
            Self::File(path) => path.len(),
            Self::Bytes(bytes) => bytes.len(),
        }
    }
}

/// One Rust handle-table entry: an opened vault, or a pending
/// not-yet-opened source, plus the retained credentials and bound file path.
///
/// Invariants:
/// * Exactly one of `vault` / `pending` is `Some` while the entry lives in
///   the table; `close()` removes the whole entry.
/// * `credentials` is the retained Rust-only [`CredentialInput`]. It is
///   zeroized on drop (close / dispose / GC), never exposed to JS.
/// * `bound_path` is set for file-backed handles (`new Database(path, …)`,
///   `openFile`/`openFileSync`) and updated by a successful
///   `saveAs`/`saveAsSync`. Byte-only and freshly created handles have none.
pub struct HandleEntry {
    vault: Option<Vault>,
    pending: Option<PendingSource>,
    pending_limits: Option<Limits>,
    credentials: Option<CredentialInput>,
    bound_path: Option<String>,
    /// Single-open guard: `true` while an async `open()` worker for this
    /// handle is in flight. Shared with the RAII [`OpenInProgressGuard`]
    /// the host holds until the completion runs on the JS thread, so a
    /// concurrent `open()`/`openSync()` fails fast instead of running a
    /// duplicate KDF worker.
    opening: Arc<AtomicBool>,
}

/// RAII hold on a handle's opening flag.
///
/// Created by [`HandleEntry::try_begin_open`]; dropping it (on the JS
/// thread at completion, or on any thread when an unstarted job is
/// cancelled) clears the flag so a later `open()` may retry.
pub struct OpenInProgressGuard {
    flag: Arc<AtomicBool>,
}

impl OpenInProgressGuard {
    /// The shared opening flag this guard holds.
    #[must_use]
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }
}

impl Drop for OpenInProgressGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

impl fmt::Debug for HandleEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HandleEntry")
            .field("opened", &self.vault.is_some())
            .field("pending", &self.pending.is_some())
            .field("credentials", &self.credentials)
            .field(
                "bound_path",
                &self
                    .bound_path
                    .as_ref()
                    .map(|path| format!("<path:{} bytes>", path.len())),
            )
            .finish()
    }
}

impl HandleEntry {
    /// Creates an immediately-open entry (created vault, or opened bytes/file).
    #[must_use]
    pub fn opened(
        vault: Vault,
        credentials: Option<CredentialInput>,
        bound_path: Option<String>,
    ) -> Self {
        Self {
            vault: Some(vault),
            pending: None,
            pending_limits: None,
            credentials,
            bound_path,
            opening: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Creates a pending (unopened) entry from a validated file path or bytes.
    #[must_use]
    pub fn pending(
        source: PendingSource,
        limits: Limits,
        credentials: CredentialInput,
        bound_path: Option<String>,
    ) -> Self {
        Self {
            vault: None,
            pending: Some(source),
            pending_limits: Some(limits),
            credentials: Some(credentials),
            bound_path,
            opening: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Begins the single permitted in-flight open for this handle.
    ///
    /// The returned [`OpenInProgressGuard`] must be held until the open
    /// completes (or fails) on the JS thread; dropping it re-enables a
    /// retry. Hosts call this before cloning the pending inputs so a
    /// concurrent `open()` fails fast without running a duplicate KDF.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` ("already open") when a vault is
    /// installed, `VAEL_KEEPASS_INVALID` ("open already in progress")
    /// when another open holds the guard, and `VAEL_KEEPASS_CLOSED`
    /// when no pending source exists.
    pub fn try_begin_open(&mut self) -> Result<OpenInProgressGuard, KeePassError> {
        if self.vault.is_some() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "KDBX database is already open",
            ));
        }
        if self.pending.is_none() {
            return Err(KeePassError::closed());
        }
        self.opening
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                KeePassError::new(
                    KeePassErrorCode::Invalid,
                    "KDBX database open already in progress",
                )
            })?;
        Ok(OpenInProgressGuard {
            flag: Arc::clone(&self.opening),
        })
    }

    /// The shared opening flag for this handle.
    #[must_use]
    pub fn opening_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.opening)
    }

    /// Returns whether an async open currently holds this handle.
    #[must_use]
    pub fn is_opening(&self) -> bool {
        self.opening.load(Ordering::Acquire)
    }

    /// Bytes charged against the aggregate pending-source cap: the length
    /// of a pending in-memory KDBX source, or zero for file-backed and
    /// opened handles. Hosts subtract this amount when the handle opens
    /// or closes.
    #[must_use]
    pub fn pending_source_bytes(&self) -> usize {
        match &self.pending {
            Some(PendingSource::Bytes(bytes)) => bytes.len(),
            _ => 0,
        }
    }

    /// Returns whether the vault has been opened.
    #[must_use]
    pub fn is_opened(&self) -> bool {
        self.vault.is_some()
    }

    /// Returns whether this handle is pending (constructed but not yet opened).
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Returns whether the pending source is a file path (for `virtual-fs`
    /// refusal in the Lite host before any file access).
    #[must_use]
    pub fn pending_is_file(&self) -> bool {
        matches!(self.pending, Some(PendingSource::File(_)))
    }

    /// The bound file path, when this handle is file-backed.
    #[must_use]
    pub fn bound_path(&self) -> Option<&str> {
        self.bound_path.as_deref()
    }

    /// Rebinds the bound file path (after a successful `saveAs`).
    pub fn set_bound_path(&mut self, path: String) {
        self.bound_path = Some(path);
    }

    /// Replaces the retained credentials. The previous value zeroizes on drop.
    pub fn set_credentials(&mut self, credentials: CredentialInput) {
        self.credentials = Some(credentials);
    }

    /// The opened vault, or the pending/closed error distinguishing the state.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` (`not_open`) while pending and
    /// `VAEL_KEEPASS_CLOSED` when neither a vault nor a pending source exists.
    pub fn vault(&self) -> Result<&Vault, KeePassError> {
        self.vault.as_ref().ok_or_else(|| {
            if self.pending.is_some() {
                KeePassError::not_open()
            } else {
                KeePassError::closed()
            }
        })
    }

    /// Mutable form of [`HandleEntry::vault`].
    ///
    /// # Errors
    ///
    /// Same errors as [`HandleEntry::vault`].
    pub fn vault_mut(&mut self) -> Result<&mut Vault, KeePassError> {
        self.vault.as_mut().ok_or_else(|| {
            if self.pending.is_some() {
                KeePassError::not_open()
            } else {
                KeePassError::closed()
            }
        })
    }

    /// Resolves the credentials to use for a save: the explicit input when
    /// given, otherwise a clone of the retained Rust credentials.
    ///
    /// Explicit credentials do **not** replace the retained value here; the
    /// hosts install them via [`HandleEntry::set_credentials`] only after the
    /// operation succeeds, so a failed `try*` call cannot clobber good
    /// retained credentials with bad ones.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` when neither explicit nor retained
    /// credentials exist.
    pub fn effective_credentials(
        &self,
        explicit: Option<&CredentialInput>,
    ) -> Result<CredentialInput, KeePassError> {
        if let Some(input) = explicit {
            return Ok(input.clone());
        }
        self.credentials.clone().ok_or_else(|| {
            KeePassError::new(
                KeePassErrorCode::Invalid,
                "a password or keyFile is required",
            )
        })
    }

    /// Clones everything an open needs: the pending source, the limits
    /// selected at construction, and the retained credentials.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_KEEPASS_INVALID` ("already open") when opened, closed
    /// when no pending source exists, and invalid when no credentials were
    /// retained (defensive; construction always retains some).
    pub fn pending_open_inputs(
        &self,
    ) -> Result<(PendingSource, Limits, CredentialInput), KeePassError> {
        if self.vault.is_some() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "KDBX database is already open",
            ));
        }
        let source = self.pending.clone().ok_or_else(KeePassError::closed)?;
        let credentials = self.credentials.clone().ok_or_else(|| {
            KeePassError::new(
                KeePassErrorCode::Invalid,
                "a password or keyFile is required",
            )
        });
        Ok((
            source,
            self.pending_limits.unwrap_or_else(Limits::standard),
            credentials?,
        ))
    }

    /// Bytes charged against the async pending-job budget for this entry's
    /// pending source plus retained credentials.
    #[must_use]
    pub fn pending_reserved_bytes(&self) -> usize {
        let source = self
            .pending
            .as_ref()
            .map_or(0, PendingSource::reserved_bytes);
        let creds = self.credentials.as_ref().map_or(0, |input| {
            input
                .password
                .as_ref()
                .map_or(0, String::len)
                .saturating_add(input.key_file.as_ref().map_or(0, |bytes| bytes.len()))
                .saturating_add(input.key_file_path.as_ref().map_or(0, String::len))
        });
        source.saturating_add(creds)
    }

    /// Installs a freshly opened vault, clearing (and zeroizing) the pending
    /// byte source. The bound path and retained credentials are kept, so a
    /// subsequent zero-arg `save()` writes back to the bound file.
    ///
    /// # Errors
    ///
    /// Returns invalid ("already open") when a vault is already installed, and
    /// closed when no pending source exists (the handle was closed while an
    /// async open was in flight; the caller must discard the vault).
    pub fn install_opened(&mut self, vault: Vault) -> Result<(), KeePassError> {
        if self.vault.is_some() {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "KDBX database is already open",
            ));
        }
        if self.pending.is_none() {
            return Err(KeePassError::closed());
        }
        self.vault = Some(vault);
        self.pending = None;
        self.pending_limits = None;
        Ok(())
    }
}

impl Drop for HandleEntry {
    fn drop(&mut self) {
        // Field drops already zeroize: CredentialInput's Drop wipes its
        // password/key bytes/path, Zeroizing<Vec<u8>> wipes pending bytes,
        // and Vault's Drop zeroizes the document. Clearing explicitly keeps
        // the wipe ahead of any future field reordering.
        if let Some(credentials) = &mut self.credentials {
            credentials.zeroize();
        }
        if let Some(PendingSource::Bytes(bytes)) = &mut self.pending {
            bytes.zeroize();
        }
        if let Some(vault) = &mut self.vault {
            vault.zeroize();
        }
    }
}
