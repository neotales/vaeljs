//! Native `vael:keepass` bindings for QuickJS.
//!
//! The document model, credential assembly, limits, redaction, and byte
//! `open`/`save` live in [`vaeljs_std::keepass`]. This module reuses the shared
//! JavaScript facade ([`vaeljs_std::keepass::JS_FACADE`]), validates every
//! argument again with QuickJS property descriptors, and offloads `open` and
//! `save` to the `HostReactor` worker pool. File helpers throw
//! `VAEL_KEEPASS_UNSUPPORTED` in `virtual-fs` mode.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, TypedArray, Value,
    function::Rest, module::ModuleDef,
};
use vaeljs_std::keepass::json;
use vaeljs_std::keepass::{
    self, CredentialInput, DeleteMode, DeleteOptions, EntryInput, EntryPatch, FieldInput,
    GroupInput, HandleEntry, KeePassError, KeePassLimits, KeePassLimitsProfile, Limits,
    ListOptions, MAX_PATH_BYTES, MergeStrategyOption, OtpAlgorithmOption, OtpDigitsOption,
    OtpEncoderOption, PathComparison, PendingSource, SaveOptions, SavePreset, SecretInput,
    TotpParams, Vault,
};

use crate::native::{
    CheckedBytesError, define_own_method, define_own_prop, freeze_native, new_null_proto_object,
    parse_options, with_uint8_array_bytes_checked,
};

/// Canonical module specifier.
pub(super) const SPECIFIER: &str = keepass::SPECIFIER;

/// Exact named exports of `vael:keepass`, in spec §2.1 order.
pub(super) const EXPORTS: &[&str] = &[
    "KeePassError",
    "create",
    "open",
    "openSync",
    "openFile",
    "openFileSync",
    "parseOtpUri",
    "totp",
    "hotp",
    "verifyTotp",
    "verifyHotp",
    "Database",
];

/// Host-file vault backends are not permission-mediated: in checked
/// mode (including missing permission state) they fail closed with
/// `VAEL_PERMISSION_DENIED`. In-memory byte operations remain allowed.
fn host_file_denied(ctx: &Ctx<'_>) -> bool {
    !crate::perm_state::snapshot(ctx).fast_path
}

fn permission_denied() -> Boundary {
    Boundary::Keepass(KeePassError::permission_denied())
}

fn factory_source() -> String {
    // `concat!` only accepts literals. The shared facade is a `&str`, so the
    // expression parentheses are added here. The bytes match the previous
    // `concat!("(\n", include_str!(...), "\n)")` wrapping.
    format!("(\n{}\n)", vaeljs_std::keepass::JS_FACADE)
}

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Maximum live decrypted vault handles retained per context.
const MAX_OPEN_DATABASES: usize = 256;
/// Maximum saves in flight for one database handle. Serialized: a second
/// save (async or sync) on the same handle is rejected with
/// `VAEL_KEEPASS_INVALID` until the first completes.
const MAX_INFLIGHT_SAVES: usize = 1;
/// Aggregate in-memory pending-source bytes retained across all pending
/// handles, so 256 pending handles cannot pin gigabytes before any KDF.
const MAX_PENDING_SOURCE_BYTES: usize = 64 * 1024 * 1024;
/// Async admission caps, mirroring the V8 host.
const MAX_PENDING_KEEPASS_JOBS: usize = 64;
const MAX_PENDING_KEEPASS_BYTES: usize = 80 * 1024 * 1024;
/// Pre-copy bound for general string arguments, mirroring the V8 host.
const MAX_GENERAL_STRING_BYTES: usize = 1024 * 1024;

enum Boundary {
    Js(rquickjs::Error),
    Keepass(KeePassError),
    Internal,
}

impl From<rquickjs::Error> for Boundary {
    fn from(error: rquickjs::Error) -> Self {
        Self::Js(error)
    }
}

impl From<KeePassError> for Boundary {
    fn from(error: KeePassError) -> Self {
        Self::Keepass(error)
    }
}

type KResult<T> = std::result::Result<T, Boundary>;

/// Thread-safe admission counters shared outside the JS-thread-only
/// handle table, so RAII guards dropped on worker threads can release
/// their reservations without borrowing the `RefCell` table.
#[derive(Default)]
struct LiteJobState {
    jobs: usize,
    bytes: usize,
    reserved_opens: usize,
}

/// Per-context handle table.
pub(super) struct KeepassTable {
    next: u64,
    handles: BTreeMap<u64, HandleEntry>,
    inflight_saves: BTreeMap<u64, Arc<AtomicUsize>>,
    closed_flags: BTreeMap<u64, Arc<AtomicBool>>,
    write_gates: BTreeMap<u64, Arc<Mutex<()>>>,
    pending_source_bytes: usize,
    job_state: Arc<Mutex<LiteJobState>>,
}

impl KeepassTable {
    pub(super) fn new() -> Self {
        Self {
            next: 0,
            handles: BTreeMap::new(),
            inflight_saves: BTreeMap::new(),
            closed_flags: BTreeMap::new(),
            write_gates: BTreeMap::new(),
            pending_source_bytes: 0,
            job_state: Arc::new(Mutex::new(LiteJobState::default())),
        }
    }

    fn insert(&mut self, entry: HandleEntry) -> KResult<u64> {
        let reserved_opens = self
            .job_state
            .lock()
            .map(|state| state.reserved_opens)
            .unwrap_or(0);
        if self.handles.len() + reserved_opens >= MAX_OPEN_DATABASES {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        self.insert_reserved(entry)
    }

    /// Insert an entry whose open slot was already counted by an
    /// [`OpenSlotReservation`].
    fn insert_reserved(&mut self, entry: HandleEntry) -> KResult<u64> {
        if self.handles.len() >= MAX_OPEN_DATABASES {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        let pending_bytes = entry.pending_source_bytes();
        if self.pending_source_bytes.saturating_add(pending_bytes) > MAX_PENDING_SOURCE_BYTES {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Limit,
                "too many pending KDBX source bytes",
            )));
        }
        self.next = self.next.checked_add(1).ok_or(Boundary::Internal)?;
        let id = self.next;
        self.handles.insert(id, entry);
        self.inflight_saves
            .insert(id, Arc::new(AtomicUsize::new(0)));
        self.closed_flags
            .insert(id, Arc::new(AtomicBool::new(false)));
        self.write_gates.insert(id, Arc::new(Mutex::new(())));
        self.pending_source_bytes = self.pending_source_bytes.saturating_add(pending_bytes);
        Ok(id)
    }

    fn inflight_saves(&self, id: u64) -> Option<Arc<AtomicUsize>> {
        self.inflight_saves.get(&id).cloned()
    }

    fn closed_flag(&self, id: u64) -> Option<Arc<AtomicBool>> {
        self.closed_flags.get(&id).cloned()
    }

    fn write_gate(&self, id: u64) -> Option<Arc<Mutex<()>>> {
        self.write_gates.get(&id).cloned()
    }

    fn subtract_pending_source(&mut self, bytes: usize) {
        self.pending_source_bytes = self.pending_source_bytes.saturating_sub(bytes);
    }

    fn job_state_arc(&self) -> Arc<Mutex<LiteJobState>> {
        Arc::clone(&self.job_state)
    }
}

fn credential_reserved_bytes(input: &CredentialInput) -> usize {
    input
        .password
        .as_ref()
        .map(String::len)
        .unwrap_or(0)
        .saturating_add(input.key_file.as_ref().map_or(0, |bytes| bytes.len()))
}

/// RAII hold on one async KeePass job admission slot. Reserved before a
/// vault snapshot or pending source is cloned for a worker; dropped on
/// the worker thread when the job finishes (or on the JS thread when
/// setup fails), always releasing the counters.
struct PendingJobGuard {
    state: Arc<Mutex<LiteJobState>>,
    bytes: usize,
}

impl PendingJobGuard {
    fn try_reserve(ctx: &Ctx<'_>, bytes: usize) -> KResult<Self> {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(Boundary::Internal)?
            .keepass_state
            .borrow()
            .job_state_arc();
        {
            let mut counters = state.lock().map_err(|_| Boundary::Internal)?;
            if counters.jobs >= MAX_PENDING_KEEPASS_JOBS
                || counters.bytes.saturating_add(bytes) > MAX_PENDING_KEEPASS_BYTES
            {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Limit,
                    "too many pending KDBX jobs",
                )));
            }
            counters.jobs += 1;
            counters.bytes = counters.bytes.saturating_add(bytes);
        }
        Ok(Self { state, bytes })
    }
}

impl Drop for PendingJobGuard {
    fn drop(&mut self) {
        if let Ok(mut counters) = self.state.lock() {
            counters.jobs = counters.jobs.saturating_sub(1);
            counters.bytes = counters.bytes.saturating_sub(self.bytes);
        }
    }
}

/// RAII hold on one reserved open-handle slot. [`Self::commit`] inserts
/// the vault and releases the reservation together; dropping without
/// committing releases it on its own. Preserves `VAEL_KEEPASS_LIMIT`
/// instead of masking admission failures as internal errors.
struct OpenSlotReservation {
    state: Arc<Mutex<LiteJobState>>,
    committed: bool,
}

impl OpenSlotReservation {
    fn try_reserve(ctx: &Ctx<'_>) -> KResult<Self> {
        let vael_state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(Boundary::Internal)?;
        let (state, handles_len) = {
            let table = vael_state.keepass_state.borrow();
            (table.job_state_arc(), table.handles.len())
        };
        {
            let mut counters = state.lock().map_err(|_| Boundary::Internal)?;
            if handles_len + counters.reserved_opens >= MAX_OPEN_DATABASES {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Limit,
                    "too many open KDBX databases",
                )));
            }
            counters.reserved_opens += 1;
        }
        Ok(Self {
            state,
            committed: false,
        })
    }

    fn commit(&mut self, ctx: &Ctx<'_>, entry: HandleEntry) -> KResult<u64> {
        let vael_state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(Boundary::Internal)?;
        let id = vael_state
            .keepass_state
            .borrow_mut()
            .insert_reserved(entry)?;
        if let Ok(mut counters) = self.state.lock() {
            counters.reserved_opens = counters.reserved_opens.saturating_sub(1);
        }
        self.committed = true;
        Ok(id)
    }
}

impl Drop for OpenSlotReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Ok(mut counters) = self.state.lock() {
            counters.reserved_opens = counters.reserved_opens.saturating_sub(1);
        }
    }
}

struct SaveInflightGuard {
    counter: Arc<AtomicUsize>,
}

impl SaveInflightGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> KResult<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_INFLIGHT_SAVES).then_some(current + 1)
            })
            .map_err(|_| {
                Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Invalid,
                    "KDBX database save already in progress",
                ))
            })?;
        Ok(Self {
            counter: Arc::clone(counter),
        })
    }
}

impl Drop for SaveInflightGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn type_error<'js>(ctx: &Ctx<'js>, message: &str) -> Boundary {
    Boundary::Js(Exception::throw_type(ctx, message))
}

fn read_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<String> {
    let mut text = read_secret_string(ctx, value, message)?;
    Ok(std::mem::take(&mut *text))
}

