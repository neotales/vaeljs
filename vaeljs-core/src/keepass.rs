//! V8/`deno_core` host ops for `vael:keepass`.
//!
//! The document model, credential assembly, limits, redacted snapshots, and
//! byte `open`/`save` live in [`vaeljs_std::keepass`]. This module parses V8
//! arguments strictly (plain objects, no getters, no proxies, no symbol keys),
//! keeps one handle table per isolate, offloads `open`/`save` to the blocking
//! worker pool, and implements the native file helpers.
//!
//! Snapshots are returned as JSON strings produced by
//! [`vaeljs_std::keepass::json`]. That keeps the redaction surface in one
//! place and lets both engine bindings share it. Binary results (`save`,
//! `revealAttachment`) are returned as `Uint8Array` values.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use deno_core::{ExternalOpsTracker, JsRuntime, OpState, V8CrossThreadTaskSpawner, op2, v8};
use vaeljs_std::keepass::json;
use vaeljs_std::keepass::{
    self, CredentialInput, DeleteMode, DeleteOptions, EntryInput, EntryPatch, FieldInput,
    GroupInput, HandleEntry, KeePassError, KeePassErrorCode, KeePassLimits, KeePassLimitsProfile,
    Limits, ListOptions, MAX_KEY_FILE_BYTES, MAX_PATH_BYTES, MAX_SECRET_BYTES, MergeStrategyOption,
    OtpAlgorithmOption, OtpDigitsOption, OtpEncoderOption, PathComparison, PendingSource,
    SaveOptions, SavePreset, SecretInput, TotpParams, Vault,
};

use vaeljs_std::keepass::{HotpParams, build_credentials};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Maximum live decrypted vault handles retained per isolate.
const MAX_OPEN_DATABASES: usize = 256;
/// Maximum saves in flight for one database handle. Serialized: a second
/// save (async or sync) on the same handle is rejected with
/// `VAEL_KEEPASS_INVALID` until the first completes.
const MAX_INFLIGHT_SAVES: usize = 1;
/// Aggregate in-memory pending-source bytes retained across all pending
/// handles, so 256 pending handles cannot pin gigabytes before any KDF.
const MAX_PENDING_SOURCE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
enum BindingError {
    Type(String),
    Keepass(KeePassError),
    Internal,
}

impl From<KeePassError> for BindingError {
    fn from(error: KeePassError) -> Self {
        Self::Keepass(error)
    }
}

fn type_error(message: impl Into<String>) -> BindingError {
    BindingError::Type(message.into())
}

fn internal<E>(_error: E) -> BindingError {
    BindingError::Internal
}

/// Host-file vault backends (`openFile`, `save`/`saveAs`, key-file
/// paths) are not permission-mediated: in checked mode — including
/// when no permission state was installed — they fail closed with
/// `VAEL_PERMISSION_DENIED`. In-memory byte operations remain allowed.
fn keepass_host_file_denied(state: &OpState) -> bool {
    !matches!(
        state.try_borrow::<crate::perm_state::PermissionRuntimeState>(),
        Some(perm) if perm.is_unrestricted_fast_path()
    )
}

fn permission_denied_error() -> BindingError {
    BindingError::Keepass(KeePassError::permission_denied())
}

fn encode_error(error: &BindingError) -> String {
    match error {
        BindingError::Type(message) => json::type_error(message),
        BindingError::Keepass(error) => json::error(error),
        BindingError::Internal => json::error(&KeePassError::internal()),
    }
}

const MAX_PENDING_KEEPASS_JOBS: usize = 64;
const MAX_PENDING_KEEPASS_BYTES: usize = 80 * 1024 * 1024;

#[derive(Default)]
struct KeepassState {
    next: u64,
    handles: BTreeMap<u64, Arc<Mutex<Option<HandleEntry>>>>,
    inflight_saves: BTreeMap<u64, Arc<AtomicUsize>>,
    closed_flags: BTreeMap<u64, Arc<AtomicBool>>,
    write_gates: BTreeMap<u64, Arc<Mutex<()>>>,
    pending_jobs: usize,
    pending_bytes: usize,
    reserved_opens: usize,
    pending_source_bytes: usize,
}

impl KeepassState {
    fn insert(&mut self, entry: HandleEntry) -> Result<u64, BindingError> {
        if self.handles.len() + self.reserved_opens >= MAX_OPEN_DATABASES {
            return Err(BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        self.insert_reserved(entry)
    }

    /// Insert an entry whose slot was already counted in `reserved_opens`.
    fn insert_reserved(&mut self, entry: HandleEntry) -> Result<u64, BindingError> {
        if self.handles.len() >= MAX_OPEN_DATABASES {
            return Err(BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        let pending_bytes = entry.pending_source_bytes();
        if self.pending_source_bytes.saturating_add(pending_bytes) > MAX_PENDING_SOURCE_BYTES {
            return Err(BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Limit,
                "too many pending KDBX source bytes",
            )));
        }
        let id = self.next.checked_add(1).ok_or(BindingError::Internal)?;
        self.next = id;
        self.handles.insert(id, Arc::new(Mutex::new(Some(entry))));
        self.inflight_saves
            .insert(id, Arc::new(AtomicUsize::new(0)));
        self.closed_flags
            .insert(id, Arc::new(AtomicBool::new(false)));
        self.write_gates.insert(id, Arc::new(Mutex::new(())));
        self.pending_source_bytes = self.pending_source_bytes.saturating_add(pending_bytes);
        Ok(id)
    }

    fn reserve_open(&mut self) -> Result<(), BindingError> {
        if self.handles.len() + self.reserved_opens >= MAX_OPEN_DATABASES {
            return Err(BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Limit,
                "too many open KDBX databases",
            )));
        }
        self.reserved_opens += 1;
        Ok(())
    }

    fn release_open_reservation(&mut self) {
        self.reserved_opens = self.reserved_opens.saturating_sub(1);
    }

    fn reserve_job(&mut self, bytes: usize) -> Result<(), BindingError> {
        if self.pending_jobs >= MAX_PENDING_KEEPASS_JOBS
            || self.pending_bytes.saturating_add(bytes) > MAX_PENDING_KEEPASS_BYTES
        {
            return Err(BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Limit,
                "too many pending KDBX jobs",
            )));
        }
        self.pending_jobs += 1;
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        Ok(())
    }

    fn release_job(&mut self, bytes: usize) {
        self.pending_jobs = self.pending_jobs.saturating_sub(1);
        self.pending_bytes = self.pending_bytes.saturating_sub(bytes);
    }

    fn get(&self, id: u64) -> Option<Arc<Mutex<Option<HandleEntry>>>> {
        self.handles.get(&id).cloned()
    }

    fn remove(&mut self, id: u64) -> Option<Arc<Mutex<Option<HandleEntry>>>> {
        self.inflight_saves.remove(&id);
        // Signal cancellation before the entry is dropped: async workers
        // check this flag before writing to disk and again at completion.
        if let Some(flag) = self.closed_flags.remove(&id) {
            flag.store(true, Ordering::Release);
        }
        self.write_gates.remove(&id);
        self.handles.remove(&id)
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
}

/// Decrements the per-handle async-save counter when the worker finishes.
struct SaveInflightGuard {
    counter: Arc<AtomicUsize>,
}

impl SaveInflightGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> Result<Self, BindingError> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_INFLIGHT_SAVES).then_some(current + 1)
            })
            .map_err(|_| {
                BindingError::Keepass(KeePassError::new(
                    KeePassErrorCode::Invalid,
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

/// RAII hold on `KeepassState::reserved_opens`.
///
/// Dropped on every byte-conversion, credential, and spawn failure path.
/// [`OpenSlotReservation::commit`] inserts the vault and clears the reservation
/// under the same lock, so `Drop` does not decrement twice.
struct OpenSlotReservation {
    handles: Arc<Mutex<KeepassState>>,
    committed: bool,
}

impl OpenSlotReservation {
    fn try_reserve(handles: Arc<Mutex<KeepassState>>) -> Result<Self, BindingError> {
        handles.lock().map_err(internal)?.reserve_open()?;
        Ok(Self {
            handles,
            committed: false,
        })
    }

    fn commit(&mut self, entry: HandleEntry) -> Result<u64, BindingError> {
        let mut table = self.handles.lock().map_err(internal)?;
        let id = table.insert_reserved(entry)?;
        table.release_open_reservation();
        self.committed = true;
        Ok(id)
    }
}

impl Drop for OpenSlotReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Ok(mut table) = self.handles.lock() {
            table.release_open_reservation();
        }
    }
}

/// Holds one async KeePass job slot until the worker finishes or setup fails.
///
/// Acquired before a vault snapshot is cloned so a rejected admission never
/// copies the document.
struct PendingJobGuard {
    handles: Option<Arc<Mutex<KeepassState>>>,
    bytes: usize,
}

impl PendingJobGuard {
    fn try_reserve(handles: Arc<Mutex<KeepassState>>, bytes: usize) -> Result<Self, BindingError> {
        handles.lock().map_err(internal)?.reserve_job(bytes)?;
        Ok(Self {
            handles: Some(handles),
            bytes,
        })
    }
}

impl Drop for PendingJobGuard {
    fn drop(&mut self) {
        let Some(handles) = self.handles.take() else {
            return;
        };
        if let Ok(mut table) = handles.lock() {
            table.release_job(self.bytes);
        }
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

#[derive(Clone)]
struct KeepassStateHandle(Arc<Mutex<KeepassState>>);

impl Default for KeepassStateHandle {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(KeepassState::default())))
    }
}

fn state_handle(
    state: &Rc<std::cell::RefCell<OpState>>,
) -> Result<Arc<Mutex<KeepassState>>, BindingError> {
    let borrowed = state.borrow();
    borrowed
        .try_borrow::<KeepassStateHandle>()
        .map(|handle| Arc::clone(&handle.0))
        .ok_or(BindingError::Internal)
}

fn entry_arc(
    handles: &Arc<Mutex<KeepassState>>,
    id: u64,
) -> Result<Arc<Mutex<Option<HandleEntry>>>, BindingError> {
    let table = handles.lock().map_err(internal)?;
    table
        .get(id)
        .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))
}

fn with_entry<T>(
    handles: &Arc<Mutex<KeepassState>>,
    id: u64,
    operation: impl FnOnce(&mut HandleEntry) -> Result<T, BindingError>,
) -> Result<T, BindingError> {
    let entry = entry_arc(handles, id)?;
    let mut guard = entry.lock().map_err(internal)?;
    let entry = guard
        .as_mut()
        .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?;
    operation(entry)
}

fn with_entry_ref<T>(
    handles: &Arc<Mutex<KeepassState>>,
    id: u64,
    operation: impl FnOnce(&HandleEntry) -> Result<T, BindingError>,
) -> Result<T, BindingError> {
    let entry = entry_arc(handles, id)?;
    let guard = entry.lock().map_err(internal)?;
    let entry = guard
        .as_ref()
        .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?;
    operation(entry)
}

fn with_vault<T>(
    handles: &Arc<Mutex<KeepassState>>,
    id: u64,
    operation: impl FnOnce(&mut Vault) -> Result<T, BindingError>,
) -> Result<T, BindingError> {
    with_entry(handles, id, |entry| {
        operation(entry.vault_mut().map_err(BindingError::from)?)
    })
}

fn with_vault_ref<T>(
    handles: &Arc<Mutex<KeepassState>>,
    id: u64,
    operation: impl FnOnce(&Vault) -> Result<T, BindingError>,
) -> Result<T, BindingError> {
    with_entry_ref(handles, id, |entry| {
        operation(entry.vault().map_err(BindingError::from)?)
    })
}

// ---------------------------------------------------------------------------
// V8 argument parsing
// ---------------------------------------------------------------------------

fn arg<'s>(
    scope: &v8::PinScope<'s, '_>,
    args: v8::Local<'s, v8::Array>,
    index: u32,
) -> Option<v8::Local<'s, v8::Value>> {
    args.get_index(scope, index)
}

fn undefined_value<'s>(scope: &v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    v8::undefined(scope).into()
}

