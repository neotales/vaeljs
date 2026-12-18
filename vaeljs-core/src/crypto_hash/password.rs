//! PBKDF2 and bcrypt password hashing ops for `vael:crypto`.
//!
//! Pure PBKDF2 and bcrypt logic, bounds, and zeroizing copies live in
//! [`vaeljs_std::crypto::password`]. This module retains V8 secret input copying,
//! Tokio blocking-pool worker dispatch, shared budget reservations, and
//! `deno_core` ops.

use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;

use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use tokio::runtime::Handle;
use tokio::runtime::RuntimeFlavor;
use tokio::task::JoinHandle;
use vaeljs_std::crypto::hash::{HmacAlgorithm, HmacHasher, MAX_HMAC_KEY_BYTES};
use vaeljs_std::crypto::password::{
    BCRYPT_HASH_BYTES, DEFAULT_BCRYPT_COST, MAX_BCRYPT_COST, MAX_BCRYPT_PASSWORD_BYTES,
    MAX_PBKDF2_INPUT_BYTES, MIN_BCRYPT_COST, PasswordError as CorePasswordError,
    PasswordErrorCode as CorePasswordErrorCode, bcrypt_hash, bcrypt_verify, is_valid_bcrypt_hash,
    pbkdf2_zeroizing,
};

/// Documented `vael:crypto` PBKDF2 bounds. These are deliberately tighter
/// than the std bounds (`10_000_000` iterations / 1 MiB output) that
/// `node:crypto` relies on.
const VAEL_CRYPTO_MAX_PBKDF2_ITERATIONS: u32 = 1_000_000;
const VAEL_CRYPTO_MAX_PBKDF2_OUTPUT_BYTES: usize = 1024;
use zeroize::Zeroizing;

use super::AbortOnDrop;
use super::Algorithm;
use super::CryptoExecutor;
use super::HashError;
use super::HashErrorCode;
use super::PendingReservation;
#[cfg(feature = "test-support")]
use super::ProbeGuard;
use super::VAEL_CRYPTO_MAX_HASH_INPUT_BYTES;
use super::algorithm_from;
use super::checked_string;
use super::input_length;
use super::number_code;
use crate::crypto::CryptoError;
use crate::crypto::CryptoErrorCode;
use crate::crypto::bytes_to_v8;
use crate::crypto::checked_view;
use crate::crypto::response;
use crate::crypto::set;
use crate::crypto::set_failure_parts;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PasswordErrorCode {
    Algorithm,
    Limit,
    Busy,
    NoExecutor,
    Random,
    Detached,
    Shared,
    Internal,
    Type,
    Range,
}

impl PasswordErrorCode {
    fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Algorithm => "VAEL_CRYPTO_ALGORITHM",
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::Busy => "VAEL_CRYPTO_BUSY",
            Self::NoExecutor => "VAEL_CRYPTO_NO_EXECUTOR",
            Self::Random => "VAEL_CRYPTO_RANDOM",
            Self::Detached => "VAEL_CRYPTO_DETACHED",
            Self::Shared => "VAEL_CRYPTO_SHARED",
            Self::Internal => "VAEL_CRYPTO_INTERNAL",
            Self::Type | Self::Range => return None,
        })
    }

    fn js_class(self) -> &'static str {
        match self {
            Self::Type => "TypeError",
            Self::Range => "RangeError",
            _ => "Error",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PasswordError {
    code: PasswordErrorCode,
}

impl PasswordError {
    fn new(code: PasswordErrorCode) -> Self {
        Self { code }
    }

    fn code(self) -> PasswordErrorCode {
        self.code
    }

    fn message(self) -> &'static str {
        match self.code {
            PasswordErrorCode::Algorithm => "unsupported password hashing algorithm",
            PasswordErrorCode::Limit => "input exceeds the password hashing size limit",
            PasswordErrorCode::Busy => "too much asynchronous crypto work is pending",
            PasswordErrorCode::NoExecutor => {
                "asynchronous password hashing needs a Tokio current-thread event loop"
            }
            PasswordErrorCode::Random => "operating system random number generator failed",
            PasswordErrorCode::Detached => "input is detached or out of bounds",
            PasswordErrorCode::Shared => {
                "SharedArrayBuffer-backed input cannot be copied coherently"
            }
            PasswordErrorCode::Internal => "the password hashing worker failed",
            PasswordErrorCode::Type => "expected a Uint8Array or a string",
            PasswordErrorCode::Range => "numeric argument is outside its documented range",
        }
    }
}

impl From<HashError> for PasswordError {
    fn from(error: HashError) -> Self {
        let code = match error.code() {
            HashErrorCode::Algorithm => PasswordErrorCode::Algorithm,
            HashErrorCode::Limit => PasswordErrorCode::Limit,
            HashErrorCode::Busy => PasswordErrorCode::Busy,
            HashErrorCode::NoExecutor => PasswordErrorCode::NoExecutor,
            HashErrorCode::Detached => PasswordErrorCode::Detached,
            HashErrorCode::Shared => PasswordErrorCode::Shared,
            HashErrorCode::Type => PasswordErrorCode::Type,
            HashErrorCode::Range => PasswordErrorCode::Range,
            _ => PasswordErrorCode::Internal,
        };
        Self { code }
    }
}