/// Bounded form of [`read_string`]: rejects over-limit strings with
/// `VAEL_KEEPASS_LIMIT` before copying whenever the length alone proves
/// the excess (UTF-16 length is a lower bound for UTF-8 byte length).
fn read_string_limited<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
    limit: usize,
    limit_message: &str,
) -> KResult<String> {
    let mut text = read_secret_string_limited(ctx, value, message, limit, limit_message)?;
    Ok(std::mem::take(&mut *text))
}

/// Copies a JS string into a zeroizing buffer before NUL or syntax checks.
fn read_secret_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
) -> KResult<zeroize::Zeroizing<String>> {
    read_secret_string_limited(
        ctx,
        value,
        message,
        MAX_GENERAL_STRING_BYTES,
        "string exceeds the configured limit",
    )
}

/// Bounded form of [`read_secret_string`] with a pre-copy length check.
fn read_secret_string_limited<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
    limit: usize,
    limit_message: &str,
) -> KResult<zeroize::Zeroizing<String>> {
    match crate::native::js_string_utf16_len(ctx, value) {
        Some(len) if len > limit => {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Limit,
                limit_message,
            )));
        }
        Some(_) => {}
        None => return Err(type_error(ctx, message)),
    }
    let text = JsString::from_value(value.clone())
        .map_err(|_| type_error(ctx, message))?
        .to_string()
        .map_err(|_| type_error(ctx, message))?;
    let text = zeroize::Zeroizing::new(text);
    if text.len() > limit {
        return Err(Boundary::Keepass(KeePassError::new(
            keepass::KeePassErrorCode::Limit,
            limit_message,
        )));
    }
    if text.contains('\0') {
        return Err(type_error(ctx, message));
    }
    Ok(text)
}

fn opt_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<String>> {
    if value.is_undefined() {
        return Ok(None);
    }
    read_string(ctx, value, message).map(Some)
}

fn read_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<u64> {
    let number = value.as_number().ok_or_else(|| type_error(ctx, message))?;
    if !number.is_finite()
        || number.trunc() != number
        || number < 0.0
        || number > MAX_SAFE_INTEGER_F64
    {
        return Err(type_error(ctx, message));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(number as u64)
}

fn opt_u64<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<u64>> {
    if value.is_undefined() {
        return Ok(None);
    }
    read_u64(ctx, value, message).map(Some)
}

fn read_bool<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<bool> {
    value.as_bool().ok_or_else(|| type_error(ctx, message))
}

fn read_bytes<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Vec<u8>> {
    read_bytes_limited(ctx, value, message, MAX_PENDING_KEEPASS_BYTES)
}

/// Copies a `Uint8Array` with a pre-copy byte bound. The backing store
/// is resolved through the bootstrap-captured pristine getters in
/// `native` (never ordinary `.buffer`/`.resizable`/`.byteLength`
/// property lookups, so shadowed properties and throwing getters on
/// the view cannot run or spoof the resizable check), resizable and
/// shared buffers are rejected, and over-limit views fail with
/// `VAEL_KEEPASS_LIMIT` before any byte is copied.
fn read_bytes_limited<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
    limit: usize,
) -> KResult<Vec<u8>> {
    with_uint8_array_bytes_checked(ctx, value, message, limit, |slice| {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(slice.len())
            .map_err(|_| Exception::throw_range(ctx, "byte buffer exceeds allocation limit"))?;
        bytes.extend_from_slice(slice);
        Ok(bytes)
    })
    .map_err(|error| match error {
        CheckedBytesError::Js(error) => Boundary::Js(error),
        CheckedBytesError::TooLarge => Boundary::Keepass(KeePassError::new(
            keepass::KeePassErrorCode::Limit,
            "KDBX input exceeds the configured limit",
        )),
    })
}

fn visit_object<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
    mut on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> KResult<()>,
) -> KResult<()> {
    let mut deferred: Option<Boundary> = None;
    parse_options(
        ctx,
        Some(value),
        message,
        |ctx, key, field| match on_field(ctx, key, field) {
            Ok(()) => Ok(()),
            Err(Boundary::Js(error)) => Err(error),
            Err(other) => {
                deferred = Some(other);
                Ok(())
            }
        },
    )?;
    match deferred {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn parse_limits_object<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<KeePassLimits> {
    let mut limits = KeePassLimits::default();
    visit_object(
        ctx,
        value,
        "options.limits must be a plain object",
        |ctx, key, field| {
            let message = "limits values must be non-negative safe integers";
            match key {
                "maxInputBytes" => limits.max_input_bytes = opt_u64(ctx, field, message)?,
                "maxHeaderBytes" => limits.max_header_bytes = opt_u64(ctx, field, message)?,
                "maxAesKdfRounds" => limits.max_aes_kdf_rounds = opt_u64(ctx, field, message)?,
                "maxArgon2MemoryKib" => {
                    limits.max_argon2_memory_kib = opt_u64(ctx, field, message)?
                }
                "maxArgon2Time" => limits.max_argon2_time = opt_u64(ctx, field, message)?,
                "maxArgon2Lanes" => limits.max_argon2_lanes = opt_u64(ctx, field, message)?,
                "maxArgon2WorkKibPasses" => {
                    limits.max_argon2_work_kib_passes = opt_u64(ctx, field, message)?;
                }
                "maxDecompressedBytes" => {
                    limits.max_decompressed_bytes = opt_u64(ctx, field, message)?;
                }
                "maxBlocks" => limits.max_blocks = opt_u64(ctx, field, message)?,
                "maxBlockBytes" => limits.max_block_bytes = opt_u64(ctx, field, message)?,
                "maxXmlChars" => limits.max_xml_chars = opt_u64(ctx, field, message)?,
                "maxXmlDepth" => limits.max_xml_depth = opt_u64(ctx, field, message)?,
                "maxBinaryBytes" => limits.max_binary_bytes = opt_u64(ctx, field, message)?,
                "maxBinaryRecords" => limits.max_binary_records = opt_u64(ctx, field, message)?,
                "maxEntries" => limits.max_entries = opt_u64(ctx, field, message)?,
                _ => return Err(type_error(ctx, "unknown options.limits key")),
            }
            Ok(())
        },
    )?;
    Ok(limits)
}

fn parse_limits<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<Limits> {
    if value.is_undefined() {
        return Ok(Limits::standard());
    }
    let mut profile = KeePassLimitsProfile::Standard;
    let mut overrides = KeePassLimits::default();
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "profile" => {
                    let text = read_string(ctx, field, "options.profile must be a string")?;
                    profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                        type_error(ctx, "options.profile must be \"standard\" or \"trusted\"")
                    })?;
                }
                "limits" => overrides = parse_limits_object(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(profile.limits().apply(&overrides)?)
}

fn parse_credentials<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    allow_key_path: bool,
    host_denied: bool,
) -> KResult<CredentialInput> {
    let mut input = CredentialInput::default();
    let mut key_path: Option<String> = None;
    visit_object(
        ctx,
        value,
        "credentials must be a plain object",
        |ctx, key, field| {
            match key {
                "password" => {
                    input.password = Some(read_string_limited(
                        ctx,
                        field,
                        "credentials.password must be a string",
                        keepass::MAX_SECRET_BYTES,
                        "master password exceeds the configured limit",
                    )?);
                }
                "keyFile" => {
                    input.key_file = Some(zeroize::Zeroizing::new(read_bytes_limited(
                        ctx,
                        field,
                        "credentials.keyFile must be a Uint8Array",
                        keepass::MAX_KEY_FILE_BYTES,
                    )?));
                }
                "keyFilePath" if host_denied => {
                    return Err(Boundary::Keepass(KeePassError::permission_denied()));
                }
                "keyFilePath" if allow_key_path => {
                    key_path = Some(read_string(
                        ctx,
                        field,
                        "credentials.keyFilePath must be a string",
                    )?);
                }
                "keyFilePath" => {
                    return Err(type_error(
                        ctx,
                        "credentials.keyFilePath is accepted only by the file helpers",
                    ));
                }
                _ => return Err(type_error(ctx, "unknown credentials key")),
            }
            Ok(())
        },
    )?;
    if key_path.is_some() && input.key_file.is_some() {
        return Err(type_error(
            ctx,
            "credentials.keyFile and credentials.keyFilePath are mutually exclusive",
        ));
    }
    if let Some(path) = key_path {
        input.key_file_path = Some(path);
    }
    // In virtual-fs mode a key-file path must never reach the host
    // filesystem: refuse before resolving it into bytes.
    if input.key_file_path.is_some() && virtual_fs_refusal(ctx).is_some() {
        return Err(Boundary::Keepass(KeePassError::new(
            keepass::KeePassErrorCode::Unsupported,
            "KDBX file helpers are unavailable in virtual-fs mode",
        )));
    }
    // Resolve a key-file path into owned bytes exactly once, before the
    // input can be retained by a handle: later file changes cannot
    // substitute the key between open() and save().
    keepass::resolve_key_file_once(&mut input)?;
    Ok(input)
}

/// Parses optional save credentials: `undefined` means "use the retained
/// Rust credentials"; anything else must be a valid credentials object.
fn parse_optional_credentials<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    allow_key_path: bool,
) -> KResult<Option<CredentialInput>> {
    if value.is_undefined() {
        Ok(None)
    } else {
        Ok(Some(parse_credentials(
            ctx,
            value,
            allow_key_path,
            host_file_denied(ctx),
        )?))
    }
}

fn parse_comparison<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<PathComparison> {
    if value.is_undefined() {
        return Ok(PathComparison::AsciiCaseInsensitive);
    }
    let mut comparison = PathComparison::AsciiCaseInsensitive;
    visit_object(
        ctx,
        value,
        "query must be a plain object",
        |ctx, key, field| {
            match key {
                "comparison" => {
                    let text = read_string(ctx, field, "query.comparison must be a string")?;
                    comparison = match text.as_str() {
                        "ascii-case-insensitive" => PathComparison::AsciiCaseInsensitive,
                        "ordinal" => PathComparison::Ordinal,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "query.comparison must be \"ascii-case-insensitive\" or \"ordinal\"",
                            ));
                        }
                    };
                }
                _ => return Err(type_error(ctx, "unknown query key")),
            }
            Ok(())
        },
    )?;
    Ok(comparison)
}

fn parse_list<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ListOptions> {
    let mut options = ListOptions {
        group: None,
        recursive: true,
    };
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "group" => {
                    let text = read_string(ctx, field, "options.group must be a string")?;
                    options.group = Some(keepass::parse_uuid(&text)?);
                }
                "recursive" => {
                    options.recursive =
                        read_bool(ctx, field, "options.recursive must be a boolean")?;
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_delete<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<DeleteOptions> {
    let mut options = DeleteOptions::default();
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "mode" => {
                    let text = read_string(ctx, field, "options.mode must be a string")?;
                    options.mode = Some(match text.as_str() {
                        "recycle" => DeleteMode::Recycle,
                        "purge" => DeleteMode::Purge,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.mode must be \"recycle\" or \"purge\"",
                            ));
                        }
                    });
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_string_array<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    message: &str,
) -> KResult<Vec<String>> {
    let array = Array::from_value(value.clone()).map_err(|_| type_error(ctx, message))?;
    let mut out = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let item: Value = array.get(index)?;
        out.push(read_string(ctx, &item, message)?);
    }
    Ok(out)
}