fn args_length(value: v8::Local<'_, v8::Value>) -> Result<v8::Local<'_, v8::Array>, BindingError> {
    v8::Local::<v8::Array>::try_from(value).map_err(|_| type_error("arguments must be an array"))
}

fn string_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<String, BindingError> {
    string_value_limited(
        scope,
        value,
        message,
        1024 * 1024,
        "string exceeds the configured limit",
    )
}

fn string_value_limited<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
    limit: usize,
    limit_message: &'static str,
) -> Result<String, BindingError> {
    let Ok(text) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error(message));
    };
    if text.utf8_length(scope) > limit {
        return Err(BindingError::Keepass(KeePassError::new(
            KeePassErrorCode::Limit,
            limit_message,
        )));
    }
    // Wrap before NUL and length checks so a rejected secret string is wiped.
    let mut text = zeroize::Zeroizing::new(text.to_rust_string_lossy(scope));
    if text.len() > limit {
        return Err(BindingError::Keepass(KeePassError::new(
            KeePassErrorCode::Limit,
            limit_message,
        )));
    }
    if text.contains('\0') {
        return Err(type_error(message));
    }
    Ok(std::mem::take(&mut *text))
}

/// Copies an OTP URI into a zeroizing buffer before NUL or syntax checks.
fn otp_uri_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<zeroize::Zeroizing<String>, BindingError> {
    let Ok(text) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error(message));
    };
    if text.utf8_length(scope) > MAX_SECRET_BYTES {
        return Err(BindingError::Keepass(KeePassError::new(
            KeePassErrorCode::Limit,
            "string exceeds the configured limit",
        )));
    }
    let text = zeroize::Zeroizing::new(text.to_rust_string_lossy(scope));
    if text.len() > MAX_SECRET_BYTES {
        return Err(BindingError::Keepass(KeePassError::new(
            KeePassErrorCode::Limit,
            "string exceeds the configured limit",
        )));
    }
    if text.contains('\0') {
        return Err(type_error(message));
    }
    Ok(text)
}

fn optional_string<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<Option<String>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    string_value(scope, value, message).map(Some)
}

fn number_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<f64, BindingError> {
    if !value.is_number() {
        return Err(type_error(message));
    }
    value.number_value(scope).ok_or_else(|| type_error(message))
}

fn safe_integer<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<u64, BindingError> {
    let number = number_value(scope, value, message)?;
    if !number.is_finite()
        || number.trunc() != number
        || number < 0.0
        || number > MAX_SAFE_INTEGER_F64
    {
        return Err(type_error(message));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(number as u64)
}

fn optional_safe_integer<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<Option<u64>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    safe_integer(scope, value, message).map(Some)
}

fn boolean_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<bool, BindingError> {
    if !value.is_boolean() {
        return Err(type_error(message));
    }
    Ok(value.boolean_value(scope))
}

fn bytes_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<Vec<u8>, BindingError> {
    bytes_value_limited(scope, value, message, MAX_PENDING_KEEPASS_BYTES)
}