impl From<CryptoError> for PasswordError {
    fn from(error: CryptoError) -> Self {
        let code = match error.code() {
            CryptoErrorCode::Type => PasswordErrorCode::Type,
            CryptoErrorCode::Detached => PasswordErrorCode::Detached,
            CryptoErrorCode::Shared => PasswordErrorCode::Shared,
            CryptoErrorCode::Limit => PasswordErrorCode::Limit,
            _ => PasswordErrorCode::Internal,
        };
        Self { code }
    }
}

impl From<CorePasswordError> for PasswordError {
    fn from(error: CorePasswordError) -> Self {
        let code = match error.code() {
            CorePasswordErrorCode::Algorithm => PasswordErrorCode::Algorithm,
            CorePasswordErrorCode::Limit => PasswordErrorCode::Limit,
            CorePasswordErrorCode::Random => PasswordErrorCode::Random,
            CorePasswordErrorCode::Range => PasswordErrorCode::Range,
            CorePasswordErrorCode::Internal | _ => PasswordErrorCode::Internal,
        };
        Self { code }
    }
}

const WORKER_OK: u8 = 0;
const WORKER_RANDOM: u8 = 1;
const WORKER_LIMIT: u8 = 2;
const WORKER_INTERNAL: u8 = 3;

fn worker_success(payload: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut output = Zeroizing::new(Vec::with_capacity(payload.len().saturating_add(1)));
    output.push(WORKER_OK);
    output.extend_from_slice(payload);
    output
}

fn worker_error(error: PasswordError) -> Zeroizing<Vec<u8>> {
    let tag = match error.code() {
        PasswordErrorCode::Random => WORKER_RANDOM,
        PasswordErrorCode::Limit => WORKER_LIMIT,
        _ => WORKER_INTERNAL,
    };
    Zeroizing::new(vec![tag])
}