fn parse_group_input<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<GroupInput> {
    let mut input = GroupInput::default();
    visit_object(
        ctx,
        value,
        "input must be a plain object",
        |ctx, key, field| {
            match key {
                "name" => input.name = read_string(ctx, field, "input.name must be a string")?,
                "notes" => input.notes = opt_string(ctx, field, "input.notes must be a string")?,
                "tags" => input.tags = Some(parse_string_array(ctx, field, "input.tags")?),
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "input.iconId must be a u32"))?,
                    );
                }
                _ => return Err(type_error(ctx, "unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_expires<'js>(ctx: &Ctx<'js>, value: &Value<'js>, message: &str) -> KResult<Option<f64>> {
    if value.is_null() {
        return Ok(None);
    }
    let number = value.as_number().ok_or_else(|| type_error(ctx, message))?;
    if !number.is_finite() {
        return Err(type_error(ctx, message));
    }
    Ok(Some(number))
}

fn parse_field_inputs<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<Vec<FieldInput>> {
    let array = Array::from_value(value.clone())
        .map_err(|_| type_error(ctx, "input.fields must be an array"))?;
    let mut fields = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let item: Value = array.get(index)?;
        let mut field = FieldInput {
            key: String::new(),
            value: String::new(),
            protected: false,
        };
        visit_object(
            ctx,
            &item,
            "input.fields entries must be plain objects",
            |ctx, key, value| {
                match key {
                    "key" => field.key = read_string(ctx, value, "field.key must be a string")?,
                    "value" => {
                        field.value = read_string(ctx, value, "field.value must be a string")?;
                    }
                    "protected" => {
                        field.protected =
                            read_bool(ctx, value, "field.protected must be a boolean")?;
                    }
                    _ => return Err(type_error(ctx, "unknown field key")),
                }
                Ok(())
            },
        )?;
        fields.push(field);
    }
    Ok(fields)
}

fn parse_entry_input<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<EntryInput> {
    let mut input = EntryInput::default();
    visit_object(
        ctx,
        value,
        "input must be a plain object",
        |ctx, key, field| {
            match key {
                "title" => input.title = read_string(ctx, field, "input.title must be a string")?,
                "username" => {
                    input.username = opt_string(ctx, field, "input.username must be a string")?
                }
                "password" => {
                    input.password = opt_string(ctx, field, "input.password must be a string")?
                }
                "url" => input.url = opt_string(ctx, field, "input.url must be a string")?,
                "notes" => input.notes = opt_string(ctx, field, "input.notes must be a string")?,
                "tags" => input.tags = Some(parse_string_array(ctx, field, "input.tags")?),
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "input.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    input.expires = Some(parse_expires(
                        ctx,
                        field,
                        "input.expires must be a number or null",
                    )?);
                }
                "fields" => input.fields = parse_field_inputs(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_entry_patch<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<EntryPatch> {
    let mut patch = EntryPatch::default();
    visit_object(
        ctx,
        value,
        "patch must be a plain object",
        |ctx, key, field| {
            match key {
                "title" => patch.title = opt_string(ctx, field, "patch.title must be a string")?,
                "username" => {
                    patch.username = opt_string(ctx, field, "patch.username must be a string")?
                }
                "password" => {
                    patch.password = opt_string(ctx, field, "patch.password must be a string")?
                }
                "url" => patch.url = opt_string(ctx, field, "patch.url must be a string")?,
                "notes" => patch.notes = opt_string(ctx, field, "patch.notes must be a string")?,
                "tags" => patch.tags = Some(parse_string_array(ctx, field, "patch.tags")?),
                "iconId" => {
                    patch.icon_id = Some(
                        u32::try_from(read_u64(ctx, field, "patch.iconId must be a u32")?)
                            .map_err(|_| type_error(ctx, "patch.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    patch.expires = Some(parse_expires(
                        ctx,
                        field,
                        "patch.expires must be a number or null",
                    )?);
                }
                _ => return Err(type_error(ctx, "unknown patch key")),
            }
            Ok(())
        },
    )?;
    Ok(patch)
}

fn parse_save_options<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<SaveOptions> {
    let mut options = SaveOptions::default();
    if value.is_undefined() {
        return Ok(options);
    }
    visit_object(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, field| {
            match key {
                "preset" => {
                    let text = read_string(ctx, field, "options.preset must be a string")?;
                    options.preset = match text.as_str() {
                        "preserve" => SavePreset::Preserve,
                        "recommended" => SavePreset::Recommended,
                        "compatible" => SavePreset::Compatible,
                        "kdbx3" => SavePreset::Kdbx3,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.preset must be preserve, recommended, compatible, or kdbx3",
                            ));
                        }
                    };
                }
                "cipher" => {
                    let text = read_string(ctx, field, "options.cipher must be a string")?;
                    options.overrides.cipher = Some(match text.as_str() {
                        "aes" => keepass::CrateOuterCipher::Aes,
                        "chacha20" => keepass::CrateOuterCipher::ChaCha20,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.cipher must be \"aes\" or \"chacha20\"",
                            ));
                        }
                    });
                }
                "kdf" => {
                    let text = read_string(ctx, field, "options.kdf must be a string")?;
                    options.overrides.kdf = Some(match text.as_str() {
                        "argon2id" => keepass::CrateKdf::Argon2id,
                        "argon2d" => keepass::CrateKdf::Argon2d,
                        "aes" => keepass::CrateKdf::Aes,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.kdf must be argon2id, argon2d, or aes",
                            ));
                        }
                    });
                }
                "compression" => {
                    let text = read_string(ctx, field, "options.compression must be a string")?;
                    options.overrides.compression = Some(match text.as_str() {
                        "gzip" => keepass::CrateCompression::GZip,
                        "none" => keepass::CrateCompression::None,
                        _ => {
                            return Err(type_error(
                                ctx,
                                "options.compression must be \"gzip\" or \"none\"",
                            ));
                        }
                    });
                }
                "argon2MemoryKib" => {
                    options.overrides.argon2_memory_kib = Some(
                        u32::try_from(read_u64(
                            ctx,
                            field,
                            "options.argon2MemoryKib must be a u32",
                        )?)
                        .map_err(|_| type_error(ctx, "options.argon2MemoryKib must be a u32"))?,
                    );
                }
                "argon2Time" => {
                    options.overrides.argon2_time = Some(
                        u32::try_from(read_u64(ctx, field, "options.argon2Time must be a u32")?)
                            .map_err(|_| type_error(ctx, "options.argon2Time must be a u32"))?,
                    );
                }
                "argon2Lanes" => {
                    options.overrides.argon2_lanes = Some(
                        u32::try_from(read_u64(ctx, field, "options.argon2Lanes must be a u32")?)
                            .map_err(|_| type_error(ctx, "options.argon2Lanes must be a u32"))?,
                    );
                }
                "aesKdfRounds" => {
                    options.overrides.aes_kdf_rounds =
                        opt_u64(ctx, field, "options.aesKdfRounds must be a safe integer")?;
                }
                _ => return Err(type_error(ctx, "unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_otp_algorithm<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpAlgorithmOption> {
    if value.is_undefined() {
        return Ok(OtpAlgorithmOption::Sha1);
    }
    let text = read_string(ctx, value, "algorithm must be a string")?;
    match text.as_str() {
        "SHA1" => Ok(OtpAlgorithmOption::Sha1),
        "SHA256" => Ok(OtpAlgorithmOption::Sha256),
        "SHA512" => Ok(OtpAlgorithmOption::Sha512),
        _ => Err(type_error(ctx, "algorithm must be SHA1, SHA256, or SHA512")),
    }
}

fn parse_otp_digits<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpDigitsOption> {
    if value.is_undefined() {
        return Ok(OtpDigitsOption::Six);
    }
    let digits = read_u64(ctx, value, "digits must be 5, 6, or 8")?;
    OtpDigitsOption::from_count(u8::try_from(digits).unwrap_or(0))
        .ok_or_else(|| type_error(ctx, "digits must be 5, 6, or 8"))
}

fn parse_otp_encoder<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<OtpEncoderOption> {
    if value.is_undefined() {
        return Ok(OtpEncoderOption::Standard);
    }
    let text = read_string(ctx, value, "encoder must be a string")?;
    match text.as_str() {
        "standard" => Ok(OtpEncoderOption::Standard),
        "steam" => Ok(OtpEncoderOption::Steam),
        _ => Err(type_error(ctx, "encoder must be \"standard\" or \"steam\"")),
    }
}

fn parse_secret<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<SecretInput> {
    if value.is_string() {
        return Ok(SecretInput::Base32(read_string(
            ctx,
            value,
            "secret must be a string or Uint8Array",
        )?));
    }
    if value.is_object() && !value.is_array() && TypedArray::<u8>::from_value(value.clone()).is_ok()
    {
        return Ok(SecretInput::Bytes(read_bytes(
            ctx,
            value,
            "secret must be a string or Uint8Array",
        )?));
    }
    Err(type_error(ctx, "secret must be a string or Uint8Array"))
}

struct ParsedTotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    period: u64,
    encoder: OtpEncoderOption,
}

fn parse_totp<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ParsedTotp> {
    let mut parsed = ParsedTotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        period: 30,
        encoder: OtpEncoderOption::Standard,
    };
    let mut seen_secret = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "period" => {
                    parsed.period = read_u64(ctx, field, "period must be a positive integer")?
                }
                "encoder" => parsed.encoder = parse_otp_encoder(ctx, field)?,
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    Ok(parsed)
}

struct ParsedHotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    counter: u64,
}

fn parse_hotp<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> KResult<ParsedHotp> {
    let mut parsed = ParsedHotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        counter: 0,
    };
    let mut seen_secret = false;
    let mut seen_counter = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "counter" => {
                    parsed.counter = read_u64(ctx, field, "counter must be a safe integer")?;
                    seen_counter = true;
                }
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    if !seen_counter {
        return Err(type_error(ctx, "params.counter is required"));
    }
    Ok(parsed)
}

fn totp_params(parsed: &ParsedTotp) -> TotpParams {
    TotpParams {
        secret: parsed.secret.clone(),
        algorithm: parsed.algorithm,
        digits: parsed.digits,
        period: parsed.period,
        encoder: parsed.encoder,
    }
}

fn hotp_params(parsed: &ParsedHotp) -> keepass::HotpParams {
    keepass::HotpParams {
        secret: parsed.secret.clone(),
        algorithm: parsed.algorithm,
        digits: parsed.digits,
        counter: parsed.counter,
    }
}

// ---------------------------------------------------------------------------
// State and dispatch
// ---------------------------------------------------------------------------

fn with_entry_mut<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&mut HandleEntry) -> KResult<R>,
) -> KResult<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let mut table = state.keepass_state.borrow_mut();
    let entry = table
        .handles
        .get_mut(&handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    operation(entry)
}

fn with_entry_ref<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&HandleEntry) -> KResult<R>,
) -> KResult<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let table = state.keepass_state.borrow();
    let entry = table
        .handles
        .get(&handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    operation(entry)
}

fn with_vault_mut<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&mut Vault) -> KResult<R>,
) -> KResult<R> {
    with_entry_mut(ctx, handle, |entry| operation(entry.vault_mut()?))
}