fn bytes_value_limited<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
    limit: usize,
) -> Result<Vec<u8>, BindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error(message));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(type_error("input is detached or out of bounds"));
    };
    if buffer.was_detached() {
        return Err(type_error("input is detached or out of bounds"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(type_error(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(type_error(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let length = view.byte_length();
    if length > limit {
        return Err(BindingError::Keepass(KeePassError::new(
            KeePassErrorCode::Limit,
            "KDBX input exceeds the configured limit",
        )));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| type_error("buffer allocation failed"))?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(type_error("input is detached or out of bounds"));
    }
    Ok(bytes)
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    message: &'static str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(type_error(message));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or_else(|| type_error(message)),
        Some(false) => Ok(None),
        None => Err(type_error(message)),
    }
}

fn own_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
    message: &'static str,
) -> Result<bool, BindingError> {
    let Some(value) = own_descriptor_field(scope, object, name, message)? else {
        return Err(type_error(message));
    };
    if !value.is_boolean() {
        return Err(type_error(message));
    }
    Ok(value.boolean_value(scope))
}

fn visit_plain_object_own<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    // Brand-based plain-object check: a prototype-laundered exotic object
    // (`Object.setPrototypeOf(new Date(), null)`) keeps its Date brand and
    // is rejected here, exactly as on Lite.
    if !crate::plain_object::is_plain_object_v8(scope, value) {
        return Err(type_error(message));
    }
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| type_error(message))?;
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(type_error(message));
    };
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(type_error(message));
        };
        if name_value.is_symbol() {
            return Err(type_error("options must not contain symbol properties"));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(type_error(message));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(type_error(message));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(type_error(message));
        };
        if !own_boolean(scope, descriptor, "enumerable", message)? {
            return Err(type_error(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get", message)?.is_some()
            || own_descriptor_field(scope, descriptor, "set", message)?.is_some()
        {
            return Err(type_error("options must not contain accessor properties"));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(type_error(message));
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value", message)? else {
            return Err(type_error(message));
        };
        on_field(scope, &key, field_value)?;
    }
    // End-of-validation brand probe: a prototype-laundered exotic
    // object whose constructor name reads "Object" (e.g.
    // `Object.setPrototypeOf("abc"[Symbol.iterator](), null)`) is
    // rejected here, exactly as on Lite. Safe to run the serializer
    // now: own-key allowlist and accessor checks above passed with
    // zero side effects.
    if !crate::plain_object::is_plain_object_post_validate_v8(scope, object) {
        return Err(type_error(message));
    }
    Ok(())
}

fn parse_limits_object<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<KeePassLimits, BindingError> {
    let mut limits = KeePassLimits::default();
    visit_plain_object_own(
        scope,
        value,
        "options.limits must be a plain object",
        |scope, key, field| {
            let message = "limits values must be non-negative safe integers";
            match key {
                "maxInputBytes" => {
                    limits.max_input_bytes = optional_safe_integer(scope, field, message)?
                }
                "maxHeaderBytes" => {
                    limits.max_header_bytes = optional_safe_integer(scope, field, message)?
                }
                "maxAesKdfRounds" => {
                    limits.max_aes_kdf_rounds = optional_safe_integer(scope, field, message)?;
                }
                "maxArgon2MemoryKib" => {
                    limits.max_argon2_memory_kib = optional_safe_integer(scope, field, message)?;
                }
                "maxArgon2Time" => {
                    limits.max_argon2_time = optional_safe_integer(scope, field, message)?
                }
                "maxArgon2Lanes" => {
                    limits.max_argon2_lanes = optional_safe_integer(scope, field, message)?;
                }
                "maxArgon2WorkKibPasses" => {
                    limits.max_argon2_work_kib_passes =
                        optional_safe_integer(scope, field, message)?;
                }
                "maxDecompressedBytes" => {
                    limits.max_decompressed_bytes = optional_safe_integer(scope, field, message)?;
                }
                "maxBlocks" => limits.max_blocks = optional_safe_integer(scope, field, message)?,
                "maxBlockBytes" => {
                    limits.max_block_bytes = optional_safe_integer(scope, field, message)?
                }
                "maxXmlChars" => {
                    limits.max_xml_chars = optional_safe_integer(scope, field, message)?
                }
                "maxXmlDepth" => {
                    limits.max_xml_depth = optional_safe_integer(scope, field, message)?
                }
                "maxBinaryBytes" => {
                    limits.max_binary_bytes = optional_safe_integer(scope, field, message)?;
                }
                "maxBinaryRecords" => {
                    limits.max_binary_records = optional_safe_integer(scope, field, message)?;
                }
                "maxEntries" => limits.max_entries = optional_safe_integer(scope, field, message)?,
                _ => return Err(type_error("unknown options.limits key")),
            }
            Ok(())
        },
    )?;
    Ok(limits)
}

fn parse_limits<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Limits, BindingError> {
    if value.is_undefined() {
        return Ok(Limits::standard());
    }
    let mut profile = KeePassLimitsProfile::Standard;
    let mut overrides = KeePassLimits::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, field| {
            match key {
                "profile" => {
                    let text = string_value(scope, field, "options.profile must be a string")?;
                    profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                        type_error("options.profile must be \"standard\" or \"trusted\"")
                    })?;
                }
                "limits" => overrides = parse_limits_object(scope, field)?,
                _ => return Err(type_error("unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(profile.limits().apply(&overrides)?)
}

fn parse_credentials<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_key_path: bool,
    host_file_denied: bool,
) -> Result<CredentialInput, BindingError> {
    let mut input = CredentialInput::default();
    let mut key_path: Option<String> = None;
    visit_plain_object_own(
        scope,
        value,
        "credentials must be a plain object",
        |scope, key, field| {
            match key {
                "password" => {
                    input.password = Some(string_value_limited(
                        scope,
                        field,
                        "credentials.password must be a string",
                        MAX_SECRET_BYTES,
                        "master password exceeds the configured limit",
                    )?);
                }
                "keyFile" => {
                    input.key_file = Some(zeroize::Zeroizing::new(bytes_value_limited(
                        scope,
                        field,
                        "credentials.keyFile must be a Uint8Array",
                        MAX_KEY_FILE_BYTES,
                    )?));
                }
                "keyFilePath" if host_file_denied => {
                    return Err(permission_denied_error());
                }
                "keyFilePath" if allow_key_path => {
                    key_path = Some(string_value(
                        scope,
                        field,
                        "credentials.keyFilePath must be a string",
                    )?);
                }
                "keyFilePath" => {
                    return Err(type_error(
                        "credentials.keyFilePath is accepted only by the file helpers",
                    ));
                }
                _ => return Err(type_error("unknown credentials key")),
            }
            Ok(())
        },
    )?;
    if key_path.is_some() && input.key_file.is_some() {
        return Err(type_error(
            "credentials.keyFile and credentials.keyFilePath are mutually exclusive",
        ));
    }
    if let Some(path) = key_path {
        input.key_file_path = Some(path);
    }
    // Resolve a key-file path into owned bytes exactly once, before the
    // input can be retained by a handle: later file changes cannot
    // substitute the key between open() and save().
    keepass::resolve_key_file_once(&mut input)?;
    Ok(input)
}

/// Parses optional save credentials: `undefined` means "use the retained
/// Rust credentials"; anything else must be a valid credentials object.
fn parse_optional_credentials<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_key_path: bool,
    host_file_denied: bool,
) -> Result<Option<CredentialInput>, BindingError> {
    if value.is_undefined() {
        Ok(None)
    } else {
        Ok(Some(parse_credentials(
            scope,
            value,
            allow_key_path,
            host_file_denied,
        )?))
    }
}

fn parse_comparison<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<PathComparison, BindingError> {
    if value.is_undefined() {
        return Ok(PathComparison::AsciiCaseInsensitive);
    }
    let mut comparison = PathComparison::AsciiCaseInsensitive;
    visit_plain_object_own(
        scope,
        value,
        "query must be a plain object",
        |scope, key, field| {
            match key {
                "comparison" => {
                    let text = string_value(scope, field, "query.comparison must be a string")?;
                    comparison = match text.as_str() {
                        "ascii-case-insensitive" => PathComparison::AsciiCaseInsensitive,
                        "ordinal" => PathComparison::Ordinal,
                        _ => {
                            return Err(type_error(
                                "query.comparison must be \"ascii-case-insensitive\" or \"ordinal\"",
                            ));
                        }
                    };
                }
                _ => return Err(type_error("unknown query key")),
            }
            Ok(())
        },
    )?;
    Ok(comparison)
}

fn parse_list_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<ListOptions, BindingError> {
    if value.is_undefined() {
        return Ok(ListOptions {
            group: None,
            recursive: true,
        });
    }
    let mut options = ListOptions {
        group: None,
        recursive: true,
    };
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, field| {
            match key {
                "group" => {
                    let text = string_value(scope, field, "options.group must be a string")?;
                    options.group =
                        Some(keepass::parse_uuid(&text).map_err(BindingError::Keepass)?);
                }
                "recursive" => {
                    options.recursive =
                        boolean_value(scope, field, "options.recursive must be a boolean")?;
                }
                _ => return Err(type_error("unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_delete_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<DeleteOptions, BindingError> {
    if value.is_undefined() {
        return Ok(DeleteOptions::default());
    }
    let mut options = DeleteOptions::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, field| {
            match key {
                "mode" => {
                    let text = string_value(scope, field, "options.mode must be a string")?;
                    options.mode = Some(match text.as_str() {
                        "recycle" => DeleteMode::Recycle,
                        "purge" => DeleteMode::Purge,
                        _ => {
                            return Err(type_error(
                                "options.mode must be \"recycle\" or \"purge\"",
                            ));
                        }
                    });
                }
                _ => return Err(type_error("unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_group_input<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<GroupInput, BindingError> {
    let mut input = GroupInput::default();
    visit_plain_object_own(
        scope,
        value,
        "input must be a plain object",
        |scope, key, field| {
            match key {
                "name" => input.name = string_value(scope, field, "input.name must be a string")?,
                "notes" => {
                    input.notes = Some(string_value(scope, field, "input.notes must be a string")?);
                }
                "tags" => input.tags = Some(parse_string_array(scope, field, "input.tags")?),
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(safe_integer(scope, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error("input.iconId must be a u32"))?,
                    );
                }
                _ => return Err(type_error("unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_string_array<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<Vec<String>, BindingError> {
    let array = v8::Local::<v8::Array>::try_from(value).map_err(|_| type_error(message))?;
    let mut out = Vec::with_capacity(array.length() as usize);
    for index in 0..array.length() {
        let Some(item) = array.get_index(scope, index) else {
            return Err(type_error(message));
        };
        out.push(string_value(scope, item, message)?);
    }
    Ok(out)
}

fn parse_field_inputs<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Vec<FieldInput>, BindingError> {
    let array = v8::Local::<v8::Array>::try_from(value)
        .map_err(|_| type_error("input.fields must be an array"))?;
    let mut fields = Vec::with_capacity(array.length() as usize);
    for index in 0..array.length() {
        let Some(item) = array.get_index(scope, index) else {
            return Err(type_error("input.fields must be an array"));
        };
        let mut field = FieldInput {
            key: String::new(),
            value: String::new(),
            protected: false,
        };
        visit_plain_object_own(
            scope,
            item,
            "input.fields entries must be plain objects",
            |scope, key, value| {
                match key {
                    "key" => field.key = string_value(scope, value, "field.key must be a string")?,
                    "value" => {
                        field.value = string_value(scope, value, "field.value must be a string")?
                    }
                    "protected" => {
                        field.protected =
                            boolean_value(scope, value, "field.protected must be a boolean")?;
                    }
                    _ => return Err(type_error("unknown field key")),
                }
                Ok(())
            },
        )?;
        fields.push(field);
    }
    Ok(fields)
}

fn parse_expires<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    message: &'static str,
) -> Result<Option<f64>, BindingError> {
    if value.is_null() {
        return Ok(None);
    }
    let number = number_value(scope, value, message)?;
    if !number.is_finite() {
        return Err(type_error(message));
    }
    Ok(Some(number))
}

fn parse_entry_input<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<EntryInput, BindingError> {
    let mut input = EntryInput::default();
    visit_plain_object_own(
        scope,
        value,
        "input must be a plain object",
        |scope, key, field| {
            match key {
                "title" => {
                    input.title = string_value(scope, field, "input.title must be a string")?
                }
                "username" => {
                    input.username =
                        optional_string(scope, field, "input.username must be a string")?
                }
                "password" => {
                    input.password =
                        optional_string(scope, field, "input.password must be a string")?
                }
                "url" => input.url = optional_string(scope, field, "input.url must be a string")?,
                "notes" => {
                    input.notes = optional_string(scope, field, "input.notes must be a string")?
                }
                "tags" => {
                    input.tags = Some(parse_string_array(
                        scope,
                        field,
                        "input.tags must be an array of strings",
                    )?)
                }
                "iconId" => {
                    input.icon_id = Some(
                        u32::try_from(safe_integer(scope, field, "input.iconId must be a u32")?)
                            .map_err(|_| type_error("input.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    input.expires = Some(parse_expires(
                        scope,
                        field,
                        "input.expires must be a number or null",
                    )?)
                }
                "fields" => input.fields = parse_field_inputs(scope, field)?,
                _ => return Err(type_error("unknown input key")),
            }
            Ok(())
        },
    )?;
    Ok(input)
}

fn parse_entry_patch<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<EntryPatch, BindingError> {
    let mut patch = EntryPatch::default();
    visit_plain_object_own(
        scope,
        value,
        "patch must be a plain object",
        |scope, key, field| {
            match key {
                "title" => {
                    patch.title = optional_string(scope, field, "patch.title must be a string")?
                }
                "username" => {
                    patch.username =
                        optional_string(scope, field, "patch.username must be a string")?
                }
                "password" => {
                    patch.password =
                        optional_string(scope, field, "patch.password must be a string")?
                }
                "url" => patch.url = optional_string(scope, field, "patch.url must be a string")?,
                "notes" => {
                    patch.notes = optional_string(scope, field, "patch.notes must be a string")?
                }
                "tags" => {
                    patch.tags = Some(parse_string_array(
                        scope,
                        field,
                        "patch.tags must be an array of strings",
                    )?)
                }
                "iconId" => {
                    patch.icon_id = Some(
                        u32::try_from(safe_integer(scope, field, "patch.iconId must be a u32")?)
                            .map_err(|_| type_error("patch.iconId must be a u32"))?,
                    );
                }
                "expires" => {
                    patch.expires = Some(parse_expires(
                        scope,
                        field,
                        "patch.expires must be a number or null",
                    )?)
                }
                _ => return Err(type_error("unknown patch key")),
            }
            Ok(())
        },
    )?;
    Ok(patch)
}

fn parse_save_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<SaveOptions, BindingError> {
    if value.is_undefined() {
        return Ok(SaveOptions::default());
    }
    let mut options = SaveOptions::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, field| {
            match key {
                "preset" => {
                    let text = string_value(scope, field, "options.preset must be a string")?;
                    options.preset = match text.as_str() {
                        "preserve" => SavePreset::Preserve,
                        "recommended" => SavePreset::Recommended,
                        "compatible" => SavePreset::Compatible,
                        "kdbx3" => SavePreset::Kdbx3,
                        _ => {
                            return Err(type_error(
                                "options.preset must be preserve, recommended, compatible, or kdbx3",
                            ));
                        }
                    };
                }
                "cipher" => {
                    let text = string_value(scope, field, "options.cipher must be a string")?;
                    options.overrides.cipher = Some(match text.as_str() {
                        "aes" => keepass::CrateOuterCipher::Aes,
                        "chacha20" => keepass::CrateOuterCipher::ChaCha20,
                        _ => {
                            return Err(type_error(
                                "options.cipher must be \"aes\" or \"chacha20\"",
                            ));
                        }
                    });
                }
                "kdf" => {
                    let text = string_value(scope, field, "options.kdf must be a string")?;
                    options.overrides.kdf = Some(match text.as_str() {
                        "argon2id" => keepass::CrateKdf::Argon2id,
                        "argon2d" => keepass::CrateKdf::Argon2d,
                        "aes" => keepass::CrateKdf::Aes,
                        _ => {
                            return Err(type_error(
                                "options.kdf must be argon2id, argon2d, or aes",
                            ));
                        }
                    });
                }
                "compression" => {
                    let text = string_value(scope, field, "options.compression must be a string")?;
                    options.overrides.compression = Some(match text.as_str() {
                        "gzip" => keepass::CrateCompression::GZip,
                        "none" => keepass::CrateCompression::None,
                        _ => {
                            return Err(type_error(
                                "options.compression must be \"gzip\" or \"none\"",
                            ));
                        }
                    });
                }
                "argon2MemoryKib" => {
                    options.overrides.argon2_memory_kib = Some(
                        u32::try_from(safe_integer(
                            scope,
                            field,
                            "options.argon2MemoryKib must be a u32",
                        )?)
                        .map_err(|_| type_error("options.argon2MemoryKib must be a u32"))?,
                    );
                }
                "argon2Time" => {
                    options.overrides.argon2_time = Some(
                        u32::try_from(safe_integer(
                            scope,
                            field,
                            "options.argon2Time must be a u32",
                        )?)
                        .map_err(|_| type_error("options.argon2Time must be a u32"))?,
                    );
                }
                "argon2Lanes" => {
                    options.overrides.argon2_lanes = Some(
                        u32::try_from(safe_integer(
                            scope,
                            field,
                            "options.argon2Lanes must be a u32",
                        )?)
                        .map_err(|_| type_error("options.argon2Lanes must be a u32"))?,
                    );
                }
                "aesKdfRounds" => {
                    options.overrides.aes_kdf_rounds = optional_safe_integer(
                        scope,
                        field,
                        "options.aesKdfRounds must be a safe integer",
                    )?;
                }
                _ => return Err(type_error("unknown option key")),
            }
            Ok(())
        },
    )?;
    Ok(options)
}

fn parse_otp_algorithm<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<OtpAlgorithmOption, BindingError> {
    if value.is_undefined() {
        return Ok(OtpAlgorithmOption::Sha1);
    }
    let text = string_value(scope, value, "secret algorithm must be a string")?;
    Ok(match text.as_str() {
        "SHA1" => OtpAlgorithmOption::Sha1,
        "SHA256" => OtpAlgorithmOption::Sha256,
        "SHA512" => OtpAlgorithmOption::Sha512,
        _ => return Err(type_error("algorithm must be SHA1, SHA256, or SHA512")),
    })
}

fn parse_otp_digits<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<OtpDigitsOption, BindingError> {
    if value.is_undefined() {
        return Ok(OtpDigitsOption::Six);
    }
    let digits = safe_integer(scope, value, "digits must be 5, 6, or 8")?;
    OtpDigitsOption::from_count(u8::try_from(digits).unwrap_or(0))
        .ok_or_else(|| type_error("digits must be 5, 6, or 8"))
}

fn parse_otp_encoder<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<OtpEncoderOption, BindingError> {
    if value.is_undefined() {
        return Ok(OtpEncoderOption::Standard);
    }
    let text = string_value(scope, value, "encoder must be a string")?;
    match text.as_str() {
        "standard" => Ok(OtpEncoderOption::Standard),
        "steam" => Ok(OtpEncoderOption::Steam),
        _ => Err(type_error("encoder must be \"standard\" or \"steam\"")),
    }
}

fn parse_secret<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<SecretInput, BindingError> {
    if value.is_string() {
        Ok(SecretInput::Base32(string_value(
            scope,
            value,
            "secret must be a string or Uint8Array",
        )?))
    } else if value.is_object() && !value.is_array() {
        if v8::Local::<v8::Uint8Array>::try_from(value).is_ok() {
            Ok(SecretInput::Bytes(bytes_value(
                scope,
                value,
                "secret must be a string or Uint8Array",
            )?))
        } else {
            Err(type_error("secret must be a string or Uint8Array"))
        }
    } else {
        Err(type_error("secret must be a string or Uint8Array"))
    }
}

struct ParsedTotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    period: u64,
    encoder: OtpEncoderOption,
}

fn parse_totp<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<ParsedTotp, BindingError> {
    let mut parsed = ParsedTotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        period: 30,
        encoder: OtpEncoderOption::Standard,
    };
    let mut seen_secret = false;
    visit_plain_object_own(
        scope,
        value,
        "params must be a plain object",
        |scope, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(scope, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(scope, field)?,
                "digits" => parsed.digits = parse_otp_digits(scope, field)?,
                "period" => {
                    parsed.period =
                        safe_integer(scope, field, "period must be a positive integer")?;
                }
                "encoder" => parsed.encoder = parse_otp_encoder(scope, field)?,
                _ => return Err(type_error("unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error("params.secret is required"));
    }
    Ok(parsed)
}

struct ParsedHotp {
    secret: SecretInput,
    algorithm: OtpAlgorithmOption,
    digits: OtpDigitsOption,
    counter: u64,
}

fn parse_hotp<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<ParsedHotp, BindingError> {
    let mut parsed = ParsedHotp {
        secret: SecretInput::Base32(String::new()),
        algorithm: OtpAlgorithmOption::Sha1,
        digits: OtpDigitsOption::Six,
        counter: 0,
    };
    let mut seen_secret = false;
    let mut seen_counter = false;
    visit_plain_object_own(
        scope,
        value,
        "params must be a plain object",
        |scope, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(scope, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(scope, field)?,
                "digits" => parsed.digits = parse_otp_digits(scope, field)?,
                "counter" => {
                    parsed.counter = safe_integer(scope, field, "counter must be a safe integer")?;
                    seen_counter = true;
                }
                _ => return Err(type_error("unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error("params.secret is required"));
    }
    if !seen_counter {
        return Err(type_error("params.counter is required"));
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

fn hotp_params(parsed: &ParsedHotp) -> HotpParams {
    HotpParams {
        secret: parsed.secret.clone(),
        algorithm: parsed.algorithm,
        digits: parsed.digits,
        counter: parsed.counter,
    }
}

// ---------------------------------------------------------------------------
// Result helpers
// ---------------------------------------------------------------------------

fn handle_arg<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<u64, BindingError> {
    safe_integer(scope, value, "handle must be a safe integer")
}

fn encode_find(value: Option<keepass::FindResult>) -> String {
    match value {
        Some(keepass::FindResult::Entry(entry)) => json::ok_entry_info(&entry),
        Some(keepass::FindResult::Group(group)) => json::ok_group_info(&group),
        None => json::ok("null"),
    }
}

fn close_handle(handles: &Arc<Mutex<KeepassState>>, id: u64) -> Result<(), BindingError> {
    // `remove` sets the per-handle closed flag first, so any in-flight
    // async worker observes cancellation before its next write check.
    // Then synchronize with any in-flight disk write through the
    // per-handle write gate: `close()` must not return while a write is
    // in progress, and no write may start after it returns (a worker
    // that acquires the gate later observes `closed` while holding it
    // and writes nothing).
    let write_gate = {
        let table = handles.lock().map_err(internal)?;
        table.write_gate(id)
    };
    let entry = {
        let mut table = handles.lock().map_err(internal)?;
        table.remove(id)
    };
    if let Some(gate) = write_gate {
        let _held = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    if let Some(entry) = entry {
        let taken = {
            let mut guard = entry.lock().map_err(internal)?;
            guard.take()
        };
        if let Some(entry) = taken {
            let pending_bytes = entry.pending_source_bytes();
            // Dropping the HandleEntry zeroizes the vault, the retained
            // CredentialInput, and any pending input bytes.
            drop(entry);
            if pending_bytes > 0 {
                let mut table = handles.lock().map_err(internal)?;
                table.subtract_pending_source(pending_bytes);
            }
        }
    }
    Ok(())
}

/// Opens a pending entry in place (synchronous `openSync` on a handle).
///
/// Returns the pending-source bytes freed by installing the vault, for
/// aggregate-cap accounting by the caller.
fn open_pending_sync(entry: &mut HandleEntry) -> Result<usize, BindingError> {
    let _open_guard = entry.try_begin_open()?;
    let (source, limits, input) = entry.pending_open_inputs()?;
    let mut credentials = build_credentials(&input)?;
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

/// Synchronous save to the bound file (`saveSync`) or to an explicit path
/// (`saveAsSync`): serialize, write atomically, then install explicit
/// credentials / rebind the path only on success.
fn save_sync_to_file(
    entry: &mut HandleEntry,
    explicit: Option<CredentialInput>,
    options: &SaveOptions,
    target: Option<String>,
) -> Result<(), BindingError> {
    // Pending takes precedence, then the bound-path error, then credentials:
    // an unbound (but open) database reports its bound path, not its
    // (possibly also missing) credentials.
    entry.vault()?;
    let path = match target {
        Some(path) => path,
        None => entry.bound_path().map(str::to_owned).ok_or_else(|| {
            BindingError::Keepass(KeePassError::new(
                KeePassErrorCode::Invalid,
                "database has no bound file path; use saveAs() or toBytes()",
            ))
        })?,
    };
    let effective = entry.effective_credentials(explicit.as_ref())?;
    let mut credentials = build_credentials(&effective)?;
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

/// Takes the per-handle single-save permit for a synchronous save. The
/// same counter guards async saves, so a sync save overlapping an async
/// one (or vice versa) fails fast with `VAEL_KEEPASS_INVALID`.
fn acquire_save_permit(
    handles: &Arc<Mutex<KeepassState>>,
    handle: u64,
) -> Result<SaveInflightGuard, BindingError> {
    let inflight = {
        let table = handles.lock().map_err(internal)?;
        table
            .inflight_saves(handle)
            .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?
    };
    SaveInflightGuard::try_acquire(&inflight)
}

fn method_result(
    scope: &mut v8::PinScope<'_, '_>,
    handles: &Arc<Mutex<KeepassState>>,
    handle: u64,
    method: &str,
    args: v8::Local<'_, v8::Value>,
    host_file_denied: bool,
) -> Result<String, BindingError> {
    let array = args_length(args)?;
    let length = array.length();
    match method {
        "entryCount" => with_vault_ref(handles, handle, |vault| {
            let mut entries = 0usize;
            vault.db.walk(|_| {}, |_| entries += 1);
            Ok(json::ok(&entries.to_string()))
        }),
        "close" => {
            close_handle(handles, handle)?;
            Ok(json::ok_unit())
        }
        "isOpened" => with_entry_ref(handles, handle, |entry| {
            Ok(json::ok_bool(entry.is_opened()))
        }),
        "openPending" => {
            if length != 0 {
                return Err(type_error("openPending takes no arguments"));
            }
            if host_file_denied
                && with_entry_ref(handles, handle, |entry| Ok(entry.pending_is_file()))?
            {
                return Err(permission_denied_error());
            }
            let freed = with_entry(handles, handle, open_pending_sync)?;
            if freed > 0 {
                handles
                    .lock()
                    .map_err(internal)?
                    .subtract_pending_source(freed);
            }
            Ok(json::ok_unit())
        }
        "saveBoundSync" => {
            if !(0..=2).contains(&length) {
                return Err(type_error("saveBoundSync takes zero to two arguments"));
            }
            if host_file_denied {
                return Err(permission_denied_error());
            }
            let explicit = parse_optional_credentials(
                scope,
                arg(scope, array, 0).unwrap_or_else(|| undefined_value(scope)),
                true,
                host_file_denied,
            )?;
            let options = parse_save_options(
                scope,
                arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope)),
            )?;
            let _save_permit = acquire_save_permit(handles, handle)?;
            with_entry(handles, handle, |entry| {
                save_sync_to_file(entry, explicit, &options, None)?;
                Ok(json::ok_unit())
            })
        }
        "saveAsSync" => {
            if !(1..=3).contains(&length) {
                return Err(type_error("saveAsSync takes one to three arguments"));
            }
            if host_file_denied {
                return Err(permission_denied_error());
            }
            let path = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "path must be a string",
            )?;
            let explicit = parse_optional_credentials(
                scope,
                arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope)),
                true,
                host_file_denied,
            )?;
            let options = parse_save_options(
                scope,
                arg(scope, array, 2).unwrap_or_else(|| undefined_value(scope)),
            )?;
            let _save_permit = acquire_save_permit(handles, handle)?;
            with_entry(handles, handle, |entry| {
                save_sync_to_file(entry, explicit, &options, Some(path.clone()))?;
                Ok(json::ok_unit())
            })
        }
        "meta" => with_vault_ref(handles, handle, |vault| {
            Ok(json::ok(&json::database_meta(&vault.meta())))
        }),
        "rootGroup" => with_vault_ref(handles, handle, |vault| {
            Ok(json::ok_group_info(&vault.root_group()))
        }),
        "findEntryByPath" => with_vault_ref(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("findEntryByPath takes one or two arguments"));
            }
            let path = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "path must be a string",
            )?;
            let query = arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope));
            let comparison = parse_comparison(scope, query)?;
            let entry = vault.find_entry_by_path(&path, comparison)?;
            Ok(match entry {
                Some(entry) => json::ok_entry_info(&entry),
                None => json::ok("null"),
            })
        }),
        "findGroupByPath" => with_vault_ref(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("findGroupByPath takes one or two arguments"));
            }
            let path = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "path must be a string",
            )?;
            let query = arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope));
            let comparison = parse_comparison(scope, query)?;
            let group = vault.find_group_by_path(&path, comparison)?;
            Ok(match group {
                Some(group) => json::ok_group_info(&group),
                None => json::ok("null"),
            })
        }),
        "findByUuid" => with_vault_ref(handles, handle, |vault| {
            if length != 1 {
                return Err(type_error("findByUuid takes one argument"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            Ok(encode_find(vault.find_by_uuid(&uuid)?))
        }),
        "listEntries" => with_vault_ref(handles, handle, |vault| {
            let options = parse_list_options(
                scope,
                arg(scope, array, 0).unwrap_or_else(|| undefined_value(scope)),
            )?;
            Ok(vault.list_entries_json(options)?)
        }),
        "listGroups" => with_vault_ref(handles, handle, |vault| {
            let options = parse_list_options(
                scope,
                arg(scope, array, 0).unwrap_or_else(|| undefined_value(scope)),
            )?;
            Ok(vault.list_groups_json(options)?)
        }),
        "search" => with_vault_ref(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("search takes one or two arguments"));
            }
            let query = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "query must be a string",
            )?;
            let comparison =
                if let Some(options) = arg(scope, array, 1).filter(|value| !value.is_undefined()) {
                    parse_comparison(scope, options)?
                } else {
                    PathComparison::AsciiCaseInsensitive
                };
            Ok(vault.search_json(&query, comparison)?)
        }),
        "createGroup" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("createGroup takes two arguments"));
            }
            let parent = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "parentUuid must be a string",
            )?;
            let input = parse_group_input(scope, arg(scope, array, 1).unwrap())?;
            Ok(json::ok_group_info(&vault.create_group(&parent, &input)?))
        }),
        "renameGroup" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("renameGroup takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let name = string_value(
                scope,
                arg(scope, array, 1).unwrap(),
                "name must be a string",
            )?;
            Ok(json::ok_group_info(&vault.rename_group(&uuid, &name)?))
        }),
        "createEntry" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("createEntry takes two arguments"));
            }
            let group = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "groupUuid must be a string",
            )?;
            let input = parse_entry_input(scope, arg(scope, array, 1).unwrap())?;
            Ok(json::ok_entry_info(&vault.create_entry(&group, &input)?))
        }),
        "updateEntry" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("updateEntry takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let patch = parse_entry_patch(scope, arg(scope, array, 1).unwrap())?;
            Ok(json::ok_entry_info(&vault.update_entry(&uuid, &patch)?))
        }),
        "setField" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("setField takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let field_value = arg(scope, array, 1).unwrap();
            let mut key = String::new();
            let mut value = String::new();
            let mut protected = false;
            let mut seen_key = false;
            let mut seen_value = false;
            visit_plain_object_own(
                scope,
                field_value,
                "field must be a plain object",
                |scope, name, item| {
                    match name {
                        "key" => {
                            key = string_value(scope, item, "field.key must be a string")?;
                            seen_key = true;
                        }
                        "value" => {
                            value = string_value(scope, item, "field.value must be a string")?;
                            seen_value = true;
                        }
                        "protected" => {
                            protected =
                                boolean_value(scope, item, "field.protected must be a boolean")?;
                        }
                        _ => return Err(type_error("unknown field key")),
                    }
                    Ok(())
                },
            )?;
            if !seen_key || !seen_value {
                return Err(type_error("field.key and field.value are required"));
            }
            vault.set_field(&uuid, &key, &value, protected)?;
            Ok(json::ok_unit())
        }),
        "removeField" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("removeField takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let key = string_value(scope, arg(scope, array, 1).unwrap(), "key must be a string")?;
            vault.remove_field(&uuid, &key)?;
            Ok(json::ok_unit())
        }),
        "setAttachment" => with_vault(handles, handle, |vault| {
            if !(3..=4).contains(&length) {
                return Err(type_error("setAttachment takes three or four arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let name = string_value(
                scope,
                arg(scope, array, 1).unwrap(),
                "name must be a string",
            )?;
            let data = bytes_value(
                scope,
                arg(scope, array, 2).unwrap(),
                "data must be a Uint8Array",
            )?;
            let protected = match arg(scope, array, 3) {
                Some(value) if !value.is_undefined() => {
                    let mut protected = true;
                    visit_plain_object_own(
                        scope,
                        value,
                        "options must be a plain object",
                        |scope, key, item| {
                            match key {
                                "protected" => {
                                    protected = boolean_value(
                                        scope,
                                        item,
                                        "options.protected must be a boolean",
                                    )?;
                                }
                                _ => return Err(type_error("unknown option key")),
                            }
                            Ok(())
                        },
                    )?;
                    protected
                }
                _ => true,
            };
            vault.set_attachment(&uuid, &name, data, protected)?;
            Ok(json::ok_unit())
        }),
        "removeAttachment" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("removeAttachment takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let name = string_value(
                scope,
                arg(scope, array, 1).unwrap(),
                "name must be a string",
            )?;
            vault.remove_attachment(&uuid, &name)?;
            Ok(json::ok_unit())
        }),
        "revealPassword" => with_vault_ref(handles, handle, |vault| {
            if length != 1 {
                return Err(type_error("revealPassword takes one argument"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let revealed = zeroize::Zeroizing::new(vault.reveal_password(&uuid)?);
            Ok(json::ok_string(&revealed))
        }),
        "revealField" => with_vault_ref(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("revealField takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let key = string_value(scope, arg(scope, array, 1).unwrap(), "key must be a string")?;
            let revealed = zeroize::Zeroizing::new(vault.reveal_field(&uuid, &key)?);
            Ok(json::ok_string(&revealed))
        }),
        "history" => with_vault_ref(handles, handle, |vault| {
            if length != 1 {
                return Err(type_error("history takes one argument"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            Ok(vault.history_json(&uuid)?)
        }),
        "restoreHistory" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("restoreHistory takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let index = usize::try_from(safe_integer(
                scope,
                arg(scope, array, 1).unwrap(),
                "index must be a safe integer",
            )?)
            .map_err(|_| type_error("index must be a safe integer"))?;
            Ok(json::ok_entry_info(&vault.restore_history(&uuid, index)?))
        }),
        "totp" => with_vault_ref(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("totp takes one or two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let timestamp = match arg(scope, array, 1) {
                Some(value) if !value.is_undefined() => {
                    safe_integer(scope, value, "timestamp must be a safe integer")?
                }
                _ => now_seconds(),
            };
            let code = zeroize::Zeroizing::new(vault.totp(&uuid, timestamp)?);
            Ok(json::ok_string(&code))
        }),
        "setOtp" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("setOtp takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let otp_uri =
                otp_uri_value(scope, arg(scope, array, 1).unwrap(), "uri must be a string")?;
            vault.set_otp(&uuid, otp_uri.as_str())?;
            Ok(json::ok_unit())
        }),
        "setOtpParams" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("setOtpParams takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            set_otp_params(scope, vault, &uuid, arg(scope, array, 1).unwrap())?;
            Ok(json::ok_unit())
        }),
        "clearOtp" => with_vault(handles, handle, |vault| {
            if length != 1 {
                return Err(type_error("clearOtp takes one argument"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            Ok(json::ok_bool(vault.clear_otp(&uuid)?))
        }),
        "move" => with_vault(handles, handle, |vault| {
            if length != 2 {
                return Err(type_error("move takes two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let parent = string_value(
                scope,
                arg(scope, array, 1).unwrap(),
                "newParentUuid must be a string",
            )?;
            vault.move_node(&uuid, &parent)?;
            Ok(json::ok_unit())
        }),
        "deleteEntry" => with_vault(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("deleteEntry takes one or two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let options = parse_delete_options(
                scope,
                arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope)),
            )?;
            vault.delete_entry(&uuid, options)?;
            Ok(json::ok_unit())
        }),
        "deleteGroup" => with_vault(handles, handle, |vault| {
            if !(1..=2).contains(&length) {
                return Err(type_error("deleteGroup takes one or two arguments"));
            }
            let uuid = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "uuid must be a string",
            )?;
            let options = parse_delete_options(
                scope,
                arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope)),
            )?;
            vault.delete_group(&uuid, options)?;
            Ok(json::ok_unit())
        }),
        "emptyRecycleBin" => with_vault(handles, handle, |vault| {
            Ok(json::ok(&vault.empty_recycle_bin()?.to_string()))
        }),
        "merge" => {
            if length != 2 {
                return Err(type_error("merge takes two arguments"));
            }
            let other = safe_integer(
                scope,
                arg(scope, array, 0).unwrap(),
                "other must be a Database",
            )?;
            let strategy = string_value(
                scope,
                arg(scope, array, 1).unwrap_or_else(|| undefined_value(scope)),
                "strategy must be a string",
            )?;
            let strategy = match strategy.as_str() {
                "keep-target" => MergeStrategyOption::KeepTarget,
                "prefer-source" => MergeStrategyOption::PreferSource,
                "newest" => MergeStrategyOption::Newest,
                _ => {
                    return Err(type_error(
                        "strategy must be keep-target, prefer-source, or newest",
                    ));
                }
            };
            if other == handle {
                return Ok(json::ok_unit());
            }
            let source = {
                let table = handles.lock().map_err(internal)?;
                table.get(other)
            };
            let Some(source) = source else {
                return Err(BindingError::Keepass(KeePassError::closed()));
            };
            // Clone the source document under its lock, then merge without
            // holding two vault locks across a fallible operation.
            let snapshot = {
                let guard = source.lock().map_err(internal)?;
                let entry = guard
                    .as_ref()
                    .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?;
                entry.vault()?.snapshot()
            };
            with_vault(handles, handle, |vault| {
                vault.merge(&snapshot, strategy)?;
                Ok(json::ok_unit())
            })
        }
        _ => Err(type_error("unknown KDBX method")),
    }
}