fn copy_zeroizing<F>(
    length: usize,
    limit: usize,
    short_error: PasswordErrorCode,
    copy: F,
) -> Result<Zeroizing<Vec<u8>>, PasswordError>
where
    F: FnOnce(&mut [u8]) -> usize,
{
    if length > limit {
        return Err(PasswordError::new(PasswordErrorCode::Limit));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(length)
        .map_err(|_| PasswordError::new(PasswordErrorCode::Limit))?;
    bytes.resize(length, 0);
    if copy(bytes.as_mut_slice()) != length {
        return Err(PasswordError::new(short_error));
    }
    Ok(bytes)
}

fn read_secret_input(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, PasswordError> {
    if value.is_string() {
        let string = super::checked_string(value)?;
        let length = string.utf8_length(scope);
        return copy_zeroizing(length, limit, PasswordErrorCode::Internal, |destination| {
            string.write_utf8_v2(
                scope,
                destination,
                v8::WriteFlags::kReplaceInvalidUtf8,
                None,
            )
        });
    }
    let view = checked_view(scope, value)?;
    if view.shared {
        return Err(PasswordError::new(PasswordErrorCode::Shared));
    }
    copy_zeroizing(
        view.length,
        limit,
        PasswordErrorCode::Detached,
        |destination| view.view.copy_contents(destination),
    )
}

fn derive(
    algorithm: Algorithm,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    length: usize,
) -> Result<Zeroizing<Vec<u8>>, PasswordError> {
    #[cfg(feature = "test-support")]
    super::record_pbkdf2_placement();
    Ok(pbkdf2_zeroizing(
        algorithm, password, salt, iterations, length,
    )?)
}

fn hash(password: &[u8], cost: u32) -> Result<String, PasswordError> {
    #[cfg(feature = "test-support")]
    super::record_bcrypt_placement();
    Ok(bcrypt_hash(password, cost)?)
}

fn verify(password: &[u8], hash: &str) -> bool {
    if password.len() > MAX_BCRYPT_PASSWORD_BYTES || !is_valid_bcrypt_hash(hash) {
        return false;
    }
    #[cfg(feature = "test-support")]
    super::record_bcrypt_placement();
    bcrypt_verify(password, hash)
}

fn outcome_id<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<ResourceId, PasswordError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(id) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(
                scope,
                object,
                "id",
                v8::Integer::new_from_unsigned(scope, id).into(),
            );
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn outcome_bytes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Zeroizing<Vec<u8>>, PasswordError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(bytes) => {
            let v8_bytes = bytes_to_v8(scope, bytes.to_vec());
            drop(bytes);
            match v8_bytes {
                Some(value) => {
                    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                    set(scope, object, "value", value.into());
                }
                None => set_failure(scope, object, PasswordError::new(PasswordErrorCode::Limit)),
            }
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn outcome_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<String, PasswordError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(text) => match v8::String::new(scope, &text) {
            Some(value) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                set(scope, object, "value", value.into());
            }
            None => set_failure(scope, object, PasswordError::new(PasswordErrorCode::Limit)),
        },
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn outcome_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<bool, PasswordError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(
                scope,
                object,
                "value",
                v8::Boolean::new(scope, value).into(),
            );
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: PasswordError,
) {
    set_failure_parts(
        scope,
        object,
        error.code().js_class(),
        error.code().as_str(),
        error.message(),
    );
}

fn check_executor() -> Result<(), PasswordError> {
    if matches!(
        Handle::try_current().map(|handle| handle.runtime_flavor()),
        Ok(RuntimeFlavor::CurrentThread)
    ) {
        Ok(())
    } else {
        Err(PasswordError::new(PasswordErrorCode::NoExecutor))
    }
}

fn read_count(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    minimum: u32,
    maximum: u32,
) -> Result<u32, PasswordError> {
    let value = number_code(scope, value, maximum)?;
    if value < minimum {
        return Err(PasswordError::new(PasswordErrorCode::Range));
    }
    Ok(value)
}

fn read_cost(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<u32, PasswordError> {
    if value.is_undefined() {
        return Ok(DEFAULT_BCRYPT_COST);
    }
    read_count(scope, value, MIN_BCRYPT_COST, MAX_BCRYPT_COST)
}

struct Pbkdf2Job {
    password: Zeroizing<Vec<u8>>,
    salt: Zeroizing<Vec<u8>>,
    _reservation: PendingReservation,
}

impl Pbkdf2Job {
    fn run(
        self,
        algorithm: Algorithm,
        iterations: u32,
        length: usize,
    ) -> Result<Zeroizing<Vec<u8>>, PasswordError> {
        derive(
            algorithm,
            self.password.as_slice(),
            self.salt.as_slice(),
            iterations,
            length,
        )
    }
}

struct BcryptHashJob {
    password: Zeroizing<Vec<u8>>,
    _reservation: PendingReservation,
}

impl BcryptHashJob {
    fn run(self, cost: u32) -> Result<String, PasswordError> {
        hash(self.password.as_slice(), cost)
    }
}

struct BcryptVerifyJob {
    password: Zeroizing<Vec<u8>>,
    hash: String,
    _reservation: PendingReservation,
}

impl BcryptVerifyJob {
    fn run(self) -> bool {
        verify(self.password.as_slice(), &self.hash)
    }
}

struct AsyncPasswordJob {
    handle: RefCell<Option<JoinHandle<Zeroizing<Vec<u8>>>>>,
    /// Held until the join copies the worker buffer into a V8 `ArrayBuffer`.
    /// Scrypt keeps this so the derived key stays charged against the pending
    /// budget after the worker returns and until JavaScript receives it.
    reservation: RefCell<Option<PendingReservation>>,
}

/// Worker bytes plus the pending-budget charge that must outlive the worker.
struct ChargedBuffer {
    bytes: Zeroizing<Vec<u8>>,
    reservation: Option<PendingReservation>,
}

impl ChargedBuffer {
    fn empty() -> Self {
        Self {
            bytes: Zeroizing::new(Vec::new()),
            reservation: None,
        }
    }
}

impl<'a> ToV8<'a> for ChargedBuffer {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        mut self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let length = self.bytes.len();
        let bytes = std::mem::take(&mut *self.bytes);
        let view = if length == 0 {
            let buffer = v8::ArrayBuffer::new(scope, 0);
            v8::Uint8Array::new(scope, buffer, 0, 0)
        } else {
            let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
            let store = store.make_shared();
            let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
            v8::Uint8Array::new(scope, buffer, 0, length)
        };
        // The Rust copy now lives in the V8 heap (or was empty). Release the
        // pending charge only after that handoff.
        drop(self.reservation);
        view.map(Into::into)
            .ok_or_else(|| JsErrorBox::generic("failed to allocate password result buffer"))
    }
}

fn password_job(handle: JoinHandle<Zeroizing<Vec<u8>>>) -> AsyncPasswordJob {
    AsyncPasswordJob {
        handle: RefCell::new(Some(handle)),
        reservation: RefCell::new(None),
    }
}

impl Drop for AsyncPasswordJob {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.get_mut().take() {
            handle.abort();
        }
    }
}

impl Resource for AsyncPasswordJob {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vael::crypto::AsyncPassword".into()
    }
}