fn with_vault<'js, R>(
    ctx: &Ctx<'js>,
    handle: u64,
    operation: impl FnOnce(&Vault) -> KResult<R>,
) -> KResult<R> {
    with_entry_ref(ctx, handle, |entry| operation(entry.vault()?))
}

fn close_handle(ctx: &Ctx<'_>, handle: u64) -> KResult<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    // Signal cancellation first (inside the table borrow): async workers
    // check this flag before writing to disk and again at completion.
    // Then synchronize with any in-flight disk write through the
    // per-handle write gate: `close()` must not return while a write is
    // in progress, and no write may start after it returns (a worker
    // that acquires the gate later observes `closed` while holding it
    // and writes nothing).
    let (entry, write_gate) = {
        let mut table = state.keepass_state.borrow_mut();
        if let Some(flag) = table.closed_flags.remove(&handle) {
            flag.store(true, Ordering::Release);
        }
        table.inflight_saves.remove(&handle);
        let write_gate = table.write_gates.remove(&handle);
        (table.handles.remove(&handle), write_gate)
    };
    if let Some(gate) = write_gate {
        let _held = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    if let Some(entry) = entry {
        let pending_bytes = entry.pending_source_bytes();
        // Dropping the HandleEntry zeroizes the vault, the retained
        // CredentialInput, and any pending input bytes.
        drop(entry);
        if pending_bytes > 0 {
            state
                .keepass_state
                .borrow_mut()
                .subtract_pending_source(pending_bytes);
        }
    }
    Ok(())
}

fn closed_flag(ctx: &Ctx<'_>, handle: u64) -> KResult<Arc<AtomicBool>> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    state
        .keepass_state
        .borrow()
        .closed_flag(handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))
}

fn write_gate(ctx: &Ctx<'_>, handle: u64) -> KResult<Arc<Mutex<()>>> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    state
        .keepass_state
        .borrow()
        .write_gate(handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))
}

fn subtract_pending_source(ctx: &Ctx<'_>, bytes: usize) -> KResult<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    state
        .keepass_state
        .borrow_mut()
        .subtract_pending_source(bytes);
    Ok(())
}

/// Opens a pending entry in place (synchronous `openSync` on a handle).
///
/// Returns the pending-source bytes freed by installing the vault, for
/// aggregate-cap accounting by the caller.
fn open_pending_sync(ctx: &Ctx<'_>, entry: &mut HandleEntry) -> KResult<usize> {
    let _open_guard = entry.try_begin_open()?;
    if entry.pending_is_file() && host_file_denied(ctx) {
        return Err(permission_denied());
    }
    if entry.pending_is_file() && virtual_fs_refusal(ctx).is_some() {
        return Err(Boundary::Keepass(KeePassError::new(
            keepass::KeePassErrorCode::Unsupported,
            "KDBX file helpers are unavailable in virtual-fs mode",
        )));
    }
    let (source, limits, input) = entry.pending_open_inputs()?;
    let mut credentials = keepass::build_credentials(&input)?;
    let vault = match &source {
        PendingSource::File(path) => {
            let bytes = keepass::file::read_vault(path, limits.read.max_input_bytes)?;
            Vault::open(&bytes, &mut credentials, limits)?
        }
        PendingSource::Bytes(bytes) => Vault::open(bytes, &mut credentials, limits)?,
    };
    let freed = entry.pending_source_bytes();
    entry.install_opened(vault)?;
    Ok(freed)
}

/// Synchronous save to the bound file or an explicit path. Installs explicit
/// credentials / rebinds the bound path only on success.
fn save_sync_to_file(
    ctx: &Ctx<'_>,
    entry: &mut HandleEntry,
    explicit: Option<CredentialInput>,
    options: &SaveOptions,
    target: Option<String>,
) -> KResult<()> {
    if host_file_denied(ctx) {
        return Err(permission_denied());
    }
    if virtual_fs_refusal(ctx).is_some() {
        return Err(Boundary::Keepass(KeePassError::new(
            keepass::KeePassErrorCode::Unsupported,
            "KDBX file helpers are unavailable in virtual-fs mode",
        )));
    }
    // Pending takes precedence, then the bound-path error, then credentials.
    entry.vault()?;
    let path = match target {
        Some(path) => path,
        None => entry.bound_path().map(str::to_owned).ok_or_else(|| {
            Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Invalid,
                "database has no bound file path; use saveAs() or toBytes()",
            ))
        })?,
    };
    let effective = entry.effective_credentials(explicit.as_ref())?;
    let mut credentials = keepass::build_credentials(&effective)?;
    // Serialize without mutating the live vault's format state: only a
    // successful write below may re-stamp it (e.g. a failed kdbx3 saveAs
    // must not downgrade a KDBX 4.1 vault).
    let outcome = entry
        .vault_mut()?
        .save_with_result(&mut credentials, options)?;
    let (bytes, write_options, version, rounds, compression) = outcome.into_saved();
    keepass::file::write_vault(&path, &bytes)?;
    if let Some(input) = explicit {
        entry.set_credentials(input);
    }
    entry.set_bound_path(path);
    entry
        .vault_mut()?
        .apply_saved_format(write_options, version, rounds, compression);
    Ok(())
}

fn acquire_save_permit(ctx: &Ctx<'_>, handle: u64) -> KResult<SaveInflightGuard> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    let counter = state
        .keepass_state
        .borrow()
        .inflight_saves(handle)
        .ok_or_else(|| Boundary::Keepass(KeePassError::closed()))?;
    SaveInflightGuard::try_acquire(&counter)
}

fn insert_entry(ctx: &Ctx<'_>, entry: HandleEntry) -> KResult<u64> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(Boundary::Internal)?;
    state.keepass_state.borrow_mut().insert(entry)
}

/// Measures async-save admission bytes without cloning the snapshot or
/// credentials, reserves the job slot, and only then clones both for the
/// worker. Returns the effective credentials, the snapshot, the save
/// permit, the job guard, and the handle's closed flag.
fn prepare_async_save<'js>(
    ctx: &Ctx<'js>,
    handle: u64,
    explicit: &Option<CredentialInput>,
    permit: SaveInflightGuard,
) -> KResult<(
    CredentialInput,
    Vault,
    SaveInflightGuard,
    PendingJobGuard,
    Arc<AtomicBool>,
)> {
    let closed = closed_flag(ctx, handle)?;
    let pending = with_entry_mut(ctx, handle, |entry| {
        let credential_bytes = match explicit {
            Some(input) => credential_reserved_bytes(input),
            None => entry.pending_reserved_bytes(),
        };
        let vault = entry.vault_mut()?;
        vault.prepare_snapshot()?;
        Ok(vault.estimated_job_bytes().saturating_add(credential_bytes))
    })?;
    let job = PendingJobGuard::try_reserve(ctx, pending)?;
    let (effective, snapshot) = with_entry_mut(ctx, handle, |entry| {
        let effective = entry.effective_credentials(explicit.as_ref())?;
        let vault = entry.vault_mut()?;
        Ok((effective, vault.snapshot()))
    })?;
    Ok((effective, snapshot, permit, job, closed))
}

/// Applies a completed save's format state and explicit credentials to
/// the live handle. Propagates `VAEL_KEEPASS_CLOSED` when the handle was
/// closed while the worker ran instead of silently discarding it.
fn install_saved(
    ctx: &Ctx<'_>,
    handle: u64,
    explicit: &Option<CredentialInput>,
    saved: (
        Option<keepass::CrateWriteOptions>,
        Option<&'static str>,
        Option<u64>,
        Option<keepass::CrateCompression>,
    ),
    bound_path: Option<String>,
) -> KResult<()> {
    let (write_options, version, rounds, compression) = saved;
    with_entry_mut(ctx, handle, |entry| {
        if let Ok(vault) = entry.vault_mut() {
            vault.apply_saved_format(write_options, version, rounds, compression);
        }
        if let Some(input) = explicit {
            entry.set_credentials(input.clone());
        }
        if let Some(path) = bound_path {
            entry.set_bound_path(path);
        }
        Ok(())
    })
}