fn set_otp_params(
    scope: &mut v8::PinScope<'_, '_>,
    vault: &mut Vault,
    uuid: &str,
    value: v8::Local<'_, v8::Value>,
) -> Result<(), BindingError> {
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
    visit_plain_object_own(
        scope,
        value,
        "params must be a plain object",
        |scope, key, field| {
            match key {
                "secret" => {
                    parsed.secret = parse_secret(scope, field)?;
                    seen_secret = true;
                }
                "algorithm" => parsed.algorithm = parse_otp_algorithm(scope, field)?,
                "digits" => parsed.digits = parse_otp_digits(scope, field)?,
                "period" => {
                    parsed.period = safe_integer(scope, field, "period must be a positive integer")?
                }
                "encoder" => parsed.encoder = parse_otp_encoder(scope, field)?,
                "counter" => {
                    counter = Some(safe_integer(
                        scope,
                        field,
                        "counter must be a safe integer",
                    )?)
                }
                "account" => account = string_value(scope, field, "account must be a string")?,
                "issuer" => {
                    if field.is_null() {
                        issuer = None;
                    } else {
                        issuer = Some(string_value(scope, field, "issuer must be a string")?);
                    }
                }
                _ => return Err(type_error("unknown params key")),
            }
            Ok(())
        },
    )?;
    if !seen_secret {
        return Err(type_error("params.secret is required"));
    }
    let secret = zeroize::Zeroizing::new(match &parsed.secret {
        SecretInput::Base32(text) => text.clone(),
        SecretInput::Bytes(bytes) => keepass::encode_base32(bytes),
    });
    let kind = if counter.is_some() {
        keepass::CrateOtpKind::Hotp
    } else {
        keepass::CrateOtpKind::Totp
    };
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
    vault.set_otp_params(uuid, params)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Module-level call dispatch
// ---------------------------------------------------------------------------

fn module_call(
    scope: &mut v8::PinScope<'_, '_>,
    handles: &Arc<Mutex<KeepassState>>,
    method: &str,
    args: v8::Local<'_, v8::Value>,
    host_file_denied: bool,
) -> Result<String, BindingError> {
    let array = args_length(args)?;
    let length = array.length();
    match method {
        "create" => {
            if length > 1 {
                return Err(type_error("create takes zero or one argument"));
            }
            let mut limits = Limits::standard();
            let mut name = None;
            let mut description = None;
            if let Some(value) = arg(scope, array, 0).filter(|value| !value.is_undefined()) {
                let mut profile = KeePassLimitsProfile::Standard;
                let mut overrides = KeePassLimits::default();
                visit_plain_object_own(
                    scope,
                    value,
                    "options must be a plain object",
                    |scope, key, field| {
                        match key {
                            "profile" => {
                                let text =
                                    string_value(scope, field, "options.profile must be a string")?;
                                profile = KeePassLimitsProfile::parse(&text).ok_or_else(|| {
                                    type_error(
                                        "options.profile must be \"standard\" or \"trusted\"",
                                    )
                                })?;
                            }
                            "limits" => overrides = parse_limits_object(scope, field)?,
                            "name" => {
                                name = Some(string_value(
                                    scope,
                                    field,
                                    "options.name must be a string",
                                )?)
                            }
                            "description" => {
                                description = Some(string_value(
                                    scope,
                                    field,
                                    "options.description must be a string",
                                )?);
                            }
                            _ => return Err(type_error("unknown option key")),
                        }
                        Ok(())
                    },
                )?;
                limits = profile.limits().apply(&overrides)?;
            }
            let vault = Vault::create(limits, name, description)?;
            let id = {
                let mut table = handles.lock().map_err(internal)?;
                table.insert(HandleEntry::opened(vault, None, None))?
            };
            Ok(json::ok(&id.to_string()))
        }
        "createPending" => {
            if !(3..=4).contains(&length) {
                return Err(type_error(
                    "createPending takes a source kind, source, credentials, and optional options",
                ));
            }
            let kind = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "source kind must be a string",
            )?;
            let limits = parse_limits(
                scope,
                arg(scope, array, 3).unwrap_or_else(|| undefined_value(scope)),
            )?;
            let entry = match kind.as_str() {
                "file" => {
                    let path = string_value(
                        scope,
                        arg(scope, array, 1).unwrap(),
                        "path must be a string",
                    )?;
                    if path.is_empty() || path.contains('\0') || path.len() > MAX_PATH_BYTES {
                        return Err(BindingError::Keepass(KeePassError::new(
                            KeePassErrorCode::Invalid,
                            "invalid KDBX path",
                        )));
                    }
                    if host_file_denied {
                        return Err(permission_denied_error());
                    }
                    let input = parse_credentials(
                        scope,
                        arg(scope, array, 2).unwrap(),
                        true,
                        host_file_denied,
                    )?;
                    // Eager credential validation; the built value is dropped
                    // (and zeroized) here — the retained CredentialInput is
                    // rebuilt at open/save time.
                    drop(build_credentials(&input)?);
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
                    let bytes = bytes_value_limited(
                        scope,
                        arg(scope, array, 1).unwrap(),
                        "bytes must be a Uint8Array",
                        vault_limit,
                    )?;
                    let input = parse_credentials(
                        scope,
                        arg(scope, array, 2).unwrap(),
                        false,
                        host_file_denied,
                    )?;
                    drop(build_credentials(&input)?);
                    HandleEntry::pending(
                        PendingSource::Bytes(zeroize::Zeroizing::new(bytes)),
                        limits,
                        input,
                        None,
                    )
                }
                _ => return Err(type_error("unknown pending source kind")),
            };
            let id = {
                let mut table = handles.lock().map_err(internal)?;
                table.insert(entry)?
            };
            Ok(json::ok(&id.to_string()))
        }
        "open" => {
            if !(2..=3).contains(&length) {
                return Err(type_error("open takes two or three arguments"));
            }
            let limits = parse_limits(
                scope,
                arg(scope, array, 2).unwrap_or_else(|| undefined_value(scope)),
            )?;
            let vault_limit = usize::try_from(limits.read.max_input_bytes).unwrap_or(usize::MAX);
            let bytes = bytes_value_limited(
                scope,
                arg(scope, array, 0).unwrap(),
                "bytes must be a Uint8Array",
                vault_limit,
            )?;
            let input = parse_credentials(
                scope,
                arg(scope, array, 1).unwrap(),
                false,
                host_file_denied,
            )?;
            let mut credentials = build_credentials(&input)?;
            let vault = Vault::open(&bytes, &mut credentials, limits)?;
            let id = {
                let mut table = handles.lock().map_err(internal)?;
                table.insert(HandleEntry::opened(vault, Some(input), None))?
            };
            Ok(json::ok(&id.to_string()))
        }
        "openFile" => {
            if !(2..=3).contains(&length) {
                return Err(type_error("openFile takes two or three arguments"));
            }
            let path = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "path must be a string",
            )?;
            if host_file_denied {
                return Err(permission_denied_error());
            }
            let input =
                parse_credentials(scope, arg(scope, array, 1).unwrap(), true, host_file_denied)?;
            let limits = parse_limits(
                scope,
                arg(scope, array, 2).unwrap_or_else(|| undefined_value(scope)),
            )?;
            let bytes = keepass::file::read_vault(&path, limits.read.max_input_bytes)?;
            let mut credentials = build_credentials(&input)?;
            let vault = Vault::open(&bytes, &mut credentials, limits)?;
            let id = {
                let mut table = handles.lock().map_err(internal)?;
                table.insert(HandleEntry::opened(vault, Some(input), Some(path)))?
            };
            Ok(json::ok(&id.to_string()))
        }
        "parseOtpUri" => {
            if length != 1 {
                return Err(type_error("parseOtpUri takes one argument"));
            }
            let otp_uri =
                otp_uri_value(scope, arg(scope, array, 0).unwrap(), "uri must be a string")?;
            Ok(json::ok(&json::otp_config(&keepass::parse_otp_uri(
                otp_uri.as_str(),
            )?)))
        }
        "totp" => {
            if !(1..=2).contains(&length) {
                return Err(type_error("totp takes one or two arguments"));
            }
            let parsed = parse_totp(scope, arg(scope, array, 0).unwrap())?;
            let timestamp = match arg(scope, array, 1) {
                Some(value) if !value.is_undefined() => {
                    safe_integer(scope, value, "timestamp must be a safe integer")?
                }
                _ => now_seconds(),
            };
            let code = zeroize::Zeroizing::new(keepass::totp(&totp_params(&parsed), timestamp)?);
            Ok(json::ok_string(&code))
        }
        "hotp" => {
            if length != 1 {
                return Err(type_error("hotp takes one argument"));
            }
            let parsed = parse_hotp(scope, arg(scope, array, 0).unwrap())?;
            Ok(json::ok_string(&keepass::hotp(&hotp_params(&parsed))?))
        }
        "verifyTotp" => {
            if !(2..=4).contains(&length) {
                return Err(type_error("verifyTotp takes two to four arguments"));
            }
            let code = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "code must be a string",
            )?;
            let parsed = parse_totp(scope, arg(scope, array, 1).unwrap())?;
            let timestamp = match arg(scope, array, 2) {
                Some(value) if !value.is_undefined() => {
                    safe_integer(scope, value, "timestamp must be a safe integer")?
                }
                _ => now_seconds(),
            };
            let window = match arg(scope, array, 3) {
                Some(value) if !value.is_undefined() => {
                    safe_integer(scope, value, "window must be a safe integer")?
                }
                _ => 1,
            };
            if window > 5 {
                return Err(type_error("window must be at most 5"));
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
                return Err(type_error("verifyHotp takes two or three arguments"));
            }
            let code = string_value(
                scope,
                arg(scope, array, 0).unwrap(),
                "code must be a string",
            )?;
            let parsed = parse_hotp(scope, arg(scope, array, 1).unwrap())?;
            let lookahead = match arg(scope, array, 2) {
                Some(value) if !value.is_undefined() => {
                    safe_integer(scope, value, "lookahead must be a safe integer")?
                }
                _ => 0,
            };
            if lookahead > 10 {
                return Err(type_error("lookahead must be at most 10"));
            }
            Ok(json::ok_bool(keepass::verify_hotp(
                &code,
                &hotp_params(&parsed),
                lookahead,
            )?))
        }
        _ => Err(type_error("unknown KDBX module method")),
    }
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_keepass_call<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    method: v8::Local<'s, v8::Value>,
    args: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let handles = state_handle(&state)?;
        let method = string_value(scope, method, "method must be a string")?;
        let handle = handle_arg(scope, handle)?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        if handle == 0 {
            module_call(scope, &handles, &method, args, host_file_denied)
        } else {
            method_result(scope, &handles, handle, &method, args, host_file_denied)
        }
    })();
    let text = zeroize::Zeroizing::new(match result {
        Ok(text) => text,
        Err(error) => encode_error(&error),
    });
    v8::String::new(scope, &text).map_or_else(|| undefined_value(scope), |value| value.into())
}