#[op2]
pub(super) fn op_vael_crypto_pbkdf2<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    algorithm: v8::Local<'s, v8::Value>,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    iterations: v8::Local<'s, v8::Value>,
    length: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let algorithm = algorithm_from(scope, algorithm)?;
        let iterations = read_count(scope, iterations, 1, VAEL_CRYPTO_MAX_PBKDF2_ITERATIONS)?;
        let length = read_count(scope, length, 1, VAEL_CRYPTO_MAX_PBKDF2_OUTPUT_BYTES as u32)?;
        let password = read_secret_input(scope, password, MAX_PBKDF2_INPUT_BYTES)?;
        let salt = read_secret_input(scope, salt, MAX_PBKDF2_INPUT_BYTES)?;
        derive(
            algorithm,
            password.as_slice(),
            salt.as_slice(),
            iterations,
            length as usize,
        )
    })();
    outcome_bytes(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_pbkdf2_async_submit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    algorithm: v8::Local<'s, v8::Value>,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    iterations: v8::Local<'s, v8::Value>,
    length: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        check_executor()?;
        let algorithm = algorithm_from(scope, algorithm)?;
        let iterations = read_count(scope, iterations, 1, VAEL_CRYPTO_MAX_PBKDF2_ITERATIONS)?;
        let length = read_count(scope, length, 1, VAEL_CRYPTO_MAX_PBKDF2_OUTPUT_BYTES as u32)?;
        let budget = {
            let executor = state.borrow::<CryptoExecutor>();
            if executor.handle.is_none() {
                return Err(PasswordError::new(PasswordErrorCode::Internal));
            }
            executor.budget()
        };
        #[cfg(feature = "test-support")]
        let _isolate_probe = ProbeGuard::install(Some(state.borrow::<CryptoExecutor>().probe()));

        let password_length = input_length(scope, password, MAX_PBKDF2_INPUT_BYTES)?;
        let salt_length = input_length(scope, salt, MAX_PBKDF2_INPUT_BYTES)?;
        let pending_bytes = password_length
            .checked_add(salt_length)
            .ok_or_else(|| PasswordError::new(PasswordErrorCode::Busy))?;
        let reservation = budget.reserve_pending(pending_bytes)?;
        let password = read_secret_input(scope, password, MAX_PBKDF2_INPUT_BYTES)?;
        let salt = read_secret_input(scope, salt, MAX_PBKDF2_INPUT_BYTES)?;
        debug_assert_eq!(password.len(), password_length);
        debug_assert_eq!(salt.len(), salt_length);
        let job = Pbkdf2Job {
            password,
            salt,
            _reservation: reservation,
        };

        let join = state.borrow::<CryptoExecutor>().spawn_blocking(move || {
            match job.run(algorithm, iterations, length as usize) {
                Ok(result) => worker_success(&result),
                Err(error) => worker_error(error),
            }
        });
        Ok(state.resource_table.add(password_job(join)))
    })();
    outcome_id(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_bcrypt_hash<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    password: v8::Local<'s, v8::Value>,
    cost: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let cost = read_cost(scope, cost)?;
        let password = read_secret_input(scope, password, MAX_BCRYPT_PASSWORD_BYTES)?;
        hash(password.as_slice(), cost)
    })();
    outcome_string(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_bcrypt_hash_async_submit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    password: v8::Local<'s, v8::Value>,
    cost: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        check_executor()?;
        let cost = read_cost(scope, cost)?;
        let budget = {
            let executor = state.borrow::<CryptoExecutor>();
            if executor.handle.is_none() {
                return Err(PasswordError::new(PasswordErrorCode::Internal));
            }
            executor.budget()
        };
        #[cfg(feature = "test-support")]
        let _isolate_probe = ProbeGuard::install(Some(state.borrow::<CryptoExecutor>().probe()));

        let password_length = input_length(scope, password, MAX_BCRYPT_PASSWORD_BYTES)?;
        let reservation = budget.reserve_pending(password_length)?;
        let password = read_secret_input(scope, password, MAX_BCRYPT_PASSWORD_BYTES)?;
        debug_assert_eq!(password.len(), password_length);
        let job = BcryptHashJob {
            password,
            _reservation: reservation,
        };

        let join = state
            .borrow::<CryptoExecutor>()
            .spawn_blocking(move || match job.run(cost) {
                Ok(hash) => worker_success(hash.as_bytes()),
                Err(error) => worker_error(error),
            });
        Ok(state.resource_table.add(password_job(join)))
    })();
    outcome_id(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_bcrypt_verify<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    password: v8::Local<'s, v8::Value>,
    hash: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let hash = checked_string(hash)?;
        let password_length = input_length(scope, password, usize::MAX)?;
        if hash.length() != BCRYPT_HASH_BYTES || password_length > MAX_BCRYPT_PASSWORD_BYTES {
            return Ok(false);
        }
        let hash = hash.to_rust_string_lossy(scope);
        let password = read_secret_input(scope, password, MAX_BCRYPT_PASSWORD_BYTES)?;
        Ok(verify(password.as_slice(), &hash))
    })();
    outcome_bool(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_bcrypt_verify_async_submit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    password: v8::Local<'s, v8::Value>,
    hash: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        check_executor()?;
        let hash = checked_string(hash)?;
        let password_length = input_length(scope, password, usize::MAX)?;
        if hash.length() != BCRYPT_HASH_BYTES || password_length > MAX_BCRYPT_PASSWORD_BYTES {
            return Ok(VerifyAsync::Immediate(false));
        }
        let hash = hash.to_rust_string_lossy(scope);
        if !is_valid_bcrypt_hash(&hash) {
            return Ok(VerifyAsync::Immediate(false));
        }
        let budget = {
            let executor = state.borrow::<CryptoExecutor>();
            if executor.handle.is_none() {
                return Err(PasswordError::new(PasswordErrorCode::Internal));
            }
            executor.budget()
        };
        #[cfg(feature = "test-support")]
        let _isolate_probe = ProbeGuard::install(Some(state.borrow::<CryptoExecutor>().probe()));

        let reservation = budget.reserve_pending(password_length)?;
        let password = read_secret_input(scope, password, MAX_BCRYPT_PASSWORD_BYTES)?;
        debug_assert_eq!(password.len(), password_length);
        let job = BcryptVerifyJob {
            password,
            hash,
            _reservation: reservation,
        };

        let join = state
            .borrow::<CryptoExecutor>()
            .spawn_blocking(move || worker_success(&[u8::from(job.run())]));
        Ok(VerifyAsync::Job(
            state.resource_table.add(password_job(join)),
        ))
    })();
    match result {
        Ok(VerifyAsync::Immediate(value)) => outcome_bool(scope, Ok(value)),
        Ok(VerifyAsync::Job(id)) => outcome_id(scope, Ok(id)),
        Err(error) => outcome_id(scope, Err(error)),
    }
}