/// Maps an install outcome to the JSON envelope the facade expects:
/// success, the `KeePassError` (including `VAEL_KEEPASS_CLOSED`), or a
/// genuine JS exception.
fn finish_installed<'js>(ctx: &Ctx<'js>, installed: KResult<()>) -> Result<Value<'js>> {
    match installed {
        Ok(()) => Ok(JsString::from_str(ctx.clone(), &json::ok_unit())?.into_value()),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

fn closed_outcome<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    Ok(JsString::from_str(ctx.clone(), &json::error(&KeePassError::closed()))?.into_value())
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn encode_find(value: Option<keepass::FindResult>) -> String {
    match value {
        Some(keepass::FindResult::Entry(entry)) => json::ok_entry_info(&entry),
        Some(keepass::FindResult::Group(group)) => json::ok_group_info(&group),
        None => json::ok("null"),
    }
}

fn module_call<'js>(ctx: &Ctx<'js>, method: &str, args: &Array<'js>) -> KResult<String> {
    let length = args.len();
    match method {
        "create" => {
            if length > 1 {
                return Err(type_error(ctx, "create takes zero or one argument"));
            }
            let mut limits = Limits::standard();
            let mut name = None;
            let mut description = None;
            if length == 1 {
                let value: Value = args.get(0)?;
                if !value.is_undefined() {
                    let mut profile = KeePassLimitsProfile::Standard;
                    let mut overrides = KeePassLimits::default();
                    visit_object(
                        ctx,
                        &value,
                        "options must be a plain object",
                        |ctx, key, field| {
                            match key {
                                "profile" => {
                                    let text = read_string(
                                        ctx,
                                        field,
                                        "options.profile must be a string",
                                    )?;
                                    profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                                    type_error(
                                        ctx,
                                        "options.profile must be \"standard\" or \"trusted\"",
                                    )
                                })?;
                                }
                                "limits" => overrides = parse_limits_object(ctx, field)?,
                                "name" => {
                                    name = Some(read_string(
                                        ctx,
                                        field,
                                        "options.name must be a string",
                                    )?);
                                }
                                "description" => {
                                    description = Some(read_string(
                                        ctx,
                                        field,
                                        "options.description must be a string",
                                    )?);
                                }
                                _ => return Err(type_error(ctx, "unknown option key")),
                            }
                            Ok(())
                        },
                    )?;
                    limits = profile.limits().apply(&overrides)?;
                }
            }
            let vault = Vault::create(limits, name, description)?;
            let id = insert_entry(ctx, HandleEntry::opened(vault, None, None))?;
            Ok(json::ok(&id.to_string()))
        }
        "createPending" => {
            if !(3..=4).contains(&length) {
                return Err(type_error(
                    ctx,
                    "createPending takes a source kind, source, credentials, and optional options",
                ));
            }
            let kind_value: Value = args.get(0)?;
            let kind = read_string(ctx, &kind_value, "source kind must be a string")?;
            let source_value: Value = args.get(1)?;
            let credentials_value: Value = args.get(2)?;
            let options_value: Value = if length == 4 {
                args.get(3)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let limits = parse_limits(ctx, &options_value)?;
            let entry = match kind.as_str() {
                "file" => {
                    if host_file_denied(ctx) {
                        return Err(permission_denied());
                    }
                    if virtual_fs_refusal(ctx).is_some() {
                        return Err(Boundary::Keepass(KeePassError::new(
                            keepass::KeePassErrorCode::Unsupported,
                            "KDBX file helpers are unavailable in virtual-fs mode",
                        )));
                    }
                    let path = read_string(ctx, &source_value, "path must be a string")?;
                    if path.is_empty() || path.contains('\0') || path.len() > MAX_PATH_BYTES {
                        return Err(Boundary::Keepass(KeePassError::new(
                            keepass::KeePassErrorCode::Invalid,
                            "invalid KDBX path",
                        )));
                    }
                    let input =
                        parse_credentials(ctx, &credentials_value, true, host_file_denied(ctx))?;
                    drop(keepass::build_credentials(&input)?);
                    HandleEntry::pending(
                        PendingSource::File(path.clone()),
                        limits,
                        input,
                        Some(path),
                    )
                }
                "bytes" => {
                    let vault_limit =
                        usize::try_from(limits.read.max_input_bytes).unwrap_or(usize::MAX);
                    let bytes = read_bytes_limited(
                        ctx,
                        &source_value,
                        "bytes must be a Uint8Array",
                        vault_limit,
                    )?;
                    let input =
                        parse_credentials(ctx, &credentials_value, false, host_file_denied(ctx))?;
                    drop(keepass::build_credentials(&input)?);
                    HandleEntry::pending(
                        PendingSource::Bytes(zeroize::Zeroizing::new(bytes)),
                        limits,
                        input,
                        None,
                    )
                }
                _ => return Err(type_error(ctx, "unknown pending source kind")),
            };
            let id = insert_entry(ctx, entry)?;
            Ok(json::ok(&id.to_string()))
        }
        "open" | "openFile" => {
            if method == "openFile" && host_file_denied(ctx) {
                return Err(permission_denied());
            }
            if method == "openFile" && virtual_fs_refusal(ctx).is_some() {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )));
            }
            if !(2..=3).contains(&length) {
                return Err(type_error(ctx, "open takes two or three arguments"));
            }
            let first: Value = args.get(0)?;
            let credentials_value: Value = args.get(1)?;
            let options_value: Value = if length == 3 {
                args.get(2)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let input = parse_credentials(
                ctx,
                &credentials_value,
                method == "openFile",
                host_file_denied(ctx),
            )?;
            let limits = parse_limits(ctx, &options_value)?;
            let bound_path = if method == "openFile" {
                Some(read_string(ctx, &first, "path must be a string")?)
            } else {
                None
            };
            let bytes = if let Some(path) = &bound_path {
                keepass::file::read_vault(path, limits.read.max_input_bytes)?
            } else {
                let vault_limit =
                    usize::try_from(limits.read.max_input_bytes).unwrap_or(usize::MAX);
                read_bytes_limited(ctx, &first, "bytes must be a Uint8Array", vault_limit)?
            };
            let mut credentials = keepass::build_credentials(&input)?;
            let vault = Vault::open(&bytes, &mut credentials, limits)?;
            let id = insert_entry(ctx, HandleEntry::opened(vault, Some(input), bound_path))?;
            Ok(json::ok(&id.to_string()))
        }
        "parseOtpUri" => {
            if length != 1 {
                return Err(type_error(ctx, "parseOtpUri takes one argument"));
            }
            let uri: Value = args.get(0)?;
            let otp_uri = read_secret_string(ctx, &uri, "uri must be a string")?;
            Ok(json::ok(&json::otp_config(&keepass::parse_otp_uri(
                otp_uri.as_str(),
            )?)))
        }
        "totp" => {
            if !(1..=2).contains(&length) {
                return Err(type_error(ctx, "totp takes one or two arguments"));
            }
            let params: Value = args.get(0)?;
            let parsed = parse_totp(ctx, &params)?;
            let timestamp = if length == 2 {
                let value: Value = args.get(1)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            let code = zeroize::Zeroizing::new(keepass::totp(&totp_params(&parsed), timestamp)?);
            Ok(json::ok_string(&code))
        }
        "hotp" => {
            if length != 1 {
                return Err(type_error(ctx, "hotp takes one argument"));
            }
            let params: Value = args.get(0)?;
            let parsed = parse_hotp(ctx, &params)?;
            Ok(json::ok_string(&keepass::hotp(&hotp_params(&parsed))?))
        }
        "verifyTotp" => {
            if !(2..=4).contains(&length) {
                return Err(type_error(ctx, "verifyTotp takes two to four arguments"));
            }
            let code: Value = args.get(0)?;
            let code = read_string(ctx, &code, "code must be a string")?;
            let params: Value = args.get(1)?;
            let parsed = parse_totp(ctx, &params)?;
            let timestamp = if length >= 3 {
                let value: Value = args.get(2)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            let window = if length == 4 {
                let value: Value = args.get(3)?;
                if value.is_undefined() {
                    1
                } else {
                    read_u64(ctx, &value, "window must be a safe integer")?
                }
            } else {
                1
            };
            if window > 5 {
                return Err(type_error(ctx, "window must be at most 5"));
            }
            Ok(json::ok_bool(keepass::verify_totp(
                &code,
                &totp_params(&parsed),
                timestamp,
                window,
            )?))
        }
        "verifyHotp" => {
            if !(2..=3).contains(&length) {
                return Err(type_error(ctx, "verifyHotp takes two or three arguments"));
            }
            let code: Value = args.get(0)?;
            let code = read_string(ctx, &code, "code must be a string")?;
            let params: Value = args.get(1)?;
            let parsed = parse_hotp(ctx, &params)?;
            let lookahead = if length == 3 {
                let value: Value = args.get(2)?;
                if value.is_undefined() {
                    0
                } else {
                    read_u64(ctx, &value, "lookahead must be a safe integer")?
                }
            } else {
                0
            };
            if lookahead > 10 {
                return Err(type_error(ctx, "lookahead must be at most 10"));
            }
            Ok(json::ok_bool(keepass::verify_hotp(
                &code,
                &hotp_params(&parsed),
                lookahead,
            )?))
        }
        _ => Err(type_error(ctx, "unknown KDBX module method")),
    }
}