#[op2]
fn op_vael_keepass_to_bytes_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let handles = state_handle(&state)?;
        let handle = handle_arg(scope, handle)?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let explicit = parse_optional_credentials(scope, credentials, false, host_file_denied)?;
        let options = parse_save_options(scope, options)?;
        let _save_permit = acquire_save_permit(&handles, handle)?;
        with_entry(&handles, handle, |entry| {
            let effective = entry.effective_credentials(explicit.as_ref())?;
            let mut built = build_credentials(&effective)?;
            let bytes = entry.vault_mut()?.save(&mut built, &options)?;
            if let Some(input) = &explicit {
                entry.set_credentials(input.clone());
            }
            Ok(bytes)
        })
    })();
    bytes_outcome(scope, result)
}

#[op2]
fn op_vael_keepass_reveal_attachment<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    uuid: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let handles = state_handle(&state)?;
        let handle = handle_arg(scope, handle)?;
        let uuid = string_value(scope, uuid, "uuid must be a string")?;
        let name = string_value(scope, name, "name must be a string")?;
        with_vault_ref(&handles, handle, |vault| {
            Ok(vault.reveal_attachment(&uuid, &name)?)
        })
    })();
    bytes_outcome(scope, result)
}

fn bytes_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Vec<u8>, BindingError>,
) -> v8::Local<'s, v8::Value> {
    match result {
        Ok(bytes) => match bytes_to_v8(scope, bytes) {
            Some(value) => ok_object(scope, value.into()),
            None => failure_object(scope, &BindingError::Internal),
        },
        Err(error) => failure_object(scope, &error),
    }
}