enum VerifyAsync {
    Immediate(bool),
    Job(ResourceId),
}

#[op2]
pub(super) async fn op_vael_crypto_password_async_join(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> ChargedBuffer {
    let (handle, reservation) = {
        let mut state = state.borrow_mut();
        let Ok(job) = state.resource_table.take::<AsyncPasswordJob>(id) else {
            return ChargedBuffer::empty();
        };
        (
            job.handle.borrow_mut().take(),
            job.reservation.borrow_mut().take(),
        )
    };
    let Some(handle) = handle else {
        return ChargedBuffer {
            bytes: Zeroizing::new(Vec::new()),
            reservation,
        };
    };
    #[cfg(feature = "test-support")]
    if let Some(gate) = state
        .borrow()
        .borrow::<CryptoExecutor>()
        .cancellation_gate
        .clone()
    {
        gate.join_started();
    }
    let _abort = AbortOnDrop(handle.abort_handle());
    let bytes = handle.await.unwrap_or_else(|_| Zeroizing::new(Vec::new()));
    ChargedBuffer { bytes, reservation }
}

fn read_scrypt_u32(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<u32, PasswordError> {
    if !value.is_number() {
        return Err(PasswordError::new(PasswordErrorCode::Range));
    }
    let number = value
        .number_value(scope)
        .ok_or_else(|| PasswordError::new(PasswordErrorCode::Range))?;
    if !number.is_finite() || number.trunc() != number || number < 0.0 || number > u32::MAX as f64 {
        return Err(PasswordError::new(PasswordErrorCode::Range));
    }
    Ok(number as u32)
}

fn scrypt_type() -> PasswordError {
    PasswordError::new(PasswordErrorCode::Type)
}

fn scrypt_descriptor_bool(
    scope: &v8::PinScope<'_, '_>,
    descriptor: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, PasswordError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(PasswordError::new(PasswordErrorCode::Internal));
    };
    let Some(value) = descriptor.get(scope, key.into()) else {
        return Err(scrypt_type());
    };
    if !value.is_boolean() {
        return Err(scrypt_type());
    }
    Ok(value.boolean_value(scope))
}

fn scrypt_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    descriptor: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, PasswordError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(PasswordError::new(PasswordErrorCode::Internal));
    };
    match descriptor.has_own_property(scope, key.into()) {
        Some(true) => descriptor
            .get(scope, key.into())
            .map(Some)
            .ok_or_else(scrypt_type),
        Some(false) => Ok(None),
        None => Err(scrypt_type()),
    }
}

/// Read scrypt options from a plain data object.
///
/// Proxies, arrays, iterators, functions, exotic prototypes, symbol keys,
/// non-enumerable keys, accessors, and unknown keys are rejected. Values are
/// taken from own data descriptors, so user getters and Proxy traps never run.
fn scrypt_options(
    scope: &v8::PinScope<'_, '_>,
    options: v8::Local<'_, v8::Value>,
) -> Result<(u8, u32, u32, Option<usize>), PasswordError> {
    if options.is_undefined() {
        return Ok((14, 8, 1, None));
    }
    if !options.is_object() || is_exotic_scrypt_options(options) {
        return Err(scrypt_type());
    }
    let object = v8::Local::<v8::Object>::try_from(options).map_err(|_| scrypt_type())?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(scrypt_type());
    };
    let plain = v8::Object::new(scope);
    let Some(plain_proto) = plain.get_prototype(scope) else {
        return Err(scrypt_type());
    };
    if !prototype.is_null() && prototype != plain_proto {
        return Err(scrypt_type());
    }
    let names = object
        .get_own_property_names(
            scope,
            v8::GetPropertyNamesArgs {
                mode: v8::KeyCollectionMode::OwnOnly,
                property_filter: v8::PropertyFilter::ALL_PROPERTIES,
                index_filter: v8::IndexFilter::IncludeIndices,
                key_conversion: v8::KeyConversionMode::ConvertToString,
            },
        )
        .ok_or_else(scrypt_type)?;
    let mut log_n = 14u8;
    let mut n_log = None;
    let mut r = 8u32;
    let mut p = 1u32;
    let mut maxmem = None;
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(scrypt_type());
        };
        if name_value.is_symbol() {
            return Err(scrypt_type());
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(scrypt_type());
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(scrypt_type());
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(scrypt_type());
        };
        if !scrypt_descriptor_bool(scope, descriptor, "enumerable")? {
            return Err(scrypt_type());
        }
        if scrypt_descriptor_field(scope, descriptor, "get")?.is_some()
            || scrypt_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(scrypt_type());
        }
        let Ok(key) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(scrypt_type());
        };
        let key = key.to_rust_string_lossy(scope);
        let Some(value) = scrypt_descriptor_field(scope, descriptor, "value")? else {
            return Err(scrypt_type());
        };
        // Unknown names are rejected before the undefined skip, so
        // `{ bogus: undefined }` is not a plain omitted option.
        if !matches!(key.as_str(), "logN" | "N" | "r" | "p" | "maxmem") {
            return Err(scrypt_type());
        }
        if value.is_undefined() {
            continue;
        }
        let number = read_scrypt_u32(scope, value)?;
        match key.as_str() {
            "logN" => {
                if number == 0 || number >= 31 {
                    return Err(PasswordError::new(PasswordErrorCode::Range));
                }
                log_n = number as u8;
            }
            "N" => {
                if !number.is_power_of_two() || number <= 1 {
                    return Err(PasswordError::new(PasswordErrorCode::Range));
                }
                n_log = Some(number.trailing_zeros() as u8);
            }
            "r" => {
                if number == 0 {
                    return Err(PasswordError::new(PasswordErrorCode::Range));
                }
                r = number;
            }
            "p" => {
                if number == 0 {
                    return Err(PasswordError::new(PasswordErrorCode::Range));
                }
                p = number;
            }
            "maxmem" => {
                if number == 0
                    || number as usize > vaeljs_std::crypto::scrypt::VAEL_CRYPTO_SCRYPT_MAXMEM
                {
                    return Err(PasswordError::new(PasswordErrorCode::Limit));
                }
                maxmem = Some(number as usize);
            }
            _ => return Err(scrypt_type()),
        }
    }
    if let Some(log_n_from_n) = n_log {
        log_n = log_n_from_n;
    }
    // Own keys are an ASCII allowlist, so an own `@@toStringTag` cannot hide an
    // iterator. `Object.prototype.toString` still reports `[object Object]`
    // after `setPrototypeOf` removes the prototype tag, and this V8 has no
    // `is_array_iterator` / `is_string_iterator` predicate. Constructor name
    // distinguishes array iterators ("Array Iterator") from plain objects even
    // after re-prototyping. String iterators share the "Object" class name; the
    // structured-clone serializer rejects those instance types before it reads
    // properties. Both probes run only after the prototype check and the
    // own-property allowlist. Accessors were already rejected above, and every
    // accepted value is a primitive, so neither probe runs user getters.
    if !plain_constructor_name(scope, object)
        || !structured_clone_accepts_plain_object(scope, object)
    {
        return Err(scrypt_type());
    }
    Ok((log_n, r, p, maxmem))
}