fn method_call<'js>(
    ctx: &Ctx<'js>,
    handle: u64,
    method: &str,
    args: &Array<'js>,
) -> KResult<String> {
    let length = args.len();
    let string_arg = |index: usize, message: &str| -> KResult<String> {
        let value: Value = args.get(index).map_err(Boundary::Js)?;
        read_string(ctx, &value, message)
    };
    match method {
        "entryCount" => with_vault(ctx, handle, |vault| {
            let mut entries = 0usize;
            vault.db.walk(|_| {}, |_| entries += 1);
            Ok(json::ok(&entries.to_string()))
        }),
        "close" => {
            close_handle(ctx, handle)?;
            Ok(json::ok_unit())
        }
        "isOpened" => with_entry_ref(ctx, handle, |entry| Ok(json::ok_bool(entry.is_opened()))),
        "openPending" => {
            if length != 0 {
                return Err(type_error(ctx, "openPending takes no arguments"));
            }
            let freed = with_entry_mut(ctx, handle, |entry| open_pending_sync(ctx, entry))?;
            if freed > 0 {
                subtract_pending_source(ctx, freed)?;
            }
            Ok(json::ok_unit())
        }
        "saveBoundSync" => {
            if virtual_fs_refusal(ctx).is_some() {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )));
            }
            if length > 2 {
                return Err(type_error(ctx, "saveBoundSync takes zero to two arguments"));
            }
            let credentials_value: Value = if length >= 1 {
                args.get(0)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let explicit = parse_optional_credentials(ctx, &credentials_value, true)?;
            let options_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_save_options(ctx, &options_value)?;
            let _save_permit = acquire_save_permit(ctx, handle)?;
            with_entry_mut(ctx, handle, |entry| {
                save_sync_to_file(ctx, entry, explicit, &options, None)?;
                Ok(json::ok_unit())
            })
        }
        "saveAsSync" => {
            if !(1..=3).contains(&length) {
                return Err(type_error(ctx, "saveAsSync takes one to three arguments"));
            }
            if virtual_fs_refusal(ctx).is_some() {
                return Err(Boundary::Keepass(KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )));
            }
            let path = string_arg(0, "path must be a string")?;
            let credentials_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let explicit = parse_optional_credentials(ctx, &credentials_value, true)?;
            let options_value: Value = if length >= 3 {
                args.get(2)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_save_options(ctx, &options_value)?;
            let _save_permit = acquire_save_permit(ctx, handle)?;
            with_entry_mut(ctx, handle, |entry| {
                save_sync_to_file(ctx, entry, explicit, &options, Some(path.clone()))?;
                Ok(json::ok_unit())
            })
        }
        "meta" => with_vault(ctx, handle, |vault| {
            Ok(json::ok(&json::database_meta(&vault.meta())))
        }),
        "rootGroup" => with_vault(ctx, handle, |vault| {
            Ok(json::ok_group_info(&vault.root_group()))
        }),
        "findEntryByPath" => {
            let path = string_arg(0, "path must be a string")?;
            let query: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let comparison = parse_comparison(ctx, &query)?;
            with_vault(ctx, handle, |vault| {
                Ok(match vault.find_entry_by_path(&path, comparison)? {
                    Some(entry) => json::ok_entry_info(&entry),
                    None => json::ok("null"),
                })
            })
        }
        "findGroupByPath" => {
            let path = string_arg(0, "path must be a string")?;
            let query: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let comparison = parse_comparison(ctx, &query)?;
            with_vault(ctx, handle, |vault| {
                Ok(match vault.find_group_by_path(&path, comparison)? {
                    Some(group) => json::ok_group_info(&group),
                    None => json::ok("null"),
                })
            })
        }
        "findByUuid" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| {
                Ok(encode_find(vault.find_by_uuid(&uuid)?))
            })
        }
        "listEntries" => {
            let options_value: Value = if length >= 1 {
                args.get(0)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_list(ctx, &options_value)?;
            with_vault(ctx, handle, |vault| Ok(vault.list_entries_json(options)?))
        }
        "listGroups" => {
            let options_value: Value = if length >= 1 {
                args.get(0)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_list(ctx, &options_value)?;
            with_vault(ctx, handle, |vault| Ok(vault.list_groups_json(options)?))
        }
        "search" => {
            let query = string_arg(0, "query must be a string")?;
            let comparison = if length >= 2 {
                let options: Value = args.get(1)?;
                parse_comparison(ctx, &options)?
            } else {
                PathComparison::AsciiCaseInsensitive
            };
            with_vault(ctx, handle, |vault| {
                Ok(vault.search_json(&query, comparison)?)
            })
        }
        "createGroup" => {
            let parent = string_arg(0, "parentUuid must be a string")?;
            let input_value: Value = args.get(1)?;
            let input = parse_group_input(ctx, &input_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_group_info(&vault.create_group(&parent, &input)?))
            })
        }
        "renameGroup" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_group_info(&vault.rename_group(&uuid, &name)?))
            })
        }
        "createEntry" => {
            let group = string_arg(0, "groupUuid must be a string")?;
            let input_value: Value = args.get(1)?;
            let input = parse_entry_input(ctx, &input_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.create_entry(&group, &input)?))
            })
        }
        "updateEntry" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let patch_value: Value = args.get(1)?;
            let patch = parse_entry_patch(ctx, &patch_value)?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.update_entry(&uuid, &patch)?))
            })
        }
        "setField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let field_value: Value = args.get(1)?;
            let mut key = String::new();
            let mut value = String::new();
            let mut protected = false;
            visit_object(
                ctx,
                &field_value,
                "field must be a plain object",
                |ctx, name, item| {
                    match name {
                        "key" => key = read_string(ctx, item, "field.key must be a string")?,
                        "value" => value = read_string(ctx, item, "field.value must be a string")?,
                        "protected" => {
                            protected = read_bool(ctx, item, "field.protected must be a boolean")?;
                        }
                        _ => return Err(type_error(ctx, "unknown field key")),
                    }
                    Ok(())
                },
            )?;
            with_vault_mut(ctx, handle, |vault| {
                vault.set_field(&uuid, &key, &value, protected)?;
                Ok(json::ok_unit())
            })
        }
        "removeField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let key = string_arg(1, "key must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.remove_field(&uuid, &key)?;
                Ok(json::ok_unit())
            })
        }
        "setAttachment" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            let data_value: Value = args.get(2)?;
            let data = read_bytes(ctx, &data_value, "data must be a Uint8Array")?;
            let mut protected = true;
            if length >= 4 {
                let options: Value = args.get(3)?;
                if !options.is_undefined() {
                    visit_object(
                        ctx,
                        &options,
                        "options must be a plain object",
                        |ctx, key, item| {
                            match key {
                                "protected" => {
                                    protected = read_bool(
                                        ctx,
                                        item,
                                        "options.protected must be a boolean",
                                    )?;
                                }
                                _ => return Err(type_error(ctx, "unknown option key")),
                            }
                            Ok(())
                        },
                    )?;
                }
            }
            with_vault_mut(ctx, handle, |vault| {
                vault.set_attachment(&uuid, &name, data, protected)?;
                Ok(json::ok_unit())
            })
        }
        "removeAttachment" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let name = string_arg(1, "name must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.remove_attachment(&uuid, &name)?;
                Ok(json::ok_unit())
            })
        }
        "revealPassword" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| {
                let revealed = zeroize::Zeroizing::new(vault.reveal_password(&uuid)?);
                Ok(json::ok_string(&revealed))
            })
        }
        "revealField" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let key = string_arg(1, "key must be a string")?;
            with_vault(ctx, handle, |vault| {
                let revealed = zeroize::Zeroizing::new(vault.reveal_field(&uuid, &key)?);
                Ok(json::ok_string(&revealed))
            })
        }
        "history" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault(ctx, handle, |vault| Ok(vault.history_json(&uuid)?))
        }
        "restoreHistory" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let index_value: Value = args.get(1)?;
            let index =
                usize::try_from(read_u64(ctx, &index_value, "index must be a safe integer")?)
                    .map_err(|_| type_error(ctx, "index must be a safe integer"))?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_entry_info(&vault.restore_history(&uuid, index)?))
            })
        }
        "totp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let timestamp = if length >= 2 {
                let value: Value = args.get(1)?;
                if value.is_undefined() {
                    now_seconds()
                } else {
                    read_u64(ctx, &value, "timestamp must be a safe integer")?
                }
            } else {
                now_seconds()
            };
            with_vault(ctx, handle, |vault| {
                let code = zeroize::Zeroizing::new(vault.totp(&uuid, timestamp)?);
                Ok(json::ok_string(&code))
            })
        }
        "setOtp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let uri_value: Value = args.get(1).map_err(Boundary::Js)?;
            let otp_uri = read_secret_string(ctx, &uri_value, "uri must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.set_otp(&uuid, otp_uri.as_str())?;
                Ok(json::ok_unit())
            })
        }
        "setOtpParams" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let params_value: Value = args.get(1)?;
            set_otp_params(ctx, handle, &uuid, &params_value)?;
            Ok(json::ok_unit())
        }
        "clearOtp" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                Ok(json::ok_bool(vault.clear_otp(&uuid)?))
            })
        }
        "move" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let parent = string_arg(1, "newParentUuid must be a string")?;
            with_vault_mut(ctx, handle, |vault| {
                vault.move_node(&uuid, &parent)?;
                Ok(json::ok_unit())
            })
        }
        "deleteEntry" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let options_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_delete(ctx, &options_value)?;
            with_vault_mut(ctx, handle, |vault| {
                vault.delete_entry(&uuid, options)?;
                Ok(json::ok_unit())
            })
        }
        "deleteGroup" => {
            let uuid = string_arg(0, "uuid must be a string")?;
            let options_value: Value = if length >= 2 {
                args.get(1)?
            } else {
                Value::new_undefined(ctx.clone())
            };
            let options = parse_delete(ctx, &options_value)?;
            with_vault_mut(ctx, handle, |vault| {
                vault.delete_group(&uuid, options)?;
                Ok(json::ok_unit())
            })
        }
        "emptyRecycleBin" => with_vault_mut(ctx, handle, |vault| {
            Ok(json::ok(&vault.empty_recycle_bin()?.to_string()))
        }),
        "merge" => {
            let other_value: Value = args.get(0)?;
            let other = read_u64(ctx, &other_value, "other must be a Database")?;
            let strategy_value: Value = args.get(1)?;
            let strategy = read_string(ctx, &strategy_value, "strategy must be a string")?;
            let strategy = match strategy.as_str() {
                "keep-target" => MergeStrategyOption::KeepTarget,
                "prefer-source" => MergeStrategyOption::PreferSource,
                "newest" => MergeStrategyOption::Newest,
                _ => {
                    return Err(type_error(
                        ctx,
                        "strategy must be keep-target, prefer-source, or newest",
                    ));
                }
            };
            if other == handle {
                return Ok(json::ok_unit());
            }
            let snapshot = with_vault(ctx, other, |source| Ok(source.snapshot()))?;
            with_vault_mut(ctx, handle, |vault| {
                vault.merge(&snapshot, strategy)?;
                Ok(json::ok_unit())
            })
        }
        _ => Err(type_error(ctx, "unknown KDBX method")),
    }
}

fn set_otp_params<'js>(ctx: &Ctx<'js>, handle: u64, uuid: &str, value: &Value<'js>) -> KResult<()> {
    let mut account = String::new();
    let mut issuer: Option<String> = None;
    let mut parsed = ParsedTotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        period: 30,
        encoder: OtpEncoderOption::Standard,
    };
    let mut counter: Option<u64> = None;
    let mut seen_secret = false;
    visit_object(
        ctx,
        value,
        "params must be a plain object",
        |ctx, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(ctx, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(ctx, field)?,
                "digits" => parsed.digits = parse_otp_digits(ctx, field)?,
                "period" => {
                    parsed.period = read_u64(ctx, field, "period must be a positive integer")?
                }
                "encoder" => parsed.encoder = parse_otp_encoder(ctx, field)?,
                "counter" => {
                    counter = Some(read_u64(ctx, field, "counter must be a safe integer")?)
                }
                "account" => account = read_string(ctx, field, "account must be a string")?,
                "issuer" => {
                    if field.is_null() {
                        issuer = None;
                    } else {
                        issuer = Some(read_string(ctx, field, "issuer must be a string")?);
                    }
                }
                _ => return Err(type_error(ctx, "unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error(ctx, "params.secret is required"));
    }
    let secret = zeroize::Zeroizing::new(match &parsed.secret {
        SecretInput::Base32(text) => text.clone(),
        SecretInput::Bytes(bytes) => keepass::encode_base32(bytes),
    });
    let digits = match parsed.digits {
        OtpDigitsOption::Five => keepass::CrateOtpDigits::Five,
        OtpDigitsOption::Six => keepass::CrateOtpDigits::Six,
        OtpDigitsOption::Eight => keepass::CrateOtpDigits::Eight,
    };
    let algorithm = match parsed.algorithm {
        OtpAlgorithmOption::Sha1 => keepass::CrateOtpAlgorithm::Sha1,
        OtpAlgorithmOption::Sha256 => keepass::CrateOtpAlgorithm::Sha256,
        OtpAlgorithmOption::Sha512 => keepass::CrateOtpAlgorithm::Sha512,
    };
    let encoder = match parsed.encoder {
        OtpEncoderOption::Standard => keepass::CrateOtpEncoder::Standard,
        OtpEncoderOption::Steam => keepass::CrateOtpEncoder::Steam,
    };
    let kind = if counter.is_some() {
        keepass::CrateOtpKind::Hotp
    } else {
        keepass::CrateOtpKind::Totp
    };
    let params = keepass::otp_uri_params(
        kind,
        &account,
        issuer.as_deref(),
        &secret,
        algorithm,
        digits,
        counter,
        Some(parsed.period),
        encoder,
    );
    with_vault_mut(ctx, handle, |vault| {
        vault.set_otp_params(uuid, params)?;
        Ok(())
    })
}

fn finish<'js>(ctx: &Ctx<'js>, result: KResult<String>) -> Result<Value<'js>> {
    match result {
        Ok(text) => {
            let secret_json = zeroize::Zeroizing::new(text);
            let value = JsString::from_str(ctx.clone(), secret_json.as_str())?.into_value();
            drop(secret_json);
            Ok(value)
        }
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

// ---------------------------------------------------------------------------
// Host functions
// ---------------------------------------------------------------------------

fn host_call<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<String> {
        let handle_value = args
            .0
            .first()
            .ok_or_else(|| type_error(&ctx, "handle is required"))?;
        let handle = read_u64(&ctx, handle_value, "handle must be a safe integer")?;
        let method_value = args
            .0
            .get(1)
            .ok_or_else(|| type_error(&ctx, "method is required"))?;
        let method = read_string(&ctx, method_value, "method must be a string")?;
        let args_value = args
            .0
            .get(2)
            .ok_or_else(|| type_error(&ctx, "args must be an array"))?;
        let array = Array::from_value(args_value.clone())
            .map_err(|_| type_error(&ctx, "args must be an array"))?;
        if handle == 0 {
            module_call(&ctx, &method, &array)
        } else {
            method_call(&ctx, handle, &method, &array)
        }
    })();
    finish(&ctx, result)
}

fn host_reveal_attachment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<(u64, String, String)> {
        let handle = read_u64(
            &ctx,
            args.0
                .first()
                .ok_or_else(|| type_error(&ctx, "handle is required"))?,
            "handle must be a safe integer",
        )?;
        let uuid = read_string(
            &ctx,
            args.0
                .get(1)
                .ok_or_else(|| type_error(&ctx, "uuid is required"))?,
            "uuid must be a string",
        )?;
        let name = read_string(
            &ctx,
            args.0
                .get(2)
                .ok_or_else(|| type_error(&ctx, "name is required"))?,
            "name must be a string",
        )?;
        Ok((handle, uuid, name))
    })();
    let (handle, uuid, name) = match result {
        Ok(value) => value,
        Err(Boundary::Js(error)) => return Err(error),
        Err(Boundary::Keepass(error)) => {
            return Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value());
        }
        Err(Boundary::Internal) => {
            return Ok(
                JsString::from_str(ctx.clone(), &json::error(&KeePassError::internal()))?
                    .into_value(),
            );
        }
    };
    match with_vault(&ctx, handle, |vault| {
        Ok(vault.reveal_attachment(&uuid, &name)?)
    }) {
        Ok(bytes) => ok_bytes(&ctx, bytes),
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

fn ok_bytes<'js>(ctx: &Ctx<'js>, bytes: Vec<u8>) -> Result<Value<'js>> {
    let object = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &object, "ok", true)?;
    define_own_prop(
        ctx,
        &object,
        "value",
        TypedArray::<u8>::new(ctx.clone(), bytes)?,
    )?;
    Ok(object.into_value())
}