fn json_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<String, BindingError>,
) -> v8::Local<'s, v8::Value> {
    match result {
        Ok(text) => v8::String::new(scope, &text)
            .map_or_else(|| undefined_value(scope), |value| value.into()),
        Err(error) => failure_object(scope, &error),
    }
}

fn response_object<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    if let Some(key) = v8::String::new(scope, name) {
        object.create_data_property(scope, key.into(), value);
    }
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    if let Some(value) = v8::String::new(scope, value) {
        set_property(scope, object, name, value.into());
    }
}

fn set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: f64,
) {
    set_property(scope, object, name, v8::Number::new(scope, value).into());
}

fn ok_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let object = response_object(scope);
    set_property(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set_property(scope, object, "value", value);
    object.into()
}

fn failure_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: &BindingError,
) -> v8::Local<'s, v8::Value> {
    let object = response_object(scope);
    set_property(scope, object, "ok", v8::Boolean::new(scope, false).into());
    match error {
        BindingError::Type(message) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", message);
        }
        BindingError::Keepass(error) => {
            set_string(scope, object, "name", "KeePassError");
            set_string(scope, object, "code", error.code().as_str());
            set_string(scope, object, "message", error.message());
            if let Some(detail) = error.limit() {
                let limit = response_object(scope);
                set_string(scope, limit, "parameter", detail.parameter.as_str());
                match detail.actual {
                    Some(actual) => set_number(scope, limit, "actual", actual as f64),
                    None => set_string(scope, limit, "actual", "overflow"),
                }
                set_number(scope, limit, "maximum", detail.maximum as f64);
                set_property(scope, object, "limit", limit.into());
            }
            if let Some(reason) = error.reason() {
                set_string(scope, object, "reason", reason.as_str());
            }
        }
        BindingError::Internal => {
            let error = KeePassError::internal();
            set_string(scope, object, "name", "KeePassError");
            set_string(scope, object, "code", error.code().as_str());
            set_string(scope, object, "message", error.message());
        }
    }
    object.into()
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

// ---------------------------------------------------------------------------
// Async helpers
// ---------------------------------------------------------------------------

#[derive(Default)]
struct PendingKeepassPromises {
    next_id: u64,
    resolvers: BTreeMap<u64, v8::Global<v8::PromiseResolver>>,
}

fn resolved_promise_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return undefined_value(scope);
    };
    let promise = resolver.get_promise(scope);
    let _ = resolver.resolve(scope, value);
    promise.into()
}

fn complete_keepass_promise<T: Send + 'static>(
    op_id: u64,
    spawner: &V8CrossThreadTaskSpawner,
    tracker: ExternalOpsTracker,
    result: Result<T, BindingError>,
    to_js: impl for<'a, 'b> FnOnce(
        &mut v8::PinScope<'a, 'b>,
        Result<T, BindingError>,
    ) -> v8::Local<'a, v8::Value>
    + Send
    + 'static,
) {
    spawner.spawn(move |scope| {
        let state = JsRuntime::op_state_from(scope);
        let resolver_global = {
            let mut st = state.borrow_mut();
            st.try_borrow_mut::<PendingKeepassPromises>()
                .and_then(|pending| pending.resolvers.remove(&op_id))
        };
        tracker.unref_op();
        if let Some(resolver_global) = resolver_global
            && !scope.is_execution_terminating()
        {
            let resolver = v8::Local::new(scope, resolver_global);
            let value = to_js(scope, result);
            let _ = resolver.resolve(scope, value);
        }
    });
}

struct PendingCompletion<F> {
    op_id: u64,
    spawner: V8CrossThreadTaskSpawner,
    tracker: ExternalOpsTracker,
    to_js: F,
}

/// One-shot RAII guard ensuring an unstarted `spawn_blocking` KeePass job
/// settles its V8 promise, clears `PendingKeepassPromises`, and unrefs
/// `ExternalOpsTracker` if dropped before execution.
struct CompletionGuard<T, F>
where
    T: Send + 'static,
    F: for<'a, 'b> FnOnce(
            &mut v8::PinScope<'a, 'b>,
            Result<T, BindingError>,
        ) -> v8::Local<'a, v8::Value>
        + Send
        + 'static,
{
    pending: Option<PendingCompletion<F>>,
    _marker: std::marker::PhantomData<fn(Result<T, BindingError>)>,
}

impl<T, F> CompletionGuard<T, F>
where
    T: Send + 'static,
    F: for<'a, 'b> FnOnce(
            &mut v8::PinScope<'a, 'b>,
            Result<T, BindingError>,
        ) -> v8::Local<'a, v8::Value>
        + Send
        + 'static,
{
    fn new(
        op_id: u64,
        spawner: V8CrossThreadTaskSpawner,
        tracker: ExternalOpsTracker,
        to_js: F,
    ) -> Self {
        Self {
            pending: Some(PendingCompletion {
                op_id,
                spawner,
                tracker,
                to_js,
            }),
            _marker: std::marker::PhantomData,
        }
    }

    fn complete(mut self, result: Result<T, BindingError>) {
        if let Some(pending) = self.pending.take() {
            complete_keepass_promise(
                pending.op_id,
                &pending.spawner,
                pending.tracker,
                result,
                pending.to_js,
            );
        }
    }
}

impl<T, F> Drop for CompletionGuard<T, F>
where
    T: Send + 'static,
    F: for<'a, 'b> FnOnce(
            &mut v8::PinScope<'a, 'b>,
            Result<T, BindingError>,
        ) -> v8::Local<'a, v8::Value>
        + Send
        + 'static,
{
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            complete_keepass_promise(
                pending.op_id,
                &pending.spawner,
                pending.tracker,
                Err(BindingError::Keepass(KeePassError::new(
                    KeePassErrorCode::Internal,
                    "KeePass worker cancelled before execution",
                ))),
                pending.to_js,
            );
        }
    }
}

fn spawn_keepass_op<'s, 'i, T: Send + 'static>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &Rc<std::cell::RefCell<OpState>>,
    job: PendingJobGuard,
    work: impl FnOnce() -> Result<T, BindingError> + Send + 'static,
    to_js: impl for<'a, 'b> FnOnce(
        &mut v8::PinScope<'a, 'b>,
        Result<T, BindingError>,
    ) -> v8::Local<'a, v8::Value>
    + Send
    + 'static,
) -> v8::Local<'s, v8::Value> {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return undefined_value(scope);
    };
    let promise = resolver.get_promise(scope);

    let Ok(rt_handle) = tokio::runtime::Handle::try_current() else {
        let value = to_js(scope, Err(BindingError::Internal));
        let _ = resolver.resolve(scope, value);
        return promise.into();
    };

    let resolver_global = v8::Global::new(scope, resolver);
    let (op_id, spawner, tracker) = {
        let mut st = state.borrow_mut();
        let spawner = st.try_borrow::<V8CrossThreadTaskSpawner>().cloned();
        let tracker = st.external_ops_tracker.clone();
        let id = st
            .try_borrow_mut::<PendingKeepassPromises>()
            .and_then(|pending| pending.next_id.checked_add(1).map(|id| (pending, id)));
        match (spawner, id) {
            (Some(spawner), Some((pending, id))) => {
                pending.next_id = id;
                pending.resolvers.insert(id, resolver_global);
                tracker.ref_op();
                (id, spawner, tracker)
            }
            _ => {
                drop(st);
                drop(job);
                let resolver = v8::Local::new(scope, resolver_global);
                let value = to_js(scope, Err(BindingError::Internal));
                let _ = resolver.resolve(scope, value);
                return promise.into();
            }
        }
    };

    let guard = CompletionGuard::new(op_id, spawner, tracker, to_js);
    rt_handle.spawn_blocking(move || {
        let _release = job;
        let guard = guard;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .unwrap_or(Err(BindingError::Internal));
        guard.complete(result);
    });

    promise.into()
}