fn run_scrypt(
    password: &[u8],
    salt: &[u8],
    keylen: usize,
    log_n: u8,
    r: u32,
    p: u32,
    maxmem: Option<usize>,
) -> Result<Vec<u8>, PasswordError> {
    vaeljs_std::crypto::scrypt::scrypt_derive(password, salt, keylen, log_n, r, p, maxmem).map_err(
        |error| match error.code() {
            vaeljs_std::crypto::scrypt::ScryptErrorCode::Range => {
                PasswordError::new(PasswordErrorCode::Range)
            }
            vaeljs_std::crypto::scrypt::ScryptErrorCode::Limit => {
                PasswordError::new(PasswordErrorCode::Limit)
            }
            _ => PasswordError::new(PasswordErrorCode::Internal),
        },
    )
}

#[op2]
pub(super) fn op_vael_crypto_scrypt<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    keylen: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let keylen = read_count(scope, keylen, 0, 1024 * 1024)?;
        let (log_n, r, p, maxmem) = scrypt_options(scope, options)?;
        let password = read_secret_input(scope, password, 1024 * 1024)?;
        let salt = read_secret_input(scope, salt, 1024 * 1024)?;
        run_scrypt(
            password.as_slice(),
            salt.as_slice(),
            keylen as usize,
            log_n,
            r,
            p,
            maxmem,
        )
        .map(Zeroizing::new)
    })();
    outcome_bytes(scope, result)
}

#[op2]
pub(super) fn op_vael_crypto_scrypt_async_submit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    keylen: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        check_executor()?;
        let keylen = read_count(scope, keylen, 0, 1024 * 1024)? as usize;
        let (log_n, r, p, maxmem) = scrypt_options(scope, options)?;
        let password_length = input_length(scope, password, 1024 * 1024)?;
        let salt_length = input_length(scope, salt, 1024 * 1024)?;
        let scratch = vaeljs_std::crypto::scrypt::scrypt_scratch_bytes(log_n, r, p, maxmem)
            .map_err(|error| match error.code() {
                vaeljs_std::crypto::scrypt::ScryptErrorCode::Range => {
                    PasswordError::new(PasswordErrorCode::Range)
                }
                vaeljs_std::crypto::scrypt::ScryptErrorCode::Limit => {
                    PasswordError::new(PasswordErrorCode::Limit)
                }
                _ => PasswordError::new(PasswordErrorCode::Internal),
            })?;
        // Charge the password, salt, derived key, the tagged delivery copy that
        // exists beside that key until the worker returns, and the ROMix scratch.
        // `scrypt_derive` borrows the password and salt, so those are not copied
        // again inside the derivation.
        let pending = password_length
            .checked_add(salt_length)
            .and_then(|n| n.checked_add(keylen))
            .and_then(|n| n.checked_add(keylen.saturating_add(1)))
            .and_then(|n| n.checked_add(scratch))
            .ok_or_else(|| PasswordError::new(PasswordErrorCode::Busy))?;
        let budget = state.borrow::<CryptoExecutor>().budget();
        let reservation = budget.reserve_pending(pending)?;
        let password = read_secret_input(scope, password, 1024 * 1024)?;
        let salt = read_secret_input(scope, salt, 1024 * 1024)?;
        let join = state.borrow::<CryptoExecutor>().spawn_blocking(move || {
            match run_scrypt(
                password.as_slice(),
                salt.as_slice(),
                keylen,
                log_n,
                r,
                p,
                maxmem,
            ) {
                Ok(bytes) => {
                    let derived = Zeroizing::new(bytes);
                    worker_success(&derived)
                }
                Err(error) => worker_error(error),
            }
        });
        Ok(state.resource_table.add(AsyncPasswordJob {
            handle: RefCell::new(Some(join)),
            reservation: RefCell::new(Some(reservation)),
        }))
    })();
    outcome_id(scope, result)
}