fn parse_save_args<'js>(
    ctx: &Ctx<'js>,
    handle: &Value<'js>,
    credentials: &Value<'js>,
    options: &Value<'js>,
    allow_key_path: bool,
) -> KResult<(u64, Option<CredentialInput>, SaveOptions)> {
    let handle = read_u64(ctx, handle, "handle must be a safe integer")?;
    let input = parse_optional_credentials(ctx, credentials, allow_key_path)?;
    let options = parse_save_options(ctx, options)?;
    Ok((handle, input, options))
}

fn host_to_bytes_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let result = (|| -> KResult<Vec<u8>> {
        let (handle, explicit, options) = parse_save_args(
            &ctx,
            args.0
                .first()
                .ok_or_else(|| type_error(&ctx, "handle is required"))?,
            args.0
                .get(1)
                .ok_or_else(|| type_error(&ctx, "credentials are required"))?,
            args.0
                .get(2)
                .ok_or_else(|| type_error(&ctx, "options are required"))?,
            false,
        )?;
        let _save_permit = acquire_save_permit(&ctx, handle)?;
        with_entry_mut(&ctx, handle, |entry| {
            let effective = entry.effective_credentials(explicit.as_ref())?;
            let mut built = keepass::build_credentials(&effective)?;
            let bytes = entry.vault_mut()?.save(&mut built, &options)?;
            if let Some(input) = &explicit {
                entry.set_credentials(input.clone());
            }
            Ok(bytes)
        })
    })();
    finish_bytes(&ctx, result)
}

fn finish_bytes<'js>(ctx: &Ctx<'js>, result: KResult<Vec<u8>>) -> Result<Value<'js>> {
    match result {
        Ok(bytes) => ok_bytes(ctx, bytes),
        Err(Boundary::Js(error)) => Err(error),
        Err(Boundary::Keepass(error)) => {
            Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
        }
        Err(Boundary::Internal) => Ok(JsString::from_str(
            ctx.clone(),
            &json::error(&KeePassError::internal()),
        )?
        .into_value()),
    }
}

fn virtual_fs_refusal<'js>(ctx: &Ctx<'js>) -> Option<Result<Value<'js>>> {
    if ctx
        .userdata::<super::vael::VaelState>()
        .is_some_and(|state| state.in_virtual_fs)
    {
        return Some(
            JsString::from_str(
                ctx.clone(),
                &json::error(&KeePassError::new(
                    keepass::KeePassErrorCode::Unsupported,
                    "KDBX file helpers are unavailable in virtual-fs mode",
                )),
            )
            .map(Value::from),
        );
    }
    None
}

// Async helpers -------------------------------------------------------------

fn spawn_keepass_op<'js, T: Send + 'static>(
    ctx: &Ctx<'js>,
    work: impl FnOnce() -> std::result::Result<T, Boundary> + Send + 'static,
    to_js: impl for<'a> FnOnce(&Ctx<'a>, T) -> Result<Value<'a>> + Send + 'static,
) -> Result<Value<'js>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (work, to_js);
        return Err(Exception::throw_type(
            ctx,
            "async KDBX is unavailable on wasm32",
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
        )?;
        let job = Box::new(move || {
            if cancel_worker.load(Ordering::Acquire) {
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(Boundary::Keepass(KeePassError::internal())));
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let value = match result {
                        Ok(value) => to_js(ctx, value)?,
                        Err(Boundary::Js(error)) => return Err(error),
                        Err(Boundary::Keepass(error)) => {
                            JsString::from_str(ctx.clone(), &json::error(&error))?.into_value()
                        }
                        Err(Boundary::Internal) => JsString::from_str(
                            ctx.clone(),
                            &json::error(&KeePassError::internal()),
                        )?
                        .into_value(),
                    };
                    Ok(crate::reactor::JsOutcome::Resolve(value))
                }),
            );
        });
        if let Err(error) = reactor.spawn_worker(job) {
            let _ = reactor.cancel_op(op_id);
            let message = match error {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let object = new_null_proto_object(ctx)?;
            define_own_prop(ctx, &object, "ok", false)?;
            define_own_prop(ctx, &object, "name", "KeePassError")?;
            define_own_prop(ctx, &object, "code", "VAEL_KEEPASS_INTERNAL")?;
            define_own_prop(ctx, &object, "message", message)?;
            let (promise, resolve, _) = rquickjs::Promise::new(ctx)?;
            let _ = resolve.call::<_, Value<'js>>((object.into_value(),))?;
            return Ok(promise.into_value());
        }
        Ok(promise.into_value())
    }
}

fn host_open<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let options_value = args
        .0
        .get(2)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let limits = match parse_limits(&ctx, &options_value) {
        Ok(limits) => limits,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let input = match parse_credentials(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        false,
        host_file_denied(&ctx),
    ) {
        Ok(input) => input,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let vault_limit = usize::try_from(limits.read.max_input_bytes).unwrap_or(usize::MAX);
    let bytes = match read_bytes_limited(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "bytes are required"))?,
        "bytes must be a Uint8Array",
        vault_limit,
    ) {
        Ok(bytes) => bytes,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let mut reservation = match OpenSlotReservation::try_reserve(&ctx) {
        Ok(reservation) => reservation,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let pending = bytes
        .len()
        .saturating_add(credential_reserved_bytes(&input));
    let job = match PendingJobGuard::try_reserve(&ctx, pending) {
        Ok(job) => job,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let retained = input.clone();
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let mut credentials = keepass::build_credentials(&input)?;
            Ok(Vault::open(&bytes, &mut credentials, limits)?)
        },
        move |ctx, vault| {
            let id = match reservation.commit(ctx, HandleEntry::opened(vault, Some(retained), None))
            {
                Ok(id) => id,
                Err(Boundary::Js(error)) => return Err(error),
                Err(Boundary::Keepass(error)) => {
                    return Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value());
                }
                Err(Boundary::Internal) => {
                    return Ok(JsString::from_str(
                        ctx.clone(),
                        &json::error(&KeePassError::internal()),
                    )?
                    .into_value());
                }
            };
            Ok(JsString::from_str(ctx.clone(), &json::ok(&id.to_string()))?.into_value())
        },
    )
}

fn host_open_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let path = match read_string(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "path is required"))?,
        "path must be a string",
    ) {
        Ok(path) => path,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    if host_file_denied(&ctx) {
        return finish(&ctx, Err(permission_denied()));
    }
    let input = match parse_credentials(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        true,
        host_file_denied(&ctx),
    ) {
        Ok(input) => input,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let options_value = args
        .0
        .get(2)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let limits = match parse_limits(&ctx, &options_value) {
        Ok(limits) => limits,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let mut reservation = match OpenSlotReservation::try_reserve(&ctx) {
        Ok(reservation) => reservation,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let job = match PendingJobGuard::try_reserve(
        &ctx,
        path.len().saturating_add(credential_reserved_bytes(&input)),
    ) {
        Ok(job) => job,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let retained = input.clone();
    let bound = path.clone();
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let bytes = keepass::file::read_vault(&path, limits.read.max_input_bytes)?;
            let mut credentials = keepass::build_credentials(&input)?;
            Ok(Vault::open(&bytes, &mut credentials, limits)?)
        },
        move |ctx, vault| {
            let id = match reservation
                .commit(ctx, HandleEntry::opened(vault, Some(retained), Some(bound)))
            {
                Ok(id) => id,
                Err(Boundary::Js(error)) => return Err(error),
                Err(Boundary::Keepass(error)) => {
                    return Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value());
                }
                Err(Boundary::Internal) => {
                    return Ok(JsString::from_str(
                        ctx.clone(),
                        &json::error(&KeePassError::internal()),
                    )?
                    .into_value());
                }
            };
            Ok(JsString::from_str(ctx.clone(), &json::ok(&id.to_string()))?.into_value())
        },
    )
}

fn host_open_handle<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let handle = match read_u64(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        "handle must be a safe integer",
    ) {
        Ok(handle) => handle,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    // Take the single-open guard and measure the pending reservation
    // before cloning the source or credentials.
    let (open_guard, pending) = match with_entry_mut(&ctx, handle, |entry| {
        let guard = entry.try_begin_open()?;
        if entry.pending_is_file() && host_file_denied(&ctx) {
            return Err(permission_denied());
        }
        if entry.pending_is_file() && virtual_fs_refusal(&ctx).is_some() {
            return Err(Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Unsupported,
                "KDBX file helpers are unavailable in virtual-fs mode",
            )));
        }
        Ok((guard, entry.pending_reserved_bytes()))
    }) {
        Ok(guarded) => guarded,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let job = match PendingJobGuard::try_reserve(&ctx, pending) {
        Ok(job) => job,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let closed = match closed_flag(&ctx, handle) {
        Ok(flag) => flag,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let (source, limits, input) =
        match with_entry_ref(&ctx, handle, |entry| Ok(entry.pending_open_inputs()?)) {
            Ok(inputs) => inputs,
            Err(Boundary::Js(error)) => return Err(error),
            Err(other) => return finish(&ctx, Err(other)),
        };
    let closed_worker = Arc::clone(&closed);
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let mut credentials = keepass::build_credentials(&input)?;
            let vault = match &source {
                PendingSource::File(path) => {
                    let bytes = keepass::file::read_vault(path, limits.read.max_input_bytes)?;
                    Vault::open(&bytes, &mut credentials, limits)?
                }
                PendingSource::Bytes(bytes) => Vault::open(bytes, &mut credentials, limits)?,
            };
            if closed_worker.load(Ordering::Acquire) {
                return Err(Boundary::Keepass(KeePassError::closed()));
            }
            Ok(vault)
        },
        move |ctx, vault| {
            // Held until the install attempt below has run.
            let _open_guard = open_guard;
            if closed.load(Ordering::Acquire) {
                return closed_outcome(ctx);
            }
            let installed = with_entry_mut(ctx, handle, |entry| {
                let freed = entry.pending_source_bytes();
                entry.install_opened(vault)?;
                Ok(freed)
            });
            match installed {
                Ok(freed) => {
                    if freed > 0 && subtract_pending_source(ctx, freed).is_err() {
                        return Ok(JsString::from_str(
                            ctx.clone(),
                            &json::error(&KeePassError::internal()),
                        )?
                        .into_value());
                    }
                    Ok(JsString::from_str(ctx.clone(), &json::ok_unit())?.into_value())
                }
                Err(Boundary::Keepass(error)) => {
                    Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value())
                }
                Err(Boundary::Js(error)) => Err(error),
                Err(Boundary::Internal) => Ok(JsString::from_str(
                    ctx.clone(),
                    &json::error(&KeePassError::internal()),
                )?
                .into_value()),
            }
        },
    )
}