#[op2]
fn op_vael_keepass_open<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    bytes: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    limits: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let limits = parse_limits(scope, limits)?;
        let reservation = OpenSlotReservation::try_reserve(Arc::clone(&handles))?;
        let vault_limit = usize::try_from(limits.read.max_input_bytes).unwrap_or(usize::MAX);
        let bytes = bytes_value_limited(scope, bytes, "bytes must be a Uint8Array", vault_limit)?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let input = parse_credentials(scope, credentials, false, host_file_denied)?;
        let pending = bytes
            .len()
            .saturating_add(credential_reserved_bytes(&input));
        let job = PendingJobGuard::try_reserve(Arc::clone(&handles), pending)?;
        let retained = input.clone();
        Ok((reservation, retained, job, move || {
            let mut credentials = build_credentials(&input)?;
            Vault::open(&bytes, &mut credentials, limits).map_err(BindingError::from)
        }))
    })();
    match setup {
        Ok((mut reservation, retained, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                let text = match result.and_then(|vault| {
                    let id =
                        reservation.commit(HandleEntry::opened(vault, Some(retained), None))?;
                    Ok(json::ok(&id.to_string()))
                }) {
                    Ok(text) => text,
                    Err(error) => encode_error(&error),
                };
                json_outcome(scope, Ok(text))
            })
        }
        Err(error) => {
            let value = json_outcome(scope, Ok(encode_error(&error)));
            resolved_promise_value(scope, value)
        }
    }
}

#[op2]
fn op_vael_keepass_open_file<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    path: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    limits: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let reservation = OpenSlotReservation::try_reserve(Arc::clone(&handles))?;
        if keepass_host_file_denied(&state.borrow()) {
            return Err(permission_denied_error());
        }
        let path = string_value(scope, path, "path must be a string")?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let input = parse_credentials(scope, credentials, true, host_file_denied)?;
        let limits = parse_limits(scope, limits)?;
        let job = PendingJobGuard::try_reserve(
            Arc::clone(&handles),
            path.len().saturating_add(credential_reserved_bytes(&input)),
        )?;
        let retained = input.clone();
        let bound = path.clone();
        Ok((reservation, retained, bound, job, move || {
            let bytes = keepass::file::read_vault(&path, limits.read.max_input_bytes)?;
            let mut credentials = build_credentials(&input)?;
            Vault::open(&bytes, &mut credentials, limits).map_err(BindingError::from)
        }))
    })();
    match setup {
        Ok((mut reservation, retained, bound, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                let text = match result.and_then(|vault| {
                    let id = reservation.commit(HandleEntry::opened(
                        vault,
                        Some(retained),
                        Some(bound),
                    ))?;
                    Ok(json::ok(&id.to_string()))
                }) {
                    Ok(text) => text,
                    Err(error) => encode_error(&error),
                };
                json_outcome(scope, Ok(text))
            })
        }
        Err(error) => {
            let value = json_outcome(scope, Ok(encode_error(&error)));
            resolved_promise_value(scope, value)
        }
    }
}

#[op2]
fn op_vael_keepass_open_handle<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let handle = handle_arg(scope, handle)?;
        // Take the single-open guard and measure the pending reservation
        // before cloning the source or credentials.
        let (open_guard, pending) = with_entry(&handles, handle, |entry| {
            let guard = entry.try_begin_open()?;
            Ok((guard, entry.pending_reserved_bytes()))
        })?;
        let job = PendingJobGuard::try_reserve(Arc::clone(&handles), pending)?;
        let closed_flag = {
            let table = handles.lock().map_err(internal)?;
            table
                .closed_flag(handle)
                .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?
        };
        let (source, limits, input) =
            with_entry_ref(&handles, handle, |entry| Ok(entry.pending_open_inputs()?))?;
        if keepass_host_file_denied(&state.borrow()) && matches!(source, PendingSource::File(_)) {
            return Err(permission_denied_error());
        }
        let closed_worker = Arc::clone(&closed_flag);
        Ok((handles, handle, open_guard, closed_flag, job, move || {
            let mut credentials = build_credentials(&input)?;
            let vault = match &source {
                PendingSource::File(path) => {
                    let bytes = keepass::file::read_vault(path, limits.read.max_input_bytes)?;
                    Vault::open(&bytes, &mut credentials, limits)
                }
                PendingSource::Bytes(bytes) => Vault::open(bytes, &mut credentials, limits),
            }
            .map_err(BindingError::from)?;
            if closed_worker.load(Ordering::Acquire) {
                return Err(BindingError::Keepass(KeePassError::closed()));
            }
            Ok(vault)
        }))
    })();
    match setup {
        Ok((handles, handle, open_guard, closed_flag, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                // Held until the install attempt below has run: a second
                // open() keeps failing fast for the whole flight.
                let _open_guard = open_guard;
                // A closed handle always rejects with
                // `VAEL_KEEPASS_CLOSED`, even if the cancelled worker
                // itself failed: check before inspecting `result`.
                if closed_flag.load(Ordering::Acquire) {
                    let text = encode_error(&BindingError::Keepass(KeePassError::closed()));
                    return json_outcome(scope, Ok(text));
                }
                let text = match result.and_then(|vault| {
                    let freed = with_entry(&handles, handle, |entry| {
                        let freed = entry.pending_source_bytes();
                        entry.install_opened(vault)?;
                        Ok(freed)
                    })?;
                    if freed > 0
                        && let Ok(mut table) = handles.lock()
                    {
                        table.subtract_pending_source(freed);
                    }
                    Ok(json::ok_unit())
                }) {
                    Ok(text) => text,
                    Err(error) => encode_error(&error),
                };
                json_outcome(scope, Ok(text))
            })
        }
        Err(error) => {
            let value = json_outcome(scope, Ok(encode_error(&error)));
            resolved_promise_value(scope, value)
        }
    }
}

#[op2]
fn op_vael_keepass_to_bytes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let handle = handle_arg(scope, handle)?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let explicit = parse_optional_credentials(scope, credentials, false, host_file_denied)?;
        let options = parse_save_options(scope, options)?;
        let (effective, snapshot, permit, job, closed_flag) =
            async_snapshot(&handles, handle, &explicit)?;
        let closed_worker = Arc::clone(&closed_flag);
        Ok((
            handles,
            handle,
            explicit,
            permit,
            closed_flag,
            job,
            move || {
                let mut snapshot = snapshot;
                let mut credentials = build_credentials(&effective)?;
                let outcome = snapshot.save_with_result(&mut credentials, &options)?;
                let saved = outcome.into_saved();
                if closed_worker.load(Ordering::Acquire) {
                    return Err(BindingError::Keepass(KeePassError::closed()));
                }
                Ok(saved)
            },
        ))
    })();
    match setup {
        Ok((handles, handle, explicit, permit, closed_flag, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                // Held until state installation below has run: a second
                // save keeps failing fast for the whole flight.
                let _permit = permit;
                // Closed always rejects with `VAEL_KEEPASS_CLOSED`, even
                // if the cancelled worker itself failed.
                let bytes_res = if closed_flag.load(Ordering::Acquire) {
                    Err(BindingError::Keepass(KeePassError::closed()))
                } else {
                    result.and_then(|(bytes, write_options, version, rounds, compression)| {
                        with_entry(&handles, handle, |entry| {
                            if let Ok(vault) = entry.vault_mut() {
                                vault.apply_saved_format(
                                    write_options,
                                    version,
                                    rounds,
                                    compression,
                                );
                            }
                            if let Some(input) = &explicit {
                                entry.set_credentials(input.clone());
                            }
                            Ok(())
                        })?;
                        Ok(bytes)
                    })
                };
                bytes_outcome(scope, bytes_res)
            })
        }
        Err(error) => {
            let value = bytes_outcome(scope, Err(error));
            resolved_promise_value(scope, value)
        }
    }
}

#[op2]
fn op_vael_keepass_save_as<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    path: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let handle = handle_arg(scope, handle)?;
        if keepass_host_file_denied(&state.borrow()) {
            return Err(permission_denied_error());
        }
        let path = string_value(scope, path, "path must be a string")?;
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let explicit = parse_optional_credentials(scope, credentials, true, host_file_denied)?;
        let options = parse_save_options(scope, options)?;
        let (effective, snapshot, permit, job, closed_flag) =
            async_snapshot(&handles, handle, &explicit)?;
        let write_path = path.clone();
        let gate = write_gate_for(&handles, handle)?;
        let closed_worker = Arc::clone(&closed_flag);
        Ok((
            handles,
            handle,
            explicit,
            path,
            permit,
            closed_flag,
            job,
            move || {
                let mut snapshot = snapshot;
                let mut credentials = build_credentials(&effective)?;
                let outcome = snapshot.save_with_result(&mut credentials, &options)?;
                let saved = outcome.into_saved();
                // Hold the write gate across the closed check and the
                // disk write so `close()` cannot return while this
                // write runs, and no write starts after it returns.
                let _gate = gate.lock().map_err(internal)?;
                if closed_worker.load(Ordering::Acquire) {
                    return Err(BindingError::Keepass(KeePassError::closed()));
                }
                keepass::file::write_vault(&write_path, &saved.0)?;
                Ok((saved.1, saved.2, saved.3, saved.4))
            },
        ))
    })();
    match setup {
        Ok((handles, handle, explicit, path, permit, closed_flag, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                // Held until state installation below has run.
                let _permit = permit;
                // Closed always rejects with `VAEL_KEEPASS_CLOSED`, even
                // if the cancelled worker itself failed.
                if closed_flag.load(Ordering::Acquire) {
                    let text = encode_error(&BindingError::Keepass(KeePassError::closed()));
                    return json_outcome(scope, Ok(text));
                }
                let text = match result.and_then(|(write_options, version, rounds, compression)| {
                    with_entry(&handles, handle, |entry| {
                        if let Ok(vault) = entry.vault_mut() {
                            vault.apply_saved_format(write_options, version, rounds, compression);
                        }
                        if let Some(input) = &explicit {
                            entry.set_credentials(input.clone());
                        }
                        entry.set_bound_path(path.clone());
                        Ok(())
                    })?;
                    Ok(json::ok_unit())
                }) {
                    Ok(text) => text,
                    Err(error) => encode_error(&error),
                };
                json_outcome(scope, Ok(text))
            })
        }
        Err(error) => {
            let value = json_outcome(scope, Ok(encode_error(&error)));
            resolved_promise_value(scope, value)
        }
    }
}

#[op2]
fn op_vael_keepass_save_bound<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<std::cell::RefCell<OpState>>,
    handle: v8::Local<'s, v8::Value>,
    credentials: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let handles = state_handle(&state);
    let setup = (|| {
        let handles = handles?;
        let handle = handle_arg(scope, handle)?;
        if keepass_host_file_denied(&state.borrow()) {
            return Err(permission_denied_error());
        }
        let host_file_denied = keepass_host_file_denied(&state.borrow());
        let explicit = parse_optional_credentials(scope, credentials, true, host_file_denied)?;
        let options = parse_save_options(scope, options)?;
        // Pending first, then the bound-path error, then credentials (inside
        // async_snapshot): an unbound open database reports its bound path.
        let bound = with_entry_ref(&handles, handle, |entry| {
            entry.vault()?;
            entry.bound_path().map(str::to_owned).ok_or_else(|| {
                BindingError::Keepass(KeePassError::new(
                    KeePassErrorCode::Invalid,
                    "database has no bound file path; use saveAs() or toBytes()",
                ))
            })
        })?;
        let (effective, snapshot, permit, job, closed_flag) =
            async_snapshot(&handles, handle, &explicit)?;
        let gate = write_gate_for(&handles, handle)?;
        let closed_worker = Arc::clone(&closed_flag);
        Ok((
            handles,
            handle,
            explicit,
            permit,
            closed_flag,
            job,
            move || {
                let mut snapshot = snapshot;
                let mut credentials = build_credentials(&effective)?;
                let outcome = snapshot.save_with_result(&mut credentials, &options)?;
                let saved = outcome.into_saved();
                // Hold the write gate across the closed check and the
                // disk write so `close()` cannot return while this
                // write runs, and no write starts after it returns.
                let _gate = gate.lock().map_err(internal)?;
                if closed_worker.load(Ordering::Acquire) {
                    return Err(BindingError::Keepass(KeePassError::closed()));
                }
                keepass::file::write_vault(&bound, &saved.0)?;
                Ok((saved.1, saved.2, saved.3, saved.4))
            },
        ))
    })();
    match setup {
        Ok((handles, handle, explicit, permit, closed_flag, job, work)) => {
            spawn_keepass_op(scope, &state, job, work, move |scope, result| {
                // Held until state installation below has run.
                let _permit = permit;
                // Closed always rejects with `VAEL_KEEPASS_CLOSED`, even
                // if the cancelled worker itself failed.
                if closed_flag.load(Ordering::Acquire) {
                    let text = encode_error(&BindingError::Keepass(KeePassError::closed()));
                    return json_outcome(scope, Ok(text));
                }
                let text = match result.and_then(|(write_options, version, rounds, compression)| {
                    with_entry(&handles, handle, |entry| {
                        if let Ok(vault) = entry.vault_mut() {
                            vault.apply_saved_format(write_options, version, rounds, compression);
                        }
                        if let Some(input) = &explicit {
                            entry.set_credentials(input.clone());
                        }
                        Ok(())
                    })?;
                    Ok(json::ok_unit())
                }) {
                    Ok(text) => text,
                    Err(error) => encode_error(&error),
                };
                json_outcome(scope, Ok(text))
            })
        }
        Err(error) => {
            let value = json_outcome(scope, Ok(encode_error(&error)));
            resolved_promise_value(scope, value)
        }
    }
}