fn run_hmac_verify(
    algorithm: &str,
    key: &[u8],
    data: &[u8],
    tag: &[u8],
) -> Result<bool, PasswordError> {
    let Some(algorithm) = HmacAlgorithm::parse(algorithm) else {
        return Err(PasswordError::new(PasswordErrorCode::Algorithm));
    };
    let mut mac = HmacHasher::new(algorithm, key)
        .map_err(|_| PasswordError::new(PasswordErrorCode::Limit))?;
    mac.update(data)
        .map_err(|_| PasswordError::new(PasswordErrorCode::Limit))?;
    Ok(mac.verify(tag))
}

#[op2]
pub(super) fn op_vael_crypto_hmac_verify_async_submit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    algorithm: v8::Local<'s, v8::Value>,
    key: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
    tag: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        check_executor()?;
        let algorithm = checked_string(algorithm)?;
        if algorithm.length() > 16 {
            return Err(PasswordError::new(PasswordErrorCode::Algorithm));
        }
        let algorithm = algorithm.to_rust_string_lossy(scope);
        let key_len = input_length(scope, key, MAX_HMAC_KEY_BYTES)?;
        let data_len = input_length(scope, data, VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let tag_len = input_length(scope, tag, 128)?;
        let pending = key_len
            .checked_add(data_len)
            .and_then(|n| n.checked_add(tag_len))
            .ok_or_else(|| PasswordError::new(PasswordErrorCode::Busy))?;
        let budget = state.borrow::<CryptoExecutor>().budget();
        let reservation = budget.reserve_pending(pending)?;
        let key = read_secret_input(scope, key, MAX_HMAC_KEY_BYTES)?;
        let data = read_secret_input(scope, data, VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let tag = read_secret_input(scope, tag, 128)?;
        let join = state.borrow::<CryptoExecutor>().spawn_blocking(move || {
            let _reservation = reservation;
            match run_hmac_verify(&algorithm, key.as_slice(), data.as_slice(), tag.as_slice()) {
                Ok(value) => worker_success(&[u8::from(value)]),
                Err(error) => worker_error(error),
            }
        });
        Ok(state.resource_table.add(password_job(join)))
    })();
    outcome_id(scope, result)
}

fn is_exotic_scrypt_options(value: v8::Local<'_, v8::Value>) -> bool {
    // Pure C++ brand checks, not the prototype chain and not property reads.
    // Re-prototyping a `WeakMap` onto `Object.prototype` or `null` must still
    // fail before prototype or descriptor validation. `v8` 158.1.0 has no
    // `is_array_iterator` / `is_string_iterator` predicates; those brands are
    // rejected later by constructor name and the structured-clone probe, after
    // the own-property allowlist.
    if exotic_value_brand(value) {
        return true;
    }
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return true;
    };
    // Embedder wrappers and objects with internal fields are not plain data.
    object.is_api_wrapper() || object.internal_field_count() > 0
}

fn plain_constructor_name(scope: &v8::PinScope<'_, '_>, object: v8::Local<'_, v8::Object>) -> bool {
    let actual = object.get_constructor_name().to_rust_string_lossy(scope);
    let Some(prototype) = object.get_prototype(scope) else {
        return false;
    };
    let plain = v8::Object::new(scope);
    if prototype.is_null() {
        let null = v8::null(scope);
        if plain.set_prototype(scope, null.into()) != Some(true) {
            return false;
        }
    }
    let expected = plain.get_constructor_name().to_rust_string_lossy(scope);
    actual == expected
}

struct CloneProbe {
    rejected: Rc<Cell<bool>>,
}

impl v8::ValueSerializerImpl for CloneProbe {
    fn throw_data_clone_error<'s>(
        &self,
        _scope: &mut v8::PinScope<'s, '_>,
        _message: v8::Local<'s, v8::String>,
    ) {
        // Record the brand failure without leaving a pending exception. V8
        // still returns `Nothing` from the write after this callback.
        self.rejected.set(true);
    }
}

fn structured_clone_accepts_plain_object(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
) -> bool {
    let rejected = Rc::new(Cell::new(false));
    let serializer = v8::ValueSerializer::new(
        scope,
        Box::new(CloneProbe {
            rejected: Rc::clone(&rejected),
        }),
    );
    let wrote = serializer.write_value(scope.get_current_context(), object.into());
    !rejected.get() && wrote == Some(true)
}