fn host_to_bytes<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let (handle, explicit, options) = match parse_save_args(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        args.0
            .get(2)
            .ok_or_else(|| Exception::throw_type(&ctx, "options are required"))?,
        false,
    ) {
        Ok(parts) => parts,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let permit = match acquire_save_permit(&ctx, handle) {
        Ok(permit) => permit,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let prepared = match prepare_async_save(&ctx, handle, &explicit, permit) {
        Ok(prepared) => prepared,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let (input, snapshot, permit, job, closed) = prepared;
    let closed_worker = Arc::clone(&closed);
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let mut snapshot = snapshot;
            let mut credentials = keepass::build_credentials(&input)?;
            let outcome = snapshot.save_with_result(&mut credentials, &options)?;
            let saved = outcome.into_saved();
            if closed_worker.load(Ordering::Acquire) {
                return Err(Boundary::Keepass(KeePassError::closed()));
            }
            Ok(saved)
        },
        move |ctx, (bytes, write_options, version, rounds, compression)| {
            // Held until state installation below has run: a second save
            // keeps failing fast for the whole flight.
            let _permit = permit;
            if closed.load(Ordering::Acquire) {
                return closed_outcome(ctx);
            }
            match install_saved(
                ctx,
                handle,
                &explicit,
                (write_options, version, rounds, compression),
                None,
            ) {
                Ok(()) => {}
                Err(Boundary::Keepass(error)) => {
                    return Ok(JsString::from_str(ctx.clone(), &json::error(&error))?.into_value());
                }
                Err(Boundary::Js(error)) => return Err(error),
                Err(Boundary::Internal) => {
                    return Ok(JsString::from_str(
                        ctx.clone(),
                        &json::error(&KeePassError::internal()),
                    )?
                    .into_value());
                }
            }
            ok_bytes(ctx, bytes)
        },
    )
}

fn host_save_as<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if host_file_denied(&ctx) {
        return finish(&ctx, Err(permission_denied()));
    }
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let (handle, explicit, options) = match parse_save_args(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        args.0
            .get(2)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        args.0
            .get(3)
            .ok_or_else(|| Exception::throw_type(&ctx, "options are required"))?,
        true,
    ) {
        Ok(parts) => parts,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let path = match read_string(
        &ctx,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "path is required"))?,
        "path must be a string",
    ) {
        Ok(path) => path,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let permit = match acquire_save_permit(&ctx, handle) {
        Ok(permit) => permit,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let prepared = match prepare_async_save(&ctx, handle, &explicit, permit) {
        Ok(prepared) => prepared,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let (input, snapshot, permit, job, closed) = prepared;
    let gate = match write_gate(&ctx, handle) {
        Ok(gate) => gate,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let write_path = path.clone();
    let closed_worker = Arc::clone(&closed);
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let mut snapshot = snapshot;
            let mut credentials = keepass::build_credentials(&input)?;
            let outcome = snapshot.save_with_result(&mut credentials, &options)?;
            let saved = outcome.into_saved();
            // Hold the write gate across the closed check and the disk
            // write so `close()` cannot return while this write runs.
            let _gate = gate.lock().map_err(|_| Boundary::Internal)?;
            if closed_worker.load(Ordering::Acquire) {
                return Err(Boundary::Keepass(KeePassError::closed()));
            }
            keepass::file::write_vault(&write_path, &saved.0)?;
            Ok((saved.1, saved.2, saved.3, saved.4))
        },
        move |ctx, (write_options, version, rounds, compression)| {
            // Held until state installation below has run.
            let _permit = permit;
            if closed.load(Ordering::Acquire) {
                return closed_outcome(ctx);
            }
            finish_installed(
                ctx,
                install_saved(
                    ctx,
                    handle,
                    &explicit,
                    (write_options, version, rounds, compression),
                    Some(path.clone()),
                ),
            )
        },
    )
}

fn host_save_bound<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if host_file_denied(&ctx) {
        return finish(&ctx, Err(permission_denied()));
    }
    if let Some(result) = virtual_fs_refusal(&ctx) {
        return result;
    }
    let (handle, explicit, options) = match parse_save_args(
        &ctx,
        args.0
            .first()
            .ok_or_else(|| Exception::throw_type(&ctx, "handle is required"))?,
        args.0
            .get(1)
            .ok_or_else(|| Exception::throw_type(&ctx, "credentials are required"))?,
        args.0
            .get(2)
            .ok_or_else(|| Exception::throw_type(&ctx, "options are required"))?,
        true,
    ) {
        Ok(parts) => parts,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let permit = match acquire_save_permit(&ctx, handle) {
        Ok(permit) => permit,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let bound = match with_entry_ref(&ctx, handle, |entry| {
        entry.vault()?;
        entry.bound_path().map(str::to_owned).ok_or_else(|| {
            Boundary::Keepass(KeePassError::new(
                keepass::KeePassErrorCode::Invalid,
                "database has no bound file path; use saveAs() or toBytes()",
            ))
        })
    }) {
        Ok(bound) => bound,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let prepared = match prepare_async_save(&ctx, handle, &explicit, permit) {
        Ok(prepared) => prepared,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let (input, snapshot, permit, job, closed) = prepared;
    let gate = match write_gate(&ctx, handle) {
        Ok(gate) => gate,
        Err(Boundary::Js(error)) => return Err(error),
        Err(other) => return finish(&ctx, Err(other)),
    };
    let closed_worker = Arc::clone(&closed);
    spawn_keepass_op(
        &ctx,
        move || {
            let _job_guard = job;
            let mut snapshot = snapshot;
            let mut credentials = keepass::build_credentials(&input)?;
            let outcome = snapshot.save_with_result(&mut credentials, &options)?;
            let saved = outcome.into_saved();
            // Hold the write gate across the closed check and the disk
            // write so `close()` cannot return while this write runs.
            let _gate = gate.lock().map_err(|_| Boundary::Internal)?;
            if closed_worker.load(Ordering::Acquire) {
                return Err(Boundary::Keepass(KeePassError::closed()));
            }
            keepass::file::write_vault(&bound, &saved.0)?;
            Ok((saved.1, saved.2, saved.3, saved.4))
        },
        move |ctx, (write_options, version, rounds, compression)| {
            // Held until state installation below has run.
            let _permit = permit;
            if closed.load(Ordering::Acquire) {
                return closed_outcome(ctx);
            }
            finish_installed(
                ctx,
                install_saved(
                    ctx,
                    handle,
                    &explicit,
                    (write_options, version, rounds, compression),
                    None,
                ),
            )
        },
    )
}

/// Creates the frozen public registry object for `vael:keepass`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(factory_source())?;
    let host = new_null_proto_object(ctx)?;
    define_own_method(
        ctx,
        &host,
        "call",
        Function::new(ctx.clone(), host_call)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "toBytesSync",
        Function::new(ctx.clone(), host_to_bytes_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "revealAttachment",
        Function::new(ctx.clone(), host_reveal_attachment)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "open",
        Function::new(ctx.clone(), host_open)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "openFile",
        Function::new(ctx.clone(), host_open_file)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "toBytes",
        Function::new(ctx.clone(), host_to_bytes)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "saveAs",
        Function::new(ctx.clone(), host_save_as)?,
        4,
    )?;
    define_own_method(
        ctx,
        &host,
        "saveBound",
        Function::new(ctx.clone(), host_save_bound)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "openHandle",
        Function::new(ctx.clone(), host_open_handle)?,
        1,
    )?;
    let boot = super::vael::captured_boot_intrinsics(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "jsonParse",
        boot.get::<_, Value<'js>>("jsonParse")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonStringify",
        boot.get::<_, Value<'js>>("jsonStringify")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        boot.get::<_, Value<'js>>("objectFreeze")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectDefineProperty",
        boot.get::<_, Value<'js>>("objectDefineProperty")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectCreate",
        boot.get::<_, Value<'js>>("objectCreate")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "WeakMap",
        boot.get::<_, Value<'js>>("makeWeakMap")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapGet",
        boot.get::<_, Value<'js>>("weakMapGet")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapSet",
        boot.get::<_, Value<'js>>("weakMapSet")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakMapDelete",
        boot.get::<_, Value<'js>>("weakMapDelete")?,
    )?;
    define_own_prop(ctx, &host, "hasOwn", boot.get::<_, Value<'js>>("hasOwn")?)?;
    define_own_prop(
        ctx,
        &host,
        "objectSetPrototypeOf",
        boot.get::<_, Value<'js>>("objectSetPrototypeOf")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "WeakSet",
        boot.get::<_, Value<'js>>("makeWeakSet")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakSetAdd",
        boot.get::<_, Value<'js>>("weakSetAdd")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "weakSetHas",
        boot.get::<_, Value<'js>>("weakSetHas")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "symbolHasInstance",
        boot.get::<_, Value<'js>>("symbolHasInstance")?,
    )?;
    define_own_prop(ctx, &host, "Array", boot.get::<_, Value<'js>>("Array")?)?;
    define_own_prop(ctx, &host, "Promise", boot.get::<_, Value<'js>>("Promise")?)?;
    define_own_prop(
        ctx,
        &host,
        "promiseThen",
        boot.get::<_, Value<'js>>("promiseThen")?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "symbolToStringTag",
        boot.get::<_, Value<'js>>("symbolToStringTag")?,
    )?;
    define_own_prop(ctx, &host, "makeError", boot.get::<_, Value<'js>>("Error")?)?;
    define_own_prop(
        ctx,
        &host,
        "makeTypeError",
        boot.get::<_, Value<'js>>("TypeError")?,
    )?;
    if let Ok(fr) = boot.get::<_, Value<'js>>("FinalizationRegistry") {
        define_own_prop(ctx, &host, "FinalizationRegistry", fr)?;
    }
    if let Ok(function_call) = boot.get::<_, Value<'js>>("functionCall") {
        define_own_prop(ctx, &host, "functionCall", function_call)?;
    }
    if let Ok(register) = boot.get::<_, Value<'js>>("registryRegister") {
        define_own_prop(ctx, &host, "registryRegister", register)?;
    }
    if let Ok(unregister) = boot.get::<_, Value<'js>>("registryUnregister") {
        define_own_prop(ctx, &host, "registryUnregister", unregister)?;
    }
    if let Ok(dispose) = boot.get::<_, Value<'js>>("symbolDispose") {
        define_own_prop(ctx, &host, "symbolDispose", dispose)?;
    }
    if let Ok(async_dispose) = boot.get::<_, Value<'js>>("symbolAsyncDispose") {
        define_own_prop(ctx, &host, "symbolAsyncDispose", async_dispose)?;
    }
    // Genuine `vael:results` bridge for `try*`: returns the results module
    // when compiled in, else undefined (the facade's frozen fallback then
    // applies). Resolving lazily keeps feature isolation intact.
    define_own_prop(
        ctx,
        &host,
        "getResultsModule",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| -> Result<Value<'js>> {
            let resolved = super::vael::resolve_builtin(&ctx, "vael:results")?;
            Ok(resolved.unwrap_or_else(|| Value::new_undefined(ctx.clone())))
        })?,
    )?;
    freeze_native(ctx, &host)?;
    let object: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// The native QuickJS module served for `vael:keepass`.
pub(super) struct KeepassModule;

impl ModuleDef for KeepassModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}