/// Clones the per-handle write gate an async file-writing worker must
/// hold across its closed check and `write_vault` call.
fn write_gate_for(
    handles: &Arc<Mutex<KeepassState>>,
    handle: u64,
) -> Result<Arc<Mutex<()>>, BindingError> {
    let table = handles.lock().map_err(internal)?;
    table
        .write_gate(handle)
        .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))
}

/// Takes the per-handle save permit, reserves async-job admission space,
/// and only then clones the vault snapshot plus the effective credentials
/// for an async save worker. Admission is measured (and pool compaction
/// prepared) without cloning, so a rejected reservation never copies the
/// document. Also returns the handle's closed flag for worker/completion
/// cancellation checks.
fn async_snapshot(
    handles: &Arc<Mutex<KeepassState>>,
    handle: u64,
    explicit: &Option<CredentialInput>,
) -> Result<
    (
        CredentialInput,
        Vault,
        SaveInflightGuard,
        PendingJobGuard,
        Arc<AtomicBool>,
    ),
    BindingError,
> {
    let permit = acquire_save_permit(handles, handle)?;
    let closed_flag = {
        let table = handles.lock().map_err(internal)?;
        table
            .closed_flag(handle)
            .ok_or_else(|| BindingError::Keepass(KeePassError::closed()))?
    };
    let pending = with_entry(handles, handle, |entry| {
        let credential_bytes = match explicit {
            Some(input) => credential_reserved_bytes(input),
            None => entry.pending_reserved_bytes(),
        };
        let vault = entry.vault_mut()?;
        vault.prepare_snapshot()?;
        Ok(vault.estimated_job_bytes().saturating_add(credential_bytes))
    })?;
    let job = PendingJobGuard::try_reserve(Arc::clone(handles), pending)?;
    let (effective, snapshot) = with_entry(handles, handle, |entry| {
        let effective = entry.effective_credentials(explicit.as_ref())?;
        let vault = entry.vault_mut()?;
        Ok((effective, vault.snapshot()))
    })?;
    Ok((effective, snapshot, permit, job, closed_flag))
}

deno_core::extension!(
    vaeljs_keepass,
    ops = [
        op_vael_keepass_call,
        op_vael_keepass_open,
        op_vael_keepass_open_file,
        op_vael_keepass_open_handle,
        op_vael_keepass_to_bytes_sync,
        op_vael_keepass_to_bytes,
        op_vael_keepass_save_bound,
        op_vael_keepass_save_as,
        op_vael_keepass_reveal_attachment,
    ],
    state = |state| {
        state.put(KeepassStateHandle::default());
        state.put(PendingKeepassPromises::default());
    },
    docs = "KeePass KDBX ops behind `Vael.getBuiltInModule(\"vael:keepass\")`."
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn jsruntime_unstarted_worker_cancellation_clears_pending_promises_and_drains() {
        let _ensure_v8 = crate::Runtime::new().expect("initialize v8 platform");
        let driver_rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("driver runtime");
        let _driver_guard = driver_rt.enter();

        let mut js = JsRuntime::new(deno_core::RuntimeOptions {
            extensions: vec![vaeljs_keepass::init()],
            ..Default::default()
        });

        js.execute_script(
            "setup.js",
            r#"
            const {
                op_vael_keepass_call,
                op_vael_keepass_to_bytes_sync,
            } = Deno.core.ops;
            const created = JSON.parse(op_vael_keepass_call(0, "create", [{ name: "unit-test" }]));
            if (!created.ok) throw new Error(created.message);
            globalThis.__handle = created.value;
            const saved = op_vael_keepass_to_bytes_sync(
                globalThis.__handle,
                { password: "pw" },
                undefined,
            );
            if (!saved.ok) throw new Error(saved.message);
            globalThis.__bytes = saved.value;
            "#,
        )
        .expect("setup vault");

        // Case A: blocking pool already shut down when spawn_blocking is called (tests both open & save).
        let dead_pool = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("dead pool");
        let dead_handle = dead_pool.handle().clone();
        dead_pool.shutdown_background();

        {
            let _pool_guard = dead_handle.enter();
            js.execute_script(
                "start_dead_pool.js",
                r#"
                globalThis.__deadOpen = null;
                globalThis.__deadSave = null;
                Deno.core.ops.op_vael_keepass_open(
                    globalThis.__bytes,
                    { password: "pw" },
                    undefined,
                ).then((res) => { globalThis.__deadOpen = JSON.parse(res); });
                Deno.core.ops.op_vael_keepass_to_bytes(
                    globalThis.__handle,
                    { password: "pw" },
                    undefined,
                ).then((res) => { globalThis.__deadSave = res; });
                "#,
            )
            .expect("start ops on shut-down pool");
        }

        {
            let op_state = js.op_state();
            let st = op_state.borrow();
            let pending = st.borrow::<PendingKeepassPromises>();
            assert_eq!(pending.resolvers.len(), 2);
        }

        driver_rt
            .block_on(tokio::time::timeout(
                Duration::from_secs(60),
                js.run_event_loop(Default::default()),
            ))
            .expect("dead pool case must drain without hanging")
            .expect("event loop ok");

        {
            let op_state = js.op_state();
            let st = op_state.borrow();
            let pending = st.borrow::<PendingKeepassPromises>();
            assert!(
                pending.resolvers.is_empty(),
                "PendingKeepassPromises must be empty after drain"
            );
        }

        js.execute_script(
            "verify_dead_pool.js",
            r#"
            if (
                !globalThis.__deadOpen ||
                globalThis.__deadOpen.ok !== false ||
                globalThis.__deadOpen.code !== "VAEL_KEEPASS_INTERNAL" ||
                globalThis.__deadOpen.message !== "KeePass worker cancelled before execution"
            ) {
                throw new Error(`unexpected dead-pool open outcome: ${JSON.stringify(globalThis.__deadOpen)}`);
            }
            if (
                !globalThis.__deadSave ||
                globalThis.__deadSave.ok !== false ||
                globalThis.__deadSave.code !== "VAEL_KEEPASS_INTERNAL" ||
                globalThis.__deadSave.message !== "KeePass worker cancelled before execution"
            ) {
                throw new Error(`unexpected dead-pool save outcome: ${JSON.stringify(globalThis.__deadSave)}`);
            }
            "#,
        )
        .expect("verify dead pool outcomes");

        // Case B: CompletionGuard dropped unstarted on a background thread wakes surviving JsRuntime.
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        {
            deno_core::scope!(scope, &mut js);
            let op_state = JsRuntime::op_state_from(scope);
            let Some(resolver) = v8::PromiseResolver::new(scope) else {
                panic!("create PromiseResolver");
            };
            let promise = resolver.get_promise(scope);
            let resolver_global = v8::Global::new(scope, resolver);
            let (op_id, spawner, tracker) = {
                let mut st = op_state.borrow_mut();
                let spawner = st
                    .try_borrow::<V8CrossThreadTaskSpawner>()
                    .cloned()
                    .expect("spawner");
                let tracker = st.external_ops_tracker.clone();
                let pending = st
                    .try_borrow_mut::<PendingKeepassPromises>()
                    .expect("PendingKeepassPromises");
                let op_id = pending.next_id + 1;
                pending.next_id = op_id;
                pending.resolvers.insert(op_id, resolver_global);
                tracker.ref_op();
                (op_id, spawner, tracker)
            };
            let guard = CompletionGuard::new(
                op_id,
                spawner,
                tracker,
                |scope, res: Result<(), BindingError>| match res {
                    Ok(()) => json_outcome(scope, Ok(json::ok_unit())),
                    Err(err) => json_outcome(scope, Ok(encode_error(&err))),
                },
            );
            let job: Box<dyn FnOnce() + Send> = Box::new(move || {
                let _guard = guard;
            });
            tx.send(job).expect("send job");

            let tc = v8::Local::<v8::Value>::from(promise);
            let context = scope.get_current_context();
            let global = context.global(scope);
            let key = v8::String::new(scope, "__crossThreadDroppedPromise").unwrap();
            global.set(scope, key.into(), tc);
        }

        js.execute_script(
            "attach_cross_thread.js",
            r#"
            globalThis.__crossThreadOutcome = null;
            globalThis.__crossThreadDroppedPromise.then((res) => {
                globalThis.__crossThreadOutcome = JSON.parse(res);
            });
            "#,
        )
        .expect("attach cross thread promise");

        // While the job is unexecuted and held on the receiver, event loop remains pending.
        {
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(matches!(
                js.poll_event_loop(&mut cx, Default::default()),
                std::task::Poll::Pending
            ));
        }

        // Drop the unexecuted job on another thread (simulating worker queue shutdown drop).
        std::thread::spawn(move || {
            let unexecuted_job = rx.recv().expect("recv job");
            drop(unexecuted_job);
        })
        .join()
        .expect("drop thread join");

        driver_rt
            .block_on(tokio::time::timeout(
                Duration::from_secs(60),
                js.run_event_loop(Default::default()),
            ))
            .expect("cross-thread unstarted drop case must drain without hanging")
            .expect("event loop ok");

        {
            let op_state = js.op_state();
            let st = op_state.borrow();
            let pending = st.borrow::<PendingKeepassPromises>();
            assert!(
                pending.resolvers.is_empty(),
                "PendingKeepassPromises must be empty after cross-thread drop"
            );
        }

        js.execute_script(
            "verify_cross_thread.js",
            r#"
            if (
                !globalThis.__crossThreadOutcome ||
                globalThis.__crossThreadOutcome.ok !== false ||
                globalThis.__crossThreadOutcome.code !== "VAEL_KEEPASS_INTERNAL" ||
                globalThis.__crossThreadOutcome.message !== "KeePass worker cancelled before execution"
            ) {
                throw new Error(`unexpected cross-thread outcome: ${JSON.stringify(globalThis.__crossThreadOutcome)}`);
            }
            "#,
        )
        .expect("verify cross-thread outcome");

        // Follow-up normal open on the surviving JsRuntime still completes.
        js.execute_script(
            "followup_live.js",
            r#"
            globalThis.__liveOpen = null;
            Deno.core.ops.op_vael_keepass_open(
                globalThis.__bytes,
                { password: "pw" },
                undefined,
            ).then((res) => { globalThis.__liveOpen = JSON.parse(res); });
            "#,
        )
        .expect("start live open");
        driver_rt
            .block_on(tokio::time::timeout(
                Duration::from_secs(60),
                js.run_event_loop(Default::default()),
            ))
            .expect("live open must complete")
            .expect("event loop ok");
        js.execute_script(
            "verify_live.js",
            r#"
            if (!globalThis.__liveOpen || globalThis.__liveOpen.ok !== true) {
                throw new Error(`unexpected live open outcome: ${JSON.stringify(globalThis.__liveOpen)}`);
            }
            "#,
        )
        .expect("verify live open");
    }
}