fn exotic_value_brand(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
        || value.is_array()
        || value.is_array_buffer()
        || value.is_shared_array_buffer()
        || value.is_array_buffer_view()
        || value.is_data_view()
        || value.is_typed_array()
        || value.is_date()
        || value.is_reg_exp()
        || value.is_map()
        || value.is_set()
        || value.is_weak_map()
        || value.is_weak_set()
        || value.is_weak_ref()
        || value.is_map_iterator()
        || value.is_set_iterator()
        || value.is_promise()
        || value.is_function()
        || value.is_async_function()
        || value.is_generator_function()
        || value.is_generator_object()
        || value.is_arguments_object()
        || value.is_native_error()
        || value.is_string_object()
        || value.is_number_object()
        || value.is_boolean_object()
        || value.is_symbol_object()
        || value.is_big_int_object()
        || value.is_module_namespace_object()
        || value.is_wasm_memory_object()
        || value.is_wasm_module_object()
        || value.is_wasm_null()
        || value.is_external()
}

#[cfg(test)]
mod tests {
    use super::super::MAX_PENDING_ASYNC_BYTES;
    use super::super::MAX_PENDING_ASYNC_JOBS;
    use super::*;

    // Unit test: zeroizing copy guard on short copies and over-limit inputs.
    #[test]
    fn zeroizing_copy_rejects_a_short_copy_and_an_over_limit_length() {
        let error = copy_zeroizing(8, 8, PasswordErrorCode::Detached, |_| 7).unwrap_err();
        assert_eq!(error.code(), PasswordErrorCode::Detached);

        let error = copy_zeroizing(9, 8, PasswordErrorCode::Detached, |_| 9).unwrap_err();
        assert_eq!(error.code(), PasswordErrorCode::Limit);

        let bytes = copy_zeroizing(4, 4, PasswordErrorCode::Detached, |destination| {
            destination.copy_from_slice(b"test");
            4
        })
        .unwrap();
        assert_eq!(bytes.as_slice(), b"test");
    }

    // Unit test: JS adapter error code and class mapping.
    #[test]
    fn error_codes_are_stable_and_never_echo_input() {
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Algorithm)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_ALGORITHM")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Limit).code().as_str(),
            Some("VAEL_CRYPTO_LIMIT")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Busy).code().as_str(),
            Some("VAEL_CRYPTO_BUSY")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::NoExecutor)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_NO_EXECUTOR")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Random)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_RANDOM")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Detached)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_DETACHED")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Internal)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_INTERNAL")
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Type).code().as_str(),
            None
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Range).code().as_str(),
            None
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Type)
                .code()
                .js_class(),
            "TypeError"
        );
        assert_eq!(
            PasswordError::new(PasswordErrorCode::Range)
                .code()
                .js_class(),
            "RangeError"
        );
        for code in [
            PasswordErrorCode::Algorithm,
            PasswordErrorCode::Limit,
            PasswordErrorCode::Busy,
            PasswordErrorCode::NoExecutor,
            PasswordErrorCode::Random,
            PasswordErrorCode::Detached,
            PasswordErrorCode::Shared,
            PasswordErrorCode::Internal,
            PasswordErrorCode::Type,
            PasswordErrorCode::Range,
        ] {
            let message = PasswordError::new(code).message();
            assert!(!message.is_empty());
            assert!(!message.contains('\u{0}'));
        }
    }

    // Unit test: password job admission into shared Budget.
    #[test]
    fn pending_budget_counts_password_jobs_to_the_shared_cap_and_releases() {
        let budget = std::sync::Arc::new(super::super::Budget::default());
        let mut reservations = Vec::new();
        for _ in 0..MAX_PENDING_ASYNC_JOBS {
            reservations.push(budget.reserve_pending(1).unwrap());
        }
        {
            let state = budget.lock();
            assert_eq!(state.pending_jobs, MAX_PENDING_ASYNC_JOBS);
            assert_eq!(state.pending_bytes, MAX_PENDING_ASYNC_JOBS);
        }
        let error = match budget.reserve_pending(0) {
            Ok(_) => panic!("an over-cap reservation must fail"),
            Err(error) => error,
        };
        assert_eq!(error.code(), HashErrorCode::Busy);
        drop(reservations);
        let state = budget.lock();
        assert_eq!(state.pending_jobs, 0);
        assert_eq!(state.pending_bytes, 0);
    }

    // Unit test: documented budget/bound constant values.
    #[test]
    fn shared_budget_constants_are_the_documented_values() {
        assert_eq!(MAX_PENDING_ASYNC_JOBS, 64);
        assert_eq!(MAX_PENDING_ASYNC_BYTES, 80 * 1024 * 1024);
        assert_eq!(MIN_BCRYPT_COST, 4);
        assert_eq!(MAX_BCRYPT_COST, 16);
        assert_eq!(DEFAULT_BCRYPT_COST, 10);
        assert_eq!(MAX_BCRYPT_PASSWORD_BYTES, 72);
        assert_eq!(
            vaeljs_std::crypto::password::MAX_PBKDF2_ITERATIONS,
            10_000_000
        );
        assert_eq!(
            vaeljs_std::crypto::password::MAX_PBKDF2_OUTPUT_BYTES,
            1024 * 1024
        );
        assert_eq!(VAEL_CRYPTO_MAX_PBKDF2_ITERATIONS, 1_000_000);
        assert_eq!(VAEL_CRYPTO_MAX_PBKDF2_OUTPUT_BYTES, 1024);
    }
}
