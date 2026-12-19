//! V8 host bindings and native module registration for `node:*` compatibility modules.
//!
//! All pure logic resides in [`vaeljs_node_core`]; this module provides the
//! `deno_core` ops (synchronous and Tokio `spawn_blocking` / `time::sleep` async
//! ops), evaluates [`vaeljs_node_core::NODE_COMPAT_CORE_FACTORY_SOURCE`], and eagerly
//! registers the canonical `node:*` ESM facades in the V8 module map.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
use std::time::Instant;
use std::time::{Duration, SystemTime};

#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
use crate::node_ffi::{
    op_node_ffi_call, op_node_ffi_callback_check, op_node_ffi_callback_ref,
    op_node_ffi_callback_unref, op_node_ffi_check_access, op_node_ffi_close,
    op_node_ffi_export_bytes, op_node_ffi_get_raw_pointer, op_node_ffi_open, op_node_ffi_read,
    op_node_ffi_register_callback, op_node_ffi_suffix, op_node_ffi_symbol,
    op_node_ffi_to_array_buffer, op_node_ffi_to_string, op_node_ffi_unregister_callback,
    op_node_ffi_write,
};
use crate::node_vm::{
    op_node_vm_call, op_node_vm_check, op_node_vm_compile_function, op_node_vm_run,
};
use deno_core::ExternalOpsTracker;
use deno_core::FastStaticString;
use deno_core::JsBuffer;
use deno_core::JsRuntime;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToJsBuffer;
use deno_core::V8CrossThreadTaskSpawner;
use deno_core::ascii_str;
use deno_core::op2;
use deno_core::v8;
use deno_error::AdditionalProperties;
use deno_error::JsErrorClass;
use deno_error::PropertyValue;
use serde::{Deserialize, Serialize};
#[cfg(any(
    feature = "npm",
    all(feature = "vael-fetch", not(target_arch = "wasm32"))
))]
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::{Notify, Semaphore};
use vaeljs_node_core::buffer::{
    Base64BoundedDecoder, Encoding, MAX_DECODE_INPUT_BYTES, MAX_STRING_LENGTH, Utf8Validator,
    base64_bounded_scan_budget, byte_length as buf_byte_length, decode as buf_decode,
    encode_output_estimate, try_encode as buf_try_encode, utf8_lossy_lengths, utf16le_units,
};
use vaeljs_node_core::child_process::{
    ChildBufferReservation, DEFAULT_MAX_BUFFER, MAX_MAX_BUFFER, SpawnOptions, StdioMode,
    spawn_sync_with_budget,
};
use vaeljs_node_core::crypto::cipher::{
    CipherBudget, CipherDirection, CipherError, CipherErrorCode, CipherLimits, CipherTable,
    MAX_OPEN_CIPHER_BYTES, SymmetricAlgorithm,
};
use vaeljs_node_core::crypto::envelope::{EnvelopeErrorCode, random_bytes, random_int};
use vaeljs_node_core::crypto::hash::{DigestState, HashAlgorithm, HmacAlgorithm, MAX_OPEN_DIGESTS};
use vaeljs_node_core::crypto::hkdf::{HkdfError, HkdfErrorCode, hkdf as core_hkdf};
use vaeljs_node_core::crypto::password::pbkdf2_zeroizing as core_pbkdf2_zeroizing;
use vaeljs_node_core::crypto::scrypt::{
    ScryptError, ScryptErrorCode, scrypt_derive as core_scrypt_derive,
};
use vaeljs_node_core::fs::{
    CopyOptions, CpOptions, FdTable, FsErrorCode, FsNativeWatch, FsStatFs, ReadOptions,
    RemoveOptions, SymlinkKind, WriteOptions, access, chmod, chmod_checked_nofollow, chown,
    chown_checked_nofollow, copy_file, copy_file_checked_nofollow, cp, exists, lchmod, lchown,
    link, link_checked_nofollow, lstat, lutimes, mkdir_checked_nofollow, mkdir_with_mode,
    open_flag_constants, parse_open_flags, read_dir, read_dir_checked_nofollow, read_dir_recursive,
    read_dir_recursive_checked_nofollow, read_file, read_file_checked_nofollow, readlink, realpath,
    remove, remove_checked_nofollow, rename, rename_checked_nofollow, stat, stat_checked_nofollow,
    statfs, symlink, symlink_checked_nofollow, truncate, truncate_checked_nofollow,
    unlink_checked_nofollow, utimes, utimes_checked_nofollow, write_file_checked_nofollow,
    write_file_with_creation_mode,
};
#[cfg(feature = "npm")]
use vaeljs_node_core::helpers::NPM_VIRTUAL_AGGREGATE_READ_BYTES;
use vaeljs_node_core::helpers::{
    DEFAULT_MAX_FS_READ_BYTES, fs_error_code_str, mkdtemp, mkdtemp_checked, mkstemp,
    mkstemp_checked, node_error_code_str, random_uuid, timing_safe_equal,
};
use vaeljs_node_core::os::{
    arch as os_arch, available_parallelism, cpu_infos as os_cpu_infos, cpus_count, dev_null,
    endianness, eol, freemem as os_freemem, get_priority as os_get_priority, homedir,
    homedir_with_lookup, hostname, loadavg as os_loadavg, machine,
    network_interfaces_grouped as os_network_interfaces_grouped, os_type, platform as os_platform,
    release as os_release, set_priority as os_set_priority, tmpdir, tmpdir_with_lookup,
    totalmem as os_totalmem, uptime as os_uptime, user_info as os_user_info, version as os_version,
};
use vaeljs_node_core::path::{
    MAX_AGGREGATE_PATH_BYTES, MAX_SINGLE_PATH_BYTES, ParsedPath, Style, basename, delimiter,
    dirname, extname, format, is_absolute, join, matches_glob, normalize, parse,
    relative_with_cwd_and_env, resolve_with_env_lookup, sep, to_namespaced_path_with_cwd_and_env,
};
use vaeljs_node_core::process::{
    chdir, constrained_memory as process_constrained_memory, cwd, egid as process_egid,
    env_entries, env_get, euid as process_euid, exec_path, gid as process_gid,
    groups as process_groups, hrtime_nanos, hrtime_parts,
    identity_available as process_identity_available, initgroups as process_initgroups,
    kill as process_kill_fn, pid, ppid as process_ppid, resident_bytes as process_resident_bytes,
    resource_usage as process_resource_usage, setegid as process_setegid,
    seteuid as process_seteuid, setgid as process_setgid, setgid_by_name as process_setgid_by_name,
    setgroups as process_setgroups, setuid as process_setuid,
    setuid_by_name as process_setuid_by_name, thread_cpu_times as process_thread_cpu_times,
    uid as process_uid, umask_for_role as process_umask_for_role_fn, write_stderr, write_stdout,
};
use vaeljs_node_core::sea::SeaAssets;
use vaeljs_node_core::url::{
    domain_to_ascii, domain_to_unicode, file_url_to_path_bytes_with_windows,
    file_url_to_path_with_windows, path_to_file_url_with_windows,
};
use vaeljs_node_core::zlib::{
    CompressOptions, InflateOptions, ZlibStreamKind, ZlibStreamOptions, ZlibStreamTable,
    brotli_compress_with as zlib_brotli_compress_with,
    brotli_decompress_with_consumed as zlib_brotli_decompress_with_consumed, crc32 as zlib_crc32,
    deflate_raw_with as zlib_deflate_raw_with, deflate_with as zlib_deflate_with,
    gunzip_with_consumed as zlib_gunzip_with_consumed, gzip_with as zlib_gzip_with,
    inflate_raw_with_consumed as zlib_inflate_raw_with_consumed,
    inflate_with_consumed as zlib_inflate_with_consumed,
    unzip_with_consumed as zlib_unzip_with_consumed, zstd_compress_with as zlib_zstd_compress_with,
    zstd_decompress_with_consumed as zlib_zstd_decompress_with_consumed,
};
use vaeljs_node_core::{NodeCoreError, NodeCoreErrorCode};
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
use vaeljs_std::fetch::{
    DEFAULT_TIMEOUT, FetchBody, FetchBodyReader, FetchCancelToken, FetchError, FetchMemoryBudget,
    FetchOptions, MAX_REQUEST_BODY_BYTES, MAX_REQUEST_HEADER_BYTES, MAX_REQUEST_HEADERS,
    RedirectPolicy, fetch_stream_open_with_budget,
};
use zeroize::Zeroizing;

use crate::node_dgram::{
    NodeDgramState, op_node_dgram_address, op_node_dgram_bind, op_node_dgram_close,
    op_node_dgram_connect, op_node_dgram_create, op_node_dgram_disconnect, op_node_dgram_ip_family,
    op_node_dgram_lookup, op_node_dgram_membership, op_node_dgram_option, op_node_dgram_recv,
    op_node_dgram_send, op_node_dgram_source_specific_membership, op_node_dgram_try_send,
};
use crate::node_net_tls_dns::{
    NodeNetState, op_node_dns_cancel_query, op_node_dns_get_servers, op_node_dns_lookup,
    op_node_dns_lookup_service, op_node_dns_udp_query, op_node_net_ip_in_range,
    op_node_net_ip_in_subnet, op_node_net_is_ip, op_node_net_server_accept,
    op_node_net_server_address, op_node_net_server_close, op_node_net_socket_address,
    op_node_net_socket_destroy, op_node_net_socket_end, op_node_net_socket_read,
    op_node_net_socket_reset, op_node_net_socket_set_keepalive, op_node_net_socket_set_nodelay,
    op_node_net_socket_write, op_node_net_tcp_connect, op_node_net_tcp_listen,
    op_node_net_unix_connect, op_node_net_unix_listen, op_node_tls_accept, op_node_tls_close,
    op_node_tls_connect, op_node_tls_end, op_node_tls_get_alpn_protocol,
    op_node_tls_get_authorized, op_node_tls_get_cipher, op_node_tls_get_ephemeral_key_info,
    op_node_tls_get_own_certificate, op_node_tls_get_peer_certificate,
    op_node_tls_get_peer_certificate_chain, op_node_tls_get_protocol, op_node_tls_get_servername,
    op_node_tls_get_session, op_node_tls_is_session_reused, op_node_tls_listen,
    op_node_tls_parse_certificate, op_node_tls_read, op_node_tls_root_certificates,
    op_node_tls_server_address, op_node_tls_server_close, op_node_tls_socket_address,
    op_node_tls_upgrade, op_node_tls_validate_secure_context, op_node_tls_write,
    op_node_tty_isatty,
};
use crate::runtime::ProcessExitState;

mod clone;
mod heap;
#[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
pub(crate) mod sqlite;
use clone::{op_node_v8_clone, op_node_v8_reader, op_node_v8_writer};
use heap::{op_node_v8_code, op_node_v8_heap, op_node_v8_spaces};

const MAX_CHILD_ARGS: usize = 4096;
const MAX_CHILD_ENV: usize = 4096;
const MAX_OPEN_NODE_CIPHERS: usize = 1024;
const MAX_OPEN_TIMERS: usize = 4096;
const MAX_OPEN_WATCHERS: usize = 64;
const WATCH_POLL_INTERVAL_MS: u64 = 50;
const MAX_WATCH_DEPTH: usize = 64;
const MAX_WATCH_ENTRIES: usize = 10_000;
const MAX_SAFE_INT_F64: f64 = 9_007_199_254_740_991.0;

/// Per-runtime ownership of `process.env` and worker-only process methods.
///
/// The main thread reads the live process environment (`env: None`). A worker
/// runtime owns a private snapshot (`env: Some`) so writes in the worker and in
/// its parent stay local, matching Node's "`process.env` is a copy" worker
/// semantics.
#[derive(Default)]
pub(crate) struct NodeProcessState {
    env: Option<HashMap<String, String>>,
    pub(crate) is_worker: bool,
    /// Raw-mode stream acquisitions held by this isolate (SEC-H3), mapping
    /// each fd to this isolate's stream count. This isolate holds exactly
    /// one global raw-mode lease per fd (acquired on the `0 -> 1`
    /// transition), regardless of how many streams share the fd, so
    /// closing one stream never restores the terminal while another in
    /// this isolate still needs raw mode. Released on Drop so a sibling
    /// isolate's raw mode is never disturbed.
    pub(crate) raw_mode_fds: std::collections::HashMap<i32, usize>,
}

impl NodeProcessState {
    /// Releases the one global lease held by this isolate for each fd
    /// (idempotent), once per fd with a positive stream count.
    pub(crate) fn release_raw_mode_leases(&mut self) {
        for (fd, count) in std::mem::take(&mut self.raw_mode_fds) {
            if count > 0 {
                vaeljs_node_core::tty::release_raw_mode_lease(fd);
            }
        }
    }
}

impl Drop for NodeProcessState {
    fn drop(&mut self) {
        self.release_raw_mode_leases();
    }
}

fn process_is_worker(state: &OpState) -> bool {
    state
        .try_borrow::<NodeProcessState>()
        .is_some_and(|process| process.is_worker)
        || crate::worker_threads::is_worker()
}

fn worker_unsupported(message: &'static str) -> NodeOpError {
    NodeOpError::new(
        "TypeError",
        Some("ERR_WORKER_UNSUPPORTED_OPERATION"),
        message,
    )
}

/// Validates a JS-number fd without i32 wraparound (SEC-C1).
fn validated_tty_fd(fd: f64) -> Option<i32> {
    if !fd.is_finite() || fd.fract() != 0.0 || fd < 0.0 || fd > f64::from(i32::MAX) {
        return None;
    }
    Some(fd as i32)
}

/// Whether a custom embedder sink/capture owns this standard descriptor,
/// in which case host tty operations on it must be refused (SEC-C1).
fn tty_fd_blocked_by_custom_io(state: &OpState, fd: i32) -> bool {
    match fd {
        0 => state
            .try_borrow::<vaeljs_builtins::stdio::Stdin>()
            .is_some_and(|stdin| !stdin.is_host_stdin()),
        1 => state
            .try_borrow::<crate::host_bridge::HostIoSinks>()
            .is_some_and(|sinks| sinks.stdout.is_some()),
        2 => state
            .try_borrow::<crate::host_bridge::HostIoSinks>()
            .is_some_and(|sinks| sinks.stderr.is_some()),
        _ => false,
    }
}

#[derive(Debug)]
pub(crate) struct NodeOpError {
    class: &'static str,
    code: Option<&'static str>,
    message: String,
    #[cfg(feature = "node-sqlite")]
    errcode: Option<i32>,
    #[cfg(feature = "node-sqlite")]
    errstr: Option<String>,
}

impl NodeOpError {
    pub(crate) fn new(
        class: &'static str,
        code: Option<&'static str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            class,
            code,
            message: message.into(),
            #[cfg(feature = "node-sqlite")]
            errcode: None,
            #[cfg(feature = "node-sqlite")]
            errstr: None,
        }
    }

    #[cfg(feature = "node-sqlite")]
    pub(crate) fn with_sqlite(mut self, errcode: Option<i32>, errstr: Option<String>) -> Self {
        self.errcode = errcode;
        self.errstr = errstr;
        self
    }

    fn type_err(message: impl Into<String>) -> Self {
        Self::new("TypeError", None, message)
    }

    fn range_err(code: Option<&'static str>, message: impl Into<String>) -> Self {
        Self::new("RangeError", code, message)
    }

    fn from_core(err: NodeCoreError) -> Self {
        let code = node_error_code_str(&err);
        let class = match err.code() {
            NodeCoreErrorCode::InputTooLarge | NodeCoreErrorCode::OutputTooLarge => "RangeError",
            NodeCoreErrorCode::InvalidEncoding
            | NodeCoreErrorCode::InvalidUrl
            | NodeCoreErrorCode::InvalidUrlScheme
            | NodeCoreErrorCode::InvalidFileUrlHost
            | NodeCoreErrorCode::InvalidFileUrlPath => "TypeError",
            _ => "Error",
        };
        Self::new(class, Some(code), err.to_string())
    }

    fn from_fs(err: vaeljs_node_core::fs::FsError) -> Self {
        let code = fs_error_code_str(&err);
        Self::new("Error", Some(code), err.to_string())
    }

    fn from_cipher(err: CipherError) -> Self {
        // Node-surface cipher failures use Node's `ERR_*` codes (the
        // `VAEL_CRYPTO_*` spellings remain on the `vael:crypto` surface).
        let (class, code): (&'static str, Option<&'static str>) = match err.code() {
            CipherErrorCode::Algorithm => ("Error", Some("ERR_CRYPTO_UNKNOWN_CIPHER")),
            CipherErrorCode::Key => ("Error", Some("ERR_CRYPTO_INVALID_KEYLEN")),
            CipherErrorCode::Iv => ("Error", Some("ERR_CRYPTO_INVALID_IV")),
            CipherErrorCode::Tag | CipherErrorCode::MissingTag => {
                ("Error", Some("ERR_CRYPTO_INVALID_AUTH_TAG"))
            }
            CipherErrorCode::Authentication => ("Error", None),
            CipherErrorCode::Padding => ("Error", Some("ERR_OSSL_BAD_DECRYPT")),
            CipherErrorCode::State | CipherErrorCode::Closed | CipherErrorCode::Unsupported => {
                ("Error", Some("ERR_CRYPTO_INVALID_STATE"))
            }
            CipherErrorCode::Limit => ("RangeError", Some("ERR_OUT_OF_RANGE")),
            CipherErrorCode::TooManyObjects => ("RangeError", Some("ERR_CRYPTO_TOO_MANY_OBJECTS")),
            CipherErrorCode::Busy => ("RangeError", Some("ERR_CRYPTO_BUSY")),
            _ => ("Error", Some(err.code().as_str())),
        };
        let message = if err.code() == CipherErrorCode::Authentication {
            "Unsupported state or unable to authenticate data"
        } else {
            err.message()
        };
        Self::new(class, code, message)
    }

    fn from_scrypt(err: ScryptError) -> Self {
        let (class, code) = match err.code() {
            ScryptErrorCode::Range => ("RangeError", Some("ERR_OUT_OF_RANGE")),
            ScryptErrorCode::Limit => ("RangeError", err.code().as_str()),
            ScryptErrorCode::Internal | _ => ("Error", err.code().as_str()),
        };
        Self::new(class, code, err.message())
    }

    fn from_hkdf(err: HkdfError) -> Self {
        let (class, code) = match err.code() {
            HkdfErrorCode::Range => ("RangeError", Some("ERR_OUT_OF_RANGE")),
            HkdfErrorCode::Limit => ("RangeError", err.code().as_str()),
            HkdfErrorCode::Internal | _ => ("Error", err.code().as_str()),
        };
        Self::new(class, code, err.message())
    }
}

impl std::fmt::Display for NodeOpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NodeOpError {}

impl JsErrorClass for NodeOpError {
    fn get_class(&self) -> Cow<'static, str> {
        Cow::Borrowed(self.class)
    }

    fn get_message(&self) -> Cow<'static, str> {
        Cow::Owned(self.message.clone())
    }

    fn get_additional_properties(&self) -> AdditionalProperties {
        let mut properties: Vec<(Cow<'static, str>, PropertyValue)> = Vec::new();
        if let Some(code) = self.code {
            properties.push((
                Cow::Borrowed("code"),
                PropertyValue::String(Cow::Borrowed(code)),
            ));
        }
        #[cfg(feature = "node-sqlite")]
        if let Some(errcode) = self.errcode {
            properties.push((
                Cow::Borrowed("errcode"),
                PropertyValue::Number(f64::from(errcode)),
            ));
        }
        #[cfg(feature = "node-sqlite")]
        if let Some(errstr) = &self.errstr {
            properties.push((
                Cow::Borrowed("errstr"),
                PropertyValue::String(Cow::Owned(errstr.clone())),
            ));
        }
        Box::new(properties.into_iter())
    }

    fn get_ref(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }
}

struct NodeDigestResource(RefCell<Option<DigestState>>);

impl Resource for NodeDigestResource {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed("NodeDigestResource")
    }
}

/// Per-isolate virtual file descriptor table (`MAX_OPEN_FDS = 256`), closed
/// automatically when `OpState` drops.
// The shared `FdTable` carries its own per-descriptor locks (NFS-06), so
// engine ops hold only an `Arc` clone and never a table mutex across a
// blocking syscall.
struct NodeFdTable(Arc<FdTable>);

impl Default for NodeFdTable {
    fn default() -> Self {
        Self(Arc::new(FdTable::default()))
    }
}

/// Per-isolate bounded cipher table (`MAX_OPEN_CIPHERS = 1024`), zeroizing all
/// keys and buffered plaintext/AAD on finalize or isolate drop.
struct NodeCipherTable(CipherTable);

impl Default for NodeCipherTable {
    fn default() -> Self {
        Self(CipherTable::new(
            CipherLimits::default(),
            Arc::new(CipherBudget::with_limits(
                MAX_OPEN_NODE_CIPHERS,
                MAX_OPEN_CIPHER_BYTES,
            )),
        ))
    }
}

/// Per-isolate bounded timer table (`MAX_OPEN_TIMERS = 4096`) backed by Tokio.
struct TimerEntry {
    cancel: Arc<Notify>,
    cancelled: Arc<AtomicBool>,
}

struct NodeTimerTable {
    entries: HashMap<u32, TimerEntry>,
    next_id: u32,
}

impl Default for NodeTimerTable {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 1,
        }
    }
}

impl NodeTimerTable {
    fn create(&mut self) -> Result<u32, NodeOpError> {
        if self.entries.len() >= MAX_OPEN_TIMERS {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                format!("too many active timers (limit {MAX_OPEN_TIMERS})"),
            ));
        }
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            // NTIM-20: ids must stay inside the signed `#[smi]` range the
            // wait/cancel ops accept; wrap at 2^31-1 (collision-scanned)
            // instead of growing into wrapped negatives after ~2^31 timers.
            if self.next_id == 0 || self.next_id > 2_147_483_647 {
                self.next_id = 1;
            }
            if candidate != 0
                && candidate <= 2_147_483_647
                && !self.entries.contains_key(&candidate)
            {
                self.entries.insert(
                    candidate,
                    TimerEntry {
                        cancel: Arc::new(Notify::new()),
                        cancelled: Arc::new(AtomicBool::new(false)),
                    },
                );
                return Ok(candidate);
            }
            if self.next_id == start {
                return Err(NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    "too many active timers",
                ));
            }
        }
    }

    fn cancel(&mut self, id: u32) {
        if let Some(entry) = self.entries.remove(&id) {
            entry.cancelled.store(true, Ordering::Release);
            entry.cancel.notify_waiters();
        }
    }
}

impl Drop for NodeTimerTable {
    fn drop(&mut self) {
        for (_, entry) in self.entries.drain() {
            entry.cancelled.store(true, Ordering::Release);
            entry.cancel.notify_waiters();
        }
    }
}

/// Per-isolate and shared worker-tree active WHATWG `fetch()` streaming state.
pub(crate) const MAX_WEB_FETCH_NATIVE_BYTES: usize = 64 * 1024 * 1024;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_WEB_FETCH_ACTIVE_JOBS: usize = 32;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_WEB_FETCH_QUEUED_JOBS: usize = 64;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const MAX_OPEN_WEB_FETCH_STREAMS: usize = 64;
#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
const WEB_FETCH_CHUNK_BYTES: usize = 64 * 1024;

/// Shared aggregate byte budget spanning a runtime and all workers in its tree.
#[derive(Debug)]
#[cfg_attr(
    not(all(feature = "vael-fetch", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) struct WebFetchTreeBudget {
    max_bytes: usize,
    used_bytes: Mutex<usize>,
}

impl WebFetchTreeBudget {
    pub(crate) fn new(max_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            max_bytes,
            used_bytes: Mutex::new(0),
        })
    }

    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    fn try_reserve(&self, bytes: usize) -> bool {
        let mut guard = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        let Some(next) = guard.checked_add(bytes) else {
            return false;
        };
        if next > self.max_bytes {
            return false;
        }
        *guard = next;
        true
    }

    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    fn release(&self, bytes: usize) {
        let mut guard = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        *guard = guard.saturating_sub(bytes);
    }

    #[cfg(all(test, feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(crate) fn used_bytes(&self) -> usize {
        *self.used_bytes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Debug)]
struct WebFetchByteBudget {
    local_limit: usize,
    local_used: Mutex<usize>,
    tree: Option<Arc<WebFetchTreeBudget>>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl vaeljs_std::fetch::FetchMemoryBudget for WebFetchByteBudget {
    fn try_reserve(&self, bytes: usize) -> bool {
        if bytes == 0 {
            return true;
        }
        if let Some(tree) = &self.tree
            && !tree.try_reserve(bytes)
        {
            return false;
        }
        let mut local = self.local_used.lock().unwrap_or_else(|e| e.into_inner());
        let Some(next) = local.checked_add(bytes) else {
            drop(local);
            if let Some(tree) = &self.tree {
                tree.release(bytes);
            }
            return false;
        };
        if next > self.local_limit {
            drop(local);
            if let Some(tree) = &self.tree {
                tree.release(bytes);
            }
            return false;
        }
        *local = next;
        true
    }

    fn release(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        {
            let mut local = self.local_used.lock().unwrap_or_else(|e| e.into_inner());
            *local = local.saturating_sub(bytes);
        }
        if let Some(tree) = &self.tree {
            tree.release(bytes);
        }
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl WebFetchByteBudget {
    fn new(local_limit: usize, tree: Option<Arc<WebFetchTreeBudget>>) -> Arc<Self> {
        Arc::new(Self {
            local_limit: local_limit.min(MAX_WEB_FETCH_NATIVE_BYTES),
            local_used: Mutex::new(0),
            tree,
        })
    }

    fn reserve(self: &Arc<Self>, bytes: usize) -> Result<WebFetchByteReservation, NodeOpError> {
        if bytes > 0 && !self.try_reserve(bytes) {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                "fetch native memory budget exceeded",
            ));
        }
        Ok(WebFetchByteReservation {
            budget: Arc::clone(self),
            bytes,
        })
    }

    #[cfg(test)]
    fn used_bytes(&self) -> usize {
        *self.local_used.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct WebFetchByteReservation {
    budget: Arc<WebFetchByteBudget>,
    bytes: usize,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for WebFetchByteReservation {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.budget.release(self.bytes);
            self.bytes = 0;
        }
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct QueuedWebFetchPayload {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    redirect: RedirectPolicy,
    _reservation: WebFetchByteReservation,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct PendingWebFetch {
    cancel: FetchCancelToken,
    payload: Mutex<Option<QueuedWebFetchPayload>>,
    aborted: AtomicBool,
    notify: Notify,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl PendingWebFetch {
    fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        self.cancel.cancel();
        let _ = self
            .payload
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.notify.notify_waiters();
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct OpenWebFetchStream {
    cancel: FetchCancelToken,
    deadline: Instant,
    reader: Mutex<Option<FetchBodyReader>>,
    aborted: AtomicBool,
    reading: AtomicBool,
    read_notify: Notify,
    reaper_abort: Mutex<Option<tokio::task::AbortHandle>>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl OpenWebFetchStream {
    fn disarm_reaper(&self) {
        if let Some(handle) = self
            .reaper_abort
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.abort();
        }
    }

    fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        self.cancel.cancel();
        self.disarm_reaper();
        if let Ok(mut guard) = self.reader.try_lock() {
            *guard = None;
        }
        self.read_notify.notify_waiters();
    }

    fn is_expired_at(&self, now: Instant) -> bool {
        now >= self.deadline
            || self
                .reader
                .try_lock()
                .ok()
                .is_some_and(|g| g.as_ref().is_some_and(FetchBodyReader::is_expired))
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for OpenWebFetchStream {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.disarm_reaper();
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Default)]
struct WebFetchSharedInner {
    closed: bool,
    opens: HashMap<u32, Arc<PendingWebFetch>>,
    streams: HashMap<u32, Arc<OpenWebFetchStream>>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct WebFetchActiveJobGuard {
    shared: Arc<WebFetchShared>,
    _permit: OwnedSemaphorePermit,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for WebFetchActiveJobGuard {
    fn drop(&mut self) {
        self.shared.active_jobs.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct WebFetchQueuedJobGuard {
    shared: Arc<WebFetchShared>,
    _permit: OwnedSemaphorePermit,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for WebFetchQueuedJobGuard {
    fn drop(&mut self) {
        self.shared.queued_jobs.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Snapshot of runtime WHATWG `fetch()` native resources for accounting checks.
#[cfg(all(test, feature = "vael-fetch", not(target_arch = "wasm32")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WebFetchStats {
    pub(crate) active_jobs: usize,
    pub(crate) queued_jobs: usize,
    pub(crate) open_streams: usize,
    pub(crate) retained_bytes: usize,
    pub(crate) tree_retained_bytes: usize,
    pub(crate) local_limit: usize,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
pub(crate) struct WebFetchShared {
    active_sem: Arc<Semaphore>,
    queued_sem: Arc<Semaphore>,
    active_jobs: AtomicUsize,
    queued_jobs: AtomicUsize,
    byte_budget: Arc<WebFetchByteBudget>,
    inner: Mutex<WebFetchSharedInner>,
    #[cfg(test)]
    stream_deadline_override_ms: std::sync::atomic::AtomicU64,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl WebFetchShared {
    fn new(local_limit: usize, tree_budget: Option<Arc<WebFetchTreeBudget>>) -> Arc<Self> {
        Arc::new(Self {
            active_sem: Arc::new(Semaphore::new(MAX_WEB_FETCH_ACTIVE_JOBS)),
            queued_sem: Arc::new(Semaphore::new(MAX_WEB_FETCH_QUEUED_JOBS)),
            active_jobs: AtomicUsize::new(0),
            queued_jobs: AtomicUsize::new(0),
            byte_budget: WebFetchByteBudget::new(local_limit, tree_budget),
            inner: Mutex::new(WebFetchSharedInner::default()),
            #[cfg(test)]
            stream_deadline_override_ms: std::sync::atomic::AtomicU64::new(0),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_stream_deadline_override_for_test(&self, ms: u64) {
        self.stream_deadline_override_ms
            .store(ms, Ordering::Release);
    }

    fn effective_timeout(&self) -> Duration {
        #[cfg(test)]
        {
            let override_ms = self.stream_deadline_override_ms.load(Ordering::Acquire);
            if override_ms > 0 {
                return Duration::from_millis(override_ms);
            }
        }
        DEFAULT_TIMEOUT
    }

    fn acquire_active_or_queued(
        self: &Arc<Self>,
    ) -> Result<Result<WebFetchActiveJobGuard, WebFetchQueuedJobGuard>, NodeOpError> {
        if let Ok(permit) = self.active_sem.clone().try_acquire_owned() {
            self.active_jobs.fetch_add(1, Ordering::AcqRel);
            return Ok(Ok(WebFetchActiveJobGuard {
                shared: Arc::clone(self),
                _permit: permit,
            }));
        }
        let Ok(queue_permit) = self.queued_sem.clone().try_acquire_owned() else {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                "too many queued fetch requests",
            ));
        };
        self.queued_jobs.fetch_add(1, Ordering::AcqRel);
        Ok(Err(WebFetchQueuedJobGuard {
            shared: Arc::clone(self),
            _permit: queue_permit,
        }))
    }

    fn reap_expired_locked(
        inner: &mut WebFetchSharedInner,
        now: Instant,
    ) -> Vec<Arc<OpenWebFetchStream>> {
        let expired_ids: Vec<u32> = inner
            .streams
            .iter()
            .filter_map(|(&id, stream)| stream.is_expired_at(now).then_some(id))
            .collect();
        expired_ids
            .into_iter()
            .filter_map(|id| inner.streams.remove(&id))
            .collect()
    }

    pub(crate) fn reap_expired_streams(&self) {
        let now = Instant::now();
        let expired = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            Self::reap_expired_locked(&mut inner, now)
        };
        for stream in expired {
            stream.abort();
        }
    }

    pub(crate) fn cancel_id(&self, request_id: u32) {
        let (pending, stream) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let pending = inner.opens.get(&request_id).cloned();
            let stream = inner.streams.remove(&request_id);
            (pending, stream)
        };
        if let Some(pending) = pending {
            pending.abort();
        }
        if let Some(stream) = stream {
            stream.abort();
        }
    }

    pub(crate) fn cancel_all(&self) {
        let (opens, streams): (Vec<Arc<PendingWebFetch>>, Vec<Arc<OpenWebFetchStream>>) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed = true;
            let opens = inner.opens.values().cloned().collect();
            let streams = inner.streams.drain().map(|(_, s)| s).collect();
            (opens, streams)
        };
        for pending in opens {
            pending.abort();
        }
        for stream in streams {
            stream.abort();
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_expired_dummy_stream_for_test(&self, request_id: u32) {
        let entry = Arc::new(OpenWebFetchStream {
            cancel: FetchCancelToken::new(),
            deadline: Instant::now() - std::time::Duration::from_secs(1),
            reader: Mutex::new(None),
            aborted: AtomicBool::new(false),
            reading: AtomicBool::new(false),
            read_notify: Notify::new(),
            reaper_abort: Mutex::new(None),
        });
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .streams
            .insert(request_id, entry);
    }

    #[cfg(test)]
    pub(crate) fn reserve_bytes_for_test(&self, bytes: usize) -> impl Drop + use<> {
        self.byte_budget.reserve(bytes).expect("reserve test bytes")
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> WebFetchStats {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let retained_bytes = self.byte_budget.used_bytes();
        let tree_retained_bytes = self
            .byte_budget
            .tree
            .as_ref()
            .map_or(retained_bytes, |t| t.used_bytes());
        WebFetchStats {
            active_jobs: self.active_jobs.load(Ordering::Acquire),
            queued_jobs: self.queued_jobs.load(Ordering::Acquire),
            open_streams: inner.streams.len(),
            retained_bytes,
            tree_retained_bytes,
            local_limit: self.byte_budget.local_limit,
        }
    }
}

#[cfg(not(all(feature = "vael-fetch", not(target_arch = "wasm32"))))]
pub(crate) struct WebFetchShared;

#[cfg(not(all(feature = "vael-fetch", not(target_arch = "wasm32"))))]
impl WebFetchShared {
    fn new(_local_limit: usize, _tree_budget: Option<Arc<WebFetchTreeBudget>>) -> Arc<Self> {
        Arc::new(Self)
    }

    pub(crate) fn cancel_id(&self, _request_id: u32) {}

    pub(crate) fn cancel_all(&self) {}
}

struct WebFetchTable {
    shared: Arc<WebFetchShared>,
}

impl Default for WebFetchTable {
    fn default() -> Self {
        Self {
            shared: WebFetchShared::new(MAX_WEB_FETCH_NATIVE_BYTES, None),
        }
    }
}

impl Drop for WebFetchTable {
    fn drop(&mut self) {
        self.shared.cancel_all();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebFetchStartDto {
    status: u16,
    status_text: String,
    url: String,
    redirected: bool,
    headers: Vec<(String, String)>,
    body_id: Option<u32>,
    empty_body: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebFetchReadDto {
    chunk: Option<deno_core::ToJsBuffer>,
    done: bool,
}

/// Per-isolate bounded polling filesystem watcher table (`MAX_OPEN_WATCHERS = 64`).
#[derive(Clone, PartialEq, Eq)]
struct FileSnap {
    is_dir: bool,
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Clone)]
enum WatchTargetSnap {
    File {
        name: String,
        state: Option<FileSnap>,
    },
    Dir(BTreeMap<String, FileSnap>),
}

struct WatchState {
    path: PathBuf,
    /// The anchored canonical path authorized at creation (`fs:watch`),
    /// rechecked against the live engine on every poll.
    canonical_path: PathBuf,
    recursive: bool,
    snapshot: WatchTargetSnap,
    // NFS-05: kernel-backed watcher on Linux (`inotify`); `None` falls
    // back to the polling snapshot implementation.
    native: Option<FsNativeWatch>,
}

struct WatchEntry {
    state: Arc<Mutex<WatchState>>,
    cancel: Arc<Notify>,
    closed: Arc<AtomicBool>,
}

struct NodeWatcherTable {
    entries: HashMap<u32, Arc<WatchEntry>>,
    next_id: u32,
}

impl Default for NodeWatcherTable {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 1,
        }
    }
}

impl NodeWatcherTable {
    fn insert(&mut self, entry: WatchEntry) -> Result<u32, NodeOpError> {
        if self.entries.len() >= MAX_OPEN_WATCHERS {
            return Err(NodeOpError::new(
                "Error",
                Some("EMFILE"),
                format!("too many open watchers (limit {MAX_OPEN_WATCHERS})"),
            ));
        }
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
            if candidate != 0 && !self.entries.contains_key(&candidate) {
                self.entries.insert(candidate, Arc::new(entry));
                return Ok(candidate);
            }
            if self.next_id == start {
                return Err(NodeOpError::new(
                    "Error",
                    Some("EMFILE"),
                    "too many open watchers",
                ));
            }
        }
    }

    fn close(&mut self, id: u32) {
        if let Some(entry) = self.entries.remove(&id) {
            entry.closed.store(true, Ordering::Release);
            entry.cancel.notify_waiters();
        }
    }
}

impl Drop for NodeWatcherTable {
    fn drop(&mut self) {
        for (_, entry) in self.entries.drain() {
            entry.closed.store(true, Ordering::Release);
            entry.cancel.notify_waiters();
        }
    }
}

fn parse_encoding(name: &str) -> Result<Encoding, NodeOpError> {
    Encoding::parse(name).ok_or_else(|| {
        NodeOpError::new(
            "TypeError",
            Some("ERR_UNKNOWN_ENCODING"),
            "unknown encoding",
        )
    })
}

fn style(is_win: bool) -> Style {
    if is_win { Style::Win32 } else { Style::Posix }
}

fn path_to_string(path: PathBuf) -> Result<String, NodeOpError> {
    path.into_os_string()
        .into_string()
        .map_err(|_| NodeOpError::new("Error", Some("EINVAL"), "path is not valid UTF-8"))
}

fn parse_nonneg_u32(val: f64, name: &str) -> Result<u32, NodeOpError> {
    if !val.is_finite() || val.fract() != 0.0 || val < 0.0 || val > f64::from(u32::MAX) {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} must be a non-negative 32-bit integer"),
        ));
    }
    Ok(val as u32)
}

fn read_opt_dictionary<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
) -> Result<Option<Vec<u8>>, NodeOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    Ok(Some(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        value,
        "dictionary must be a TypedArray or DataView",
    )?))
}

fn parse_opt_signed_i32(val: Option<f64>, name: &str) -> Result<Option<i32>, NodeOpError> {
    match val {
        None => Ok(None),
        Some(value)
            if value.is_finite()
                && value.fract() == 0.0
                && value >= f64::from(i32::MIN)
                && value <= f64::from(i32::MAX) =>
        {
            Ok(Some(value as i32))
        }
        Some(_) => Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} must be a signed 32-bit integer"),
        )),
    }
}

fn parse_opt_owner_id(value: Option<f64>) -> Result<Option<u32>, NodeOpError> {
    match value {
        None => Ok(None),
        Some(v) => Ok(Some(parse_nonneg_u32(v, "id")?)),
    }
}

fn parse_opt_nonneg_u32(val: Option<f64>, name: &str) -> Result<Option<u32>, NodeOpError> {
    val.map(|v| parse_nonneg_u32(v, name)).transpose()
}

fn parse_nonneg_usize(val: f64, name: &str) -> Result<usize, NodeOpError> {
    if !val.is_finite() || val.fract() != 0.0 || val < 0.0 || val > MAX_SAFE_INT_F64 {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} must be a non-negative safe integer"),
        ));
    }
    usize::try_from(val as u64).map_err(|_| {
        NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} exceeds platform usize range"),
        )
    })
}

fn parse_opt_nonneg_usize(val: Option<f64>, name: &str) -> Result<Option<usize>, NodeOpError> {
    val.map(|v| parse_nonneg_usize(v, name)).transpose()
}

fn parse_nonneg_u64(val: f64, name: &str) -> Result<u64, NodeOpError> {
    if !val.is_finite() || val.fract() != 0.0 || val < 0.0 || val > MAX_SAFE_INT_F64 {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} must be a non-negative safe integer"),
        ));
    }
    Ok(val as u64)
}

fn parse_opt_nonneg_u64(val: Option<f64>, name: &str) -> Result<Option<u64>, NodeOpError> {
    val.map(|v| parse_nonneg_u64(v, name)).transpose()
}

fn parse_safe_i64(val: f64, name: &str) -> Result<i64, NodeOpError> {
    if !val.is_finite() || val.fract() != 0.0 || val.abs() > MAX_SAFE_INT_F64 {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("{name} must be a safe integer"),
        ));
    }
    Ok(val as i64)
}

fn parse_symlink_kind(kind: Option<&str>) -> Result<SymlinkKind, NodeOpError> {
    match kind {
        None | Some("file") => Ok(SymlinkKind::File),
        Some("dir") => Ok(SymlinkKind::Dir),
        Some("junction") => Ok(SymlinkKind::Junction),
        Some(_) => Err(NodeOpError::new(
            "TypeError",
            Some("ERR_FS_INVALID_SYMLINK_TYPE"),
            "symlink type must be 'file', 'dir', or 'junction'",
        )),
    }
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PathInfoDto {
    sep: &'static str,
    delimiter: &'static str,
    is_windows: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct ParsedPathDto {
    root: String,
    dir: String,
    base: String,
    ext: String,
    name: String,
}

impl From<ParsedPath> for ParsedPathDto {
    fn from(p: ParsedPath) -> Self {
        Self {
            root: p.root,
            dir: p.dir,
            base: p.base,
            ext: p.ext,
            name: p.name,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OsInfoDto {
    platform: &'static str,
    arch: &'static str,
    #[serde(rename = "EOL")]
    eol: &'static str,
    endianness: &'static str,
    #[serde(rename = "type")]
    os_type: &'static str,
    machine: &'static str,
    cpus_count: usize,
}

/// Whether this runtime was started with native addons authorized. Kept as a
/// separate op state marker so `process.versions.napi` follows the runtime
/// grant, not merely the compile-time feature.
#[derive(Clone, Copy, Default)]
#[cfg_attr(
    not(feature = "native-addons"),
    allow(dead_code, reason = "read only by the native-addons process info path")
)]
struct NativeAddonsAllowed(bool);

#[derive(Serialize)]
struct ProcessVersionsDto {
    #[cfg(feature = "native-addons")]
    #[serde(skip_serializing_if = "Option::is_none")]
    napi: Option<&'static str>,
    node: &'static str,
    vjs: &'static str,
    v8: &'static str,
}

#[derive(Serialize)]
struct ProcessInfoDto {
    argv: Vec<String>,
    argv0: String,
    #[serde(rename = "execPath")]
    exec_path: String,
    #[serde(rename = "execArgv")]
    exec_argv: Vec<String>,
    pid: u32,
    platform: &'static str,
    arch: &'static str,
    version: &'static str,
    versions: ProcessVersionsDto,
    #[serde(rename = "stdinIsTTY")]
    stdin_is_tty: bool,
    #[serde(rename = "stdoutIsTTY")]
    stdout_is_tty: bool,
    #[serde(rename = "stderrIsTTY")]
    stderr_is_tty: bool,
    #[serde(rename = "hasUnixIdentity")]
    has_unix_identity: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatDto {
    is_file: bool,
    is_directory: bool,
    is_symbolic_link: bool,
    size: f64,
    mtime_ms: Option<f64>,
    mode: u32,
    atime_ms: Option<f64>,
    ctime_ms: Option<f64>,
    birthtime_ms: Option<f64>,
    #[serde(rename = "isFIFO")]
    is_fifo: bool,
    is_socket: bool,
    is_block_device: bool,
    is_character_device: bool,
    uid: u32,
    gid: u32,
    dev: f64,
    ino: f64,
    nlink: f64,
    rdev: f64,
    blksize: f64,
    blocks: f64,
    atime_ns: Option<String>,
    mtime_ns: Option<String>,
    ctime_ns: Option<String>,
    birthtime_ns: Option<String>,
}

impl From<vaeljs_node_core::fs::FileInfo> for StatDto {
    fn from(info: vaeljs_node_core::fs::FileInfo) -> Self {
        Self {
            is_file: info.is_file,
            is_directory: info.is_directory,
            is_symbolic_link: info.is_symlink,
            size: info.size as f64,
            mtime_ms: info.modified_ms.map(|ms| ms as f64),
            mode: info.mode,
            atime_ms: info.atime_ms,
            ctime_ms: info.ctime_ms,
            birthtime_ms: info.birthtime_ms,
            is_fifo: info.is_fifo,
            is_socket: info.is_socket,
            is_block_device: info.is_block_device,
            is_character_device: info.is_char_device,
            uid: info.uid,
            gid: info.gid,
            dev: info.dev as f64,
            ino: info.ino as f64,
            nlink: info.nlink as f64,
            rdev: info.rdev as f64,
            blksize: info.blksize as f64,
            blocks: info.blocks as f64,
            atime_ns: info.atime_ns.map(|ns| ns.to_string()),
            mtime_ns: info.mtime_ns.map(|ns| ns.to_string()),
            ctime_ns: info.ctime_ns.map(|ns| ns.to_string()),
            birthtime_ns: info.birthtime_ns.map(|ns| ns.to_string()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatFsDto {
    #[serde(rename = "type")]
    fs_type: u64,
    bsize: u64,
    frsize: u64,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    files: u64,
    ffree: u64,
}

impl From<FsStatFs> for StatFsDto {
    fn from(info: FsStatFs) -> Self {
        Self {
            fs_type: info.fs_type,
            bsize: info.bsize,
            frsize: info.frsize,
            blocks: info.blocks,
            bfree: info.bfree,
            bavail: info.bavail,
            files: info.files,
            ffree: info.ffree,
        }
    }
}

#[derive(Serialize)]
struct AsyncFsResult<T>(T);

impl<'s, T: Serialize> deno_core::ToV8<'s> for AsyncFsResult<T> {
    type Error = NodeOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let failure =
            || NodeOpError::new("Error", Some("EIO"), "cannot transfer filesystem result");
        let value = deno_core::serde_v8::to_v8(scope, self).map_err(|_| failure())?;
        let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| failure())?;
        let key = v8::String::new(scope, "then").ok_or_else(failure)?;
        let undefined = v8::undefined(scope);
        // A host promise must not assimilate an inherited guest `then`.
        if object.create_data_property(scope, key.into(), undefined.into()) != Some(true) {
            return Err(failure());
        }
        Ok(value)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DirEntryDto {
    name: String,
    parent_path: String,
    is_file: bool,
    is_directory: bool,
    is_symbolic_link: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecursiveDirEntryDto {
    name: String,
    relative_path: String,
    parent_path: String,
    is_file: bool,
    is_directory: bool,
    is_symbolic_link: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct WriteFileOptsDto {
    create: Option<bool>,
    create_new: Option<bool>,
    truncate: Option<bool>,
    open_flags: Option<u32>,
}

/// Result of `mkstemp`: the registered virtual descriptor and its path.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MkstempDto {
    fd: u32,
    path: String,
}

/// Target-exact `O_*` open-flag constants exported to the JS layer.
#[derive(Serialize, Default)]
struct FsOpenConstantsDto {
    #[serde(rename = "O_RDONLY", skip_serializing_if = "Option::is_none")]
    o_rdonly: Option<u32>,
    #[serde(rename = "O_WRONLY", skip_serializing_if = "Option::is_none")]
    o_wronly: Option<u32>,
    #[serde(rename = "O_RDWR", skip_serializing_if = "Option::is_none")]
    o_rdwr: Option<u32>,
    #[serde(rename = "O_CREAT", skip_serializing_if = "Option::is_none")]
    o_creat: Option<u32>,
    #[serde(rename = "O_EXCL", skip_serializing_if = "Option::is_none")]
    o_excl: Option<u32>,
    #[serde(rename = "O_TRUNC", skip_serializing_if = "Option::is_none")]
    o_trunc: Option<u32>,
    #[serde(rename = "O_APPEND", skip_serializing_if = "Option::is_none")]
    o_append: Option<u32>,
    #[serde(rename = "O_NOFOLLOW", skip_serializing_if = "Option::is_none")]
    o_nofollow: Option<u32>,
    #[serde(rename = "O_DIRECTORY", skip_serializing_if = "Option::is_none")]
    o_directory: Option<u32>,
    #[serde(rename = "O_NONBLOCK", skip_serializing_if = "Option::is_none")]
    o_nonblock: Option<u32>,
    #[serde(rename = "O_SYNC", skip_serializing_if = "Option::is_none")]
    o_sync: Option<u32>,
    #[serde(rename = "O_DSYNC", skip_serializing_if = "Option::is_none")]
    o_dsync: Option<u32>,
    #[serde(rename = "O_CLOEXEC", skip_serializing_if = "Option::is_none")]
    o_cloexec: Option<u32>,
    #[serde(rename = "O_NOCTTY", skip_serializing_if = "Option::is_none")]
    o_noctty: Option<u32>,
    #[serde(rename = "O_DIRECT", skip_serializing_if = "Option::is_none")]
    o_direct: Option<u32>,
    #[serde(rename = "O_NOATIME", skip_serializing_if = "Option::is_none")]
    o_noatime: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct CpOptsDto {
    recursive: bool,
    force: bool,
    error_on_exist: bool,
    dereference: bool,
    verbatim_symlinks: bool,
    preserve_timestamps: bool,
}

impl From<CpOptsDto> for CpOptions {
    fn from(dto: CpOptsDto) -> Self {
        Self {
            recursive: dto.recursive,
            force: dto.force,
            error_on_exist: dto.error_on_exist,
            dereference: dto.dereference,
            verbatim_symlinks: dto.verbatim_symlinks,
            preserve_timestamps: dto.preserve_timestamps,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchEventDto {
    event_type: &'static str,
    filename: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct SpawnOptsDto {
    cwd: Option<String>,
    env: Option<Vec<(String, String)>>,
    timeout_ms: Option<u64>,
    max_buffer: Option<usize>,
    clear_env: bool,
    stdin_mode: Option<String>,
    stdout_mode: Option<String>,
    stderr_mode: Option<String>,
    uid: Option<u32>,
    gid: Option<u32>,
    groups: Option<Vec<u32>>,
    argv0: Option<String>,
}

/// Reads `field` (`"value"` / `"get"`) from an own-property descriptor
/// object obtained through the V8 C++ API.
fn v8_descriptor_field<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    field: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let key_value = v8::String::new(scope, key)?;
    let desc_value = obj.get_own_property_descriptor(scope, key_value.into())?;
    let desc = v8::Local::<v8::Object>::try_from(desc_value).ok()?;
    let field_key = v8::String::new(scope, field)?;
    let value = desc.get(scope, field_key.into())?;
    v8::Local::<v8::Function>::try_from(value).ok()
}

/// Pristine intrinsics captured from freshly created views at runtime
/// bootstrap (before any guest code can run), stored in `OpState` by
/// [`install`]. The out-of-bounds probe calls these handles directly —
/// it never looks up `.set`, `.values`, or `byteLength` on a receiver's
/// (guest-replaceable) prototype chain.
struct PristineViewValidators {
    /// `%TypedArray%.prototype.values`: calling it performs
    /// `ValidateTypedArray` -> `MakeTypedArrayWithBufferWitnessRecord`
    /// -> `IsTypedArrayOutOfBounds`, so it throws `TypeError` for
    /// detached and shrunk-resizable (out-of-bounds) views of every
    /// TypedArray kind, including BigInt kinds. It is read-only, so
    /// valid views over immutable buffers also pass.
    typed_array_values: v8::Global<v8::Function>,
    /// `DataView.prototype` `byteLength` getter: throws `TypeError`
    /// for detached and out-of-bounds DataViews.
    data_view_byte_length_getter: v8::Global<v8::Function>,
}

/// Captures [`PristineViewValidators`] from views this function creates
/// itself in the current context during bootstrap. Returns `None` if
/// any intrinsic is unexpectedly unavailable; the probe then fails
/// closed for the ambiguous zero-length resizable case.
fn capture_pristine_view_validators<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> Option<PristineViewValidators> {
    let buffer = v8::ArrayBuffer::new(scope, 0);
    let uint8: v8::Local<'s, v8::Value> = v8::Uint8Array::new(scope, buffer, 0, 0)?.into();
    let uint8_obj = v8::Local::<v8::Object>::try_from(uint8).ok()?;
    // `%TypedArray%.prototype` is the prototype of `Uint8Array.prototype`.
    let uint8_proto = v8::Local::<v8::Object>::try_from(uint8_obj.get_prototype(scope)?).ok()?;
    let typed_array_proto =
        v8::Local::<v8::Object>::try_from(uint8_proto.get_prototype(scope)?).ok()?;
    let values = v8_descriptor_field(scope, typed_array_proto, "values", "value")?;
    let data_view: v8::Local<'s, v8::Value> = v8::DataView::new(scope, buffer, 0, 0).into();
    let data_view_obj = v8::Local::<v8::Object>::try_from(data_view).ok()?;
    let data_view_proto =
        v8::Local::<v8::Object>::try_from(data_view_obj.get_prototype(scope)?).ok()?;
    let byte_length_getter = v8_descriptor_field(scope, data_view_proto, "byteLength", "get")?;
    Some(PristineViewValidators {
        typed_array_values: v8::Global::new(scope, values),
        data_view_byte_length_getter: v8::Global::new(scope, byte_length_getter),
    })
}

/// Returns the bootstrap-captured validators from `OpState`, if present.
fn pristine_view_validators(state: &OpState) -> Option<&PristineViewValidators> {
    state.try_borrow::<PristineViewValidators>()
}

/// R4 H2b: boot-time clone intrinsics for the `node:v8` deep
/// preflight, stored in `OpState` by [`install`] before any guest
/// code runs. Guest tampering of `BigInt.prototype.valueOf` after
/// boot must not forge a small boxed-BigInt payload past preflight.
pub(crate) struct V8CloneIntrinsics {
    /// Pristine `BigInt.prototype.valueOf`, used to unwrap boxed
    /// BigInts and charge their real payload size.
    pub(crate) bigint_value_of: Option<v8::Global<v8::Function>>,
}

/// Captures `BigInt.prototype.valueOf` from the current context's
/// global `BigInt` constructor. Returns a struct with `None` if any
/// step is unavailable (the preflight then fails closed for boxed
/// BigInts).
fn capture_v8_clone_intrinsics<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> V8CloneIntrinsics {
    let bigint_value_of = (|| {
        let global = scope.get_current_context().global(scope);
        let key = v8::String::new(scope, "BigInt")?;
        let ctor = global.get(scope, key.into())?;
        let ctor_obj = v8::Local::<v8::Object>::try_from(ctor).ok()?;
        let proto_key = v8::String::new(scope, "prototype")?;
        let proto_value = ctor_obj.get(scope, proto_key.into())?;
        let proto = v8::Local::<v8::Object>::try_from(proto_value).ok()?;
        let func = v8_descriptor_field(scope, proto, "valueOf", "value")?;
        Some(v8::Global::new(scope, func))
    })();
    V8CloneIntrinsics { bigint_value_of }
}

/// Probes a zero-length view over a resizable buffer with the
/// bootstrap-captured pristine intrinsics: `%TypedArray%.prototype.values`
/// for TypedArrays (performs `ValidateTypedArray` ->
/// `MakeTypedArrayWithBufferWitnessRecord` -> `IsTypedArrayOutOfBounds`,
/// throwing `TypeError` on detached or shrunk-resizable out-of-bounds
/// views of every kind, including BigInt kinds, while staying
/// read-only so immutable-backed views pass), and the captured
/// `DataView.prototype` `byteLength` getter for DataViews. A shrunk
/// fixed-length view (which reports `byte_offset() == 0 &&
/// byte_length() == 0` in V8) throws on the probe, while a genuinely
/// valid empty view succeeds. `rusty_v8` 158 exposes no native
/// `is_out_of_bounds` API, so this intrinsic probe (run while no Rust
/// slice is live) is the detection. Without captured validators the
/// probe fails closed (`true`).
fn v8_view_probe_throws<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    view: v8::Local<'s, v8::ArrayBufferView>,
) -> bool {
    let Some(validators) = validators else {
        return true;
    };
    let value: v8::Local<'s, v8::Value> = view.into();
    let func = if value.is_data_view() {
        v8::Local::new(scope, &validators.data_view_byte_length_getter)
    } else if value.is_typed_array() {
        v8::Local::new(scope, &validators.typed_array_values)
    } else {
        return false;
    };
    let catch_storage = std::pin::pin!(v8::TryCatch::new(scope));
    let try_catch = catch_storage.init();
    let result = func.call(&try_catch, value, &[]);
    result.is_none() || try_catch.has_caught()
}

/// Detached or out-of-bounds detection for a V8 view. Geometry
/// (`byte_offset() + byte_length()` vs the backing store's current
/// `byte_length()`, plus `ArrayBuffer::was_detached`) catches most
/// cases; the remaining ambiguity — a fixed-length TypedArray/DataView
/// over a shrunk resizable ArrayBuffer reporting zero offset/length —
/// is resolved by the intrinsic probe above.
fn v8_view_is_detached_or_oob<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    view: v8::Local<'s, v8::ArrayBufferView>,
    buffer: v8::Local<'s, v8::ArrayBuffer>,
) -> bool {
    if buffer.was_detached() {
        return true;
    }
    let offset = view.byte_offset();
    let len = view.byte_length();
    let buf_len = buffer.byte_length();
    match offset.checked_add(len) {
        Some(end) if end <= buf_len => {}
        _ => return true,
    }
    if len != 0 || !buffer.is_resizable_by_user_javascript() {
        return false;
    }
    v8_view_probe_throws(scope, validators, view)
}

fn read_v8_bytes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<u8>, NodeOpError> {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else {
        return Err(NodeOpError::type_err(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(NodeOpError::type_err(
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    if v8_view_is_detached_or_oob(scope, validators, view, buffer) {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    let length = view.byte_length();
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| NodeOpError::new("RangeError", Some("ENOMEM"), "buffer allocation failed"))?;
    // SEC-H1: never cast `&mut [MaybeUninit<u8>]` to `&mut [u8]` (UB and
    // failed allocation panics). The store is already validated
    // non-detached, non-shared, and in-bounds above, so read through
    // `v8_store_slice` for all lengths and initialize the spare
    // capacity with the safe `write_copy_of_slice` on initialized-by-
    // write `MaybeUninit` slots before extending the length.
    let offset = view.byte_offset();
    let end = offset.checked_add(length).ok_or_else(|| {
        NodeOpError::type_err("ArrayBufferView buffer is detached or out of bounds")
    })?;
    let slice = v8_store_slice(&store, offset, end)?;
    bytes.spare_capacity_mut()[..length].write_copy_of_slice(slice);
    // SAFETY: `write_copy_of_slice` initialized all `length` bytes.
    unsafe { bytes.set_len(length) };
    Ok(bytes)
}

/// Like [`read_v8_bytes`], but rejects views longer than `max_len` before
/// allocating the copy.
fn read_v8_bytes_bounded<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    max_len: usize,
) -> Result<Vec<u8>, NodeOpError> {
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let length = view.byte_length();
        if length > max_len {
            return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                limit: max_len,
                actual: Some(length),
            }));
        }
    }
    read_v8_bytes(scope, validators, value, type_msg)
}

/// Returns the raw data pointer and length for `[offset, end)` of a
/// resolved backing store, validating the range against the store's raw
/// `byte_length()`.
///
/// `BackingStore::get` (via `Deref`) returns an empty slice for non-shared
/// resizable `ArrayBuffer` stores in `rusty_v8`, so valid resizable views
/// must be read through `store.data()` instead. The caller must keep
/// `store` alive and must not run JavaScript while a slice formed from the
/// returned pointer is live.
fn v8_store_bytes_ptr(
    store: &v8::BackingStore,
    offset: usize,
    end: usize,
) -> Result<(*const u8, usize), NodeOpError> {
    let len = end.checked_sub(offset).ok_or_else(|| {
        NodeOpError::type_err("ArrayBufferView buffer is detached or out of bounds")
    })?;
    if end > store.byte_length() {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    if len == 0 {
        return Ok((std::ptr::NonNull::<u8>::dangling().as_ptr(), 0));
    }
    let base = store.data().ok_or_else(|| {
        NodeOpError::type_err("ArrayBufferView buffer is detached or out of bounds")
    })?;
    // SAFETY: `end <= store.byte_length()` was just verified, `base` is the
    // store's data pointer, and the caller keeps the store alive without
    // running JavaScript for the lifetime of any slice formed from it.
    let ptr = unsafe { base.as_ptr().cast::<u8>().add(offset) };
    Ok((ptr, len))
}

/// Forms the byte slice for a resolved store range. See
/// [`v8_store_bytes_ptr`] for the resizable-store rationale and safety
/// invariants; the caller must not run JavaScript while the slice is live.
fn v8_store_slice(
    store: &v8::BackingStore,
    offset: usize,
    end: usize,
) -> Result<&[u8], NodeOpError> {
    let (ptr, len) = v8_store_bytes_ptr(store, offset, end)?;
    // SAFETY: validated by `v8_store_bytes_ptr` above.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Mutable counterpart of [`v8_store_slice`] for read-into-guest-buffer
/// paths (NFS-04). The caller must not run JavaScript while the slice is
/// live, and the store must be non-shared (checked by callers).
#[allow(
    clippy::mut_from_ref,
    reason = "the store is non-shared and exclusively borrowed by the caller for the read duration"
)]
fn v8_store_slice_mut(
    store: &v8::BackingStore,
    offset: usize,
    end: usize,
) -> Result<&mut [u8], NodeOpError> {
    let (ptr, len) = v8_store_bytes_ptr(store, offset, end)?;
    // SAFETY: validated by `v8_store_bytes_ptr` above; the store is
    // caller-checked non-shared and no JS runs while this slice is live.
    Ok(unsafe { std::slice::from_raw_parts_mut(ptr.cast_mut(), len) })
}

/// Resolves a view to `(backing_store, start, end)` for a non-detached,
/// non-shared view without copying its bytes, validating the range against
/// the store's raw `byte_length()` (not the `Deref` slice, which is empty
/// for resizable stores). The caller keeps `backing_store` alive while
/// reading the resolved range; no JS runs in between.
fn v8_view_store_slice<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
) -> Result<(v8::SharedRef<v8::BackingStore>, usize, usize), NodeOpError> {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else {
        return Err(NodeOpError::type_err(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(NodeOpError::type_err(
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    if v8_view_is_detached_or_oob(scope, validators, view, buffer) {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    let offset = view.byte_offset();
    let end = offset.checked_add(view.byte_length()).ok_or_else(|| {
        NodeOpError::type_err("ArrayBufferView buffer is detached or out of bounds")
    })?;
    if end > store.byte_length() {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    Ok((store, offset, end))
}

/// Resolves a view for direct (write-into-guest) access, centralizing
/// detached, immutable, shared, and bounds checks so no direct-write
/// op can omit one (SEC-H2). Immutable backing stores are rejected:
/// writing through the raw store pointer would silently mutate bytes
/// JS is forbidden to touch.
fn v8_view_store_slice_mut<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
) -> Result<(v8::SharedRef<v8::BackingStore>, usize, usize), NodeOpError> {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else {
        return Err(NodeOpError::type_err(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
    }
    if buffer.is_immutable() {
        return Err(NodeOpError::type_err("ArrayBufferView buffer is immutable"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(NodeOpError::type_err(
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    if v8_view_is_detached_or_oob(scope, validators, view, buffer) {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    let offset = view.byte_offset();
    let end = offset.checked_add(view.byte_length()).ok_or_else(|| {
        NodeOpError::type_err("ArrayBufferView buffer is detached or out of bounds")
    })?;
    if end > store.byte_length() {
        return Err(NodeOpError::type_err(
            "ArrayBufferView buffer is detached or out of bounds",
        ));
    }
    Ok((store, offset, end))
}

fn read_optional_v8_bytes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    validators: Option<&PristineViewValidators>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
) -> Result<Option<Vec<u8>>, NodeOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    read_v8_bytes(scope, validators, value, type_msg).map(Some)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpawnResultDto {
    status: Option<i32>,
    signal: Option<String>,
    stdout: deno_core::ToJsBuffer,
    stderr: deno_core::ToJsBuffer,
    error_code: Option<&'static str>,
    error_message: Option<String>,
    timed_out: bool,
    /// NCP-16: `maxBuffer` overflow must surface as ENOBUFS, never status 0.
    truncated: bool,
    /// NCP-22: Node's `spawnSync` result carries the child `pid`.
    pid: u32,
}

// ---------------------------------------------------------------------------
// path ops
// ---------------------------------------------------------------------------

#[op2]
#[serde]
fn op_node_path_info() -> PathInfoDto {
    let native = Style::native();
    PathInfoDto {
        sep: sep(native),
        delimiter: delimiter(native),
        is_windows: native == Style::Win32,
    }
}

/// Bounded single path string read: the UTF-8 length is checked against
/// [`MAX_SINGLE_PATH_BYTES`] before any copy into a Rust `String`
/// (matching `v8_bounded_url_string`), so oversized inputs never
/// materialize on the native heap.
fn v8_bounded_path_string<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    field_name: &str,
) -> Result<String, NodeOpError> {
    v8_bounded_url_string(scope, value, field_name, MAX_SINGLE_PATH_BYTES)
}

/// Bounded path-segment array read: each element is length-checked
/// before copying, and the cumulative total is checked against
/// [`MAX_AGGREGATE_PATH_BYTES`] incrementally while reading.
fn v8_read_path_array<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Vec<String>, NodeOpError> {
    let Ok(array) = v8::Local::<v8::Array>::try_from(value) else {
        return Err(NodeOpError::type_err("path segments must be an array"));
    };
    let len = array.length();
    let mut out: Vec<String> = Vec::new();
    out.try_reserve(usize::try_from(len).unwrap_or(0).min(1024))
        .map_err(|_| NodeOpError::range_err(Some("ENOMEM"), "args allocation failed"))?;
    let mut total = 0usize;
    for index in 0..len {
        let element = array
            .get_index(scope, index)
            .ok_or_else(|| NodeOpError::type_err("path segment is missing"))?;
        let text = v8_bounded_path_string(scope, element, "path")?;
        total = total.saturating_add(text.len());
        if total > MAX_AGGREGATE_PATH_BYTES {
            return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                limit: MAX_AGGREGATE_PATH_BYTES,
                actual: Some(total),
            }));
        }
        out.push(text);
    }
    Ok(out)
}

/// Win32 per-drive environment overlay (`=C:` entries) supplied by the JS
/// facade from `process.env` writes. `undefined`/`null` means no overlay.
fn v8_read_env_overlay<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Result<std::collections::HashMap<String, String>, NodeOpError> {
    let mut map = std::collections::HashMap::new();
    if value.is_null_or_undefined() {
        return Ok(map);
    }
    let Ok(array) = v8::Local::<v8::Array>::try_from(value) else {
        return Err(NodeOpError::type_err("env overlay must be an array"));
    };
    for index in 0..array.length() {
        let Some(pair_value) = array.get_index(scope, index) else {
            continue;
        };
        let Ok(pair) = v8::Local::<v8::Array>::try_from(pair_value) else {
            continue;
        };
        if pair.length() < 2 {
            continue;
        }
        let (Some(key_value), Some(val_value)) =
            (pair.get_index(scope, 0), pair.get_index(scope, 1))
        else {
            continue;
        };
        let key = v8_bounded_path_string(scope, key_value, "env key")?;
        let val = v8_bounded_path_string(scope, val_value, "env value")?;
        map.insert(key, val);
    }
    Ok(map)
}

fn env_overlay_lookup(
    map: &std::collections::HashMap<String, String>,
    key: &str,
) -> Option<String> {
    if let Some(value) = map.get(key) {
        return Some(value.clone());
    }
    map.iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.clone())
}

#[op2]
#[string]
fn op_node_path_join<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    parts_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let parts = v8_read_path_array(scope, parts_val)?;
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    join(style(is_win), &refs).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_resolve<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    parts_val: v8::Local<'s, v8::Value>,
    cwd_val: v8::Local<'s, v8::Value>,
    env_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let parts = v8_read_path_array(scope, parts_val)?;
    let cwd = v8_bounded_path_string(scope, cwd_val, "cwd")?;
    let env = v8_read_env_overlay(scope, env_val)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env, key);
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    resolve_with_env_lookup(style(is_win), &cwd, &refs, &mut lookup).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_normalize<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    normalize(style(is_win), &p).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_relative<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    from_val: v8::Local<'s, v8::Value>,
    to_val: v8::Local<'s, v8::Value>,
    cwd_val: v8::Local<'s, v8::Value>,
    env_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let from = v8_bounded_path_string(scope, from_val, "from")?;
    let to = v8_bounded_path_string(scope, to_val, "to")?;
    let cwd = v8_bounded_path_string(scope, cwd_val, "cwd")?;
    let env = v8_read_env_overlay(scope, env_val)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env, key);
    relative_with_cwd_and_env(style(is_win), &from, &to, Some(&cwd), &mut lookup)
        .map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_dirname<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    dirname(style(is_win), &p).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_basename<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
    suffix_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    let suffix = if suffix_val.is_undefined() {
        None
    } else {
        Some(v8_bounded_path_string(scope, suffix_val, "suffix")?)
    };
    basename(style(is_win), &p, suffix.as_deref()).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_extname<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    extname(style(is_win), &p).map_err(NodeOpError::from_core)
}

#[op2]
fn op_node_path_parse<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    let parsed = parse(style(is_win), &p)
        .map(ParsedPathDto::from)
        .map_err(NodeOpError::from_core)?;
    let failure = || NodeOpError::new("Error", Some("EIO"), "cannot transfer filesystem result");
    let value = deno_core::serde_v8::to_v8(scope, &parsed).map_err(|_| failure())?;
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| failure())?;
    // Serde DTOs deserialize to null-prototype objects; Node's `parse`
    // returns a plain object with `Object.prototype`.
    let proto = crate::plain_object::plain_object_prototype_v8(scope);
    if object.set_prototype(scope, proto) != Some(true) {
        return Err(failure());
    }
    Ok(value)
}

#[op2]
#[string]
fn op_node_path_format<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    obj_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let Ok(object) = v8::Local::<v8::Object>::try_from(obj_val) else {
        return Err(NodeOpError::type_err("pathObject must be an object"));
    };
    let mut read_field = |key: &str| -> Result<String, NodeOpError> {
        let Some(key_value) = v8::String::new(scope, key) else {
            return Err(NodeOpError::type_err(
                "pathObject field key allocation failed",
            ));
        };
        let Some(value) = object.get(scope, key_value.into()) else {
            return Ok(String::new());
        };
        if value.is_undefined() {
            return Ok(String::new());
        }
        v8_bounded_path_string(scope, value, key)
    };
    let parsed = ParsedPath {
        root: read_field("root")?,
        dir: read_field("dir")?,
        base: read_field("base")?,
        ext: read_field("ext")?,
        name: read_field("name")?,
    };
    format(style(is_win), &parsed).map_err(NodeOpError::from_core)
}

// The `op2` macro requires `(fast)` for bool-returning ops taking a
// `PinScope`; bounded pre-copy validation still happens manually inside
// via `v8_bounded_path_string`.
#[op2(fast)]
fn op_node_path_is_absolute<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
) -> Result<bool, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    is_absolute(style(is_win), &p).map_err(NodeOpError::from_core)
}

#[op2(fast)]
fn op_node_path_matches_glob<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
    pattern_val: v8::Local<'s, v8::Value>,
) -> Result<bool, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    let pattern = v8_bounded_path_string(scope, pattern_val, "pattern")?;
    matches_glob(style(is_win), &p, &pattern).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_path_to_namespaced_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    is_win: bool,
    p_val: v8::Local<'s, v8::Value>,
    cwd_val: v8::Local<'s, v8::Value>,
    env_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let p = v8_bounded_path_string(scope, p_val, "path")?;
    let cwd = v8_bounded_path_string(scope, cwd_val, "cwd")?;
    let env = v8_read_env_overlay(scope, env_val)?;
    let mut lookup = |key: &str| env_overlay_lookup(&env, key);
    to_namespaced_path_with_cwd_and_env(style(is_win), &p, Some(&cwd), &mut lookup)
        .map_err(NodeOpError::from_core)
}

// ---------------------------------------------------------------------------
// os ops
// ---------------------------------------------------------------------------

#[op2]
#[serde]
fn op_node_os_info() -> OsInfoDto {
    OsInfoDto {
        platform: os_platform(),
        arch: os_arch(),
        eol: eol(),
        endianness: endianness(),
        os_type: os_type(),
        machine: machine(),
        cpus_count: cpus_count(),
    }
}

/// Lossy path decoding for display-only `os` values (NOS-16): Node
/// converts environment bytes with U+FFFD replacement instead of throwing.
fn lossy_path_string(path: std::path::PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

#[op2]
#[string]
fn op_node_os_homedir(state: &mut OpState) -> Result<String, NodeOpError> {
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        return Ok(lossy_path_string(homedir_with_lookup(|key| {
            store.process_get(key).map(std::path::PathBuf::from)
        })));
    }
    if let Some(process) = state.try_borrow::<NodeProcessState>()
        && let Some(env) = process.env.as_ref()
    {
        let env = env.clone();
        return Ok(lossy_path_string(homedir_with_lookup(|key| {
            env.get(key).cloned().map(std::path::PathBuf::from)
        })));
    }
    homedir()
        .map(lossy_path_string)
        .map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_os_tmpdir(state: &mut OpState) -> String {
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        return lossy_path_string(tmpdir_with_lookup(|key| {
            store.process_get(key).map(std::path::PathBuf::from)
        }));
    }
    if let Some(process) = state.try_borrow::<NodeProcessState>()
        && let Some(env) = process.env.as_ref()
    {
        let env = env.clone();
        return lossy_path_string(tmpdir_with_lookup(|key| {
            env.get(key).cloned().map(std::path::PathBuf::from)
        }));
    }
    lossy_path_string(tmpdir())
}

#[op2]
#[string]
fn op_node_os_hostname() -> Result<String, NodeOpError> {
    hostname().map_err(NodeOpError::from_core)
}

#[op2(fast)]
#[number]
fn op_node_os_available_parallelism() -> usize {
    available_parallelism()
}

#[op2]
#[string]
fn op_node_os_release() -> String {
    os_release()
}

#[op2]
#[string]
fn op_node_os_dev_null() -> &'static str {
    dev_null()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OsUserInfoDto {
    /// POSIX uid as `i64`. `serde_v8` emits a JS number for values inside the
    /// safe-integer range, so `u32::MAX - 1` stays exact rather than `i32::MAX`.
    uid: i64,
    /// POSIX gid as `i64`. Same number encoding as `uid`.
    gid: i64,
    username: String,
    homedir: String,
    shell: Option<String>,
}

/// Flat `[name, address, netmask, family, mac, internal, cidr, scopeId]`
/// row, grouped by interface name in host enumeration order (NOS-15/NOS-19).
type OsNetworkInterfaceRow = (
    String,
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    Option<u32>,
);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OsCpuTimesDto {
    user: u64,
    nice: u64,
    sys: u64,
    idle: u64,
    irq: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OsCpuDto {
    model: String,
    speed: u64,
    times: OsCpuTimesDto,
}

#[op2]
#[serde]
fn op_node_os_user_info() -> Result<OsUserInfoDto, NodeOpError> {
    let info = os_user_info().map_err(NodeOpError::from_core)?;
    Ok(OsUserInfoDto {
        uid: info.uid,
        gid: info.gid,
        username: info.username,
        homedir: info.homedir,
        shell: info.shell,
    })
}

#[op2]
#[serde]
fn op_node_os_network_interfaces() -> Result<Vec<OsNetworkInterfaceRow>, NodeOpError> {
    let groups = os_network_interfaces_grouped().map_err(NodeOpError::from_core)?;
    let mut rows = Vec::new();
    for (name, infos) in groups {
        for info in infos {
            rows.push((
                name.clone(),
                info.address,
                info.netmask,
                info.family.to_owned(),
                info.mac,
                info.internal,
                info.cidr,
                info.scope_id,
            ));
        }
    }
    Ok(rows)
}

#[op2]
#[serde]
fn op_node_os_cpus() -> Vec<OsCpuDto> {
    os_cpu_infos()
        .into_iter()
        .map(|info| OsCpuDto {
            speed: if info.speed_mhz.is_finite() && info.speed_mhz > 0.0 {
                info.speed_mhz.round() as u64
            } else {
                0
            },
            model: info.model,
            times: OsCpuTimesDto {
                user: info.user_ms,
                nice: info.nice_ms,
                sys: info.sys_ms,
                idle: info.idle_ms,
                irq: info.irq_ms,
            },
        })
        .collect()
}

#[op2(fast)]
#[number]
fn op_node_os_totalmem() -> u64 {
    os_totalmem()
}

#[op2(fast)]
#[number]
fn op_node_os_freemem() -> u64 {
    os_freemem()
}

#[op2(fast)]
#[number]
fn op_node_os_available_memory() -> u64 {
    match vaeljs_std::os::sysinfo::memory() {
        Ok(memory) => memory.available_bytes,
        Err(_) => os_freemem(),
    }
}

#[op2(fast)]
fn op_node_os_uptime() -> f64 {
    os_uptime()
}

#[op2]
#[serde]
fn op_node_os_loadavg() -> Vec<f64> {
    os_loadavg().to_vec()
}

#[op2]
#[string]
fn op_node_os_version() -> String {
    os_version()
}

fn errno_code_str(raw: Option<i32>) -> &'static str {
    match raw {
        Some(1) => "EPERM",
        Some(2) => "ENOENT",
        Some(3) => "ESRCH",
        Some(4) => "EINTR",
        Some(5) => "EIO",
        Some(11) => "EAGAIN",
        Some(13) => "EACCES",
        Some(22) => "EINVAL",
        _ => "EIO",
    }
}

fn errno_op_error(err: NodeCoreError, context: &str) -> NodeOpError {
    let source = match &err {
        NodeCoreError::PermissionDenied { source }
        | NodeCoreError::NotFound { source }
        | NodeCoreError::Io { source, .. } => Some(source),
        _ => None,
    };
    if let Some(source) = source {
        let code = errno_code_str(source.raw_os_error());
        return NodeOpError::new("Error", Some(code), format!("{context}: {source}"));
    }
    NodeOpError::from_core(err)
}

#[op2(fast)]
fn op_node_os_get_priority(#[smi] pid: i32) -> Result<i32, NodeOpError> {
    os_get_priority(pid).map_err(|err| errno_op_error(err, "uv_os_getpriority"))
}

#[op2(fast)]
fn op_node_os_set_priority(#[smi] pid: i32, #[smi] priority: i32) -> Result<(), NodeOpError> {
    os_set_priority(pid, priority).map_err(|err| errno_op_error(err, "uv_os_setpriority"))
}

// ---------------------------------------------------------------------------
// process ops
// ---------------------------------------------------------------------------

#[op2]
#[serde]
fn op_node_process_info(state: &mut OpState) -> ProcessInfoDto {
    let mut argv: Vec<String> = std::env::args_os()
        .filter_map(|a| a.into_string().ok())
        .collect();
    if argv.is_empty() {
        argv.push("vjs".to_owned());
    }
    let argv0 = argv[0].clone();
    let exe = exec_path().unwrap_or_else(|_| argv0.clone());
    if let Some(script_argv) = state.try_borrow::<crate::runtime::ScriptArgv>() {
        argv.clone_from(&script_argv.0);
    }
    let (stdout_is_tty, stderr_is_tty) =
        if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>() {
            (sinks.is_stdout_tty(), sinks.is_stderr_tty())
        } else {
            (
                std::io::stdout().is_terminal(),
                std::io::stderr().is_terminal(),
            )
        };
    // Custom embedder stdin (vael:stdio) is not a terminal unless forced (NTTY-01).
    let custom_stdin_terminal = state
        .try_borrow::<vaeljs_builtins::stdio::Stdin>()
        .map(|stdin| stdin.is_terminal());
    let forced_tty = state
        .try_borrow::<crate::host_bridge::HostIoSinks>()
        .and_then(|sinks| sinks.force_tty);
    let stdin_is_tty = match forced_tty {
        Some(forced) => forced,
        None => custom_stdin_terminal.unwrap_or_else(|| std::io::stdin().is_terminal()),
    };
    #[cfg(feature = "native-addons")]
    let napi = state
        .try_borrow::<NativeAddonsAllowed>()
        .is_some_and(|allowed| allowed.0)
        .then_some(vaeljs_napi::ABI_VERSION_STR);
    ProcessInfoDto {
        argv,
        argv0,
        exec_path: exe,
        exec_argv: state
            .try_borrow::<crate::runtime::ScriptExecArgv>()
            .map_or_else(Vec::new, |argv| argv.0.clone()),
        pid: pid(),
        platform: os_platform(),
        arch: os_arch(),
        version: "v22.0.0",
        versions: ProcessVersionsDto {
            #[cfg(feature = "native-addons")]
            napi,
            node: "22.0.0",
            vjs: env!("CARGO_PKG_VERSION"),
            v8: v8::VERSION_STRING,
        },
        stdin_is_tty,
        stdout_is_tty,
        stderr_is_tty,
        has_unix_identity: process_identity_available(),
    }
}

#[op2]
#[string]
fn op_node_process_exec_path() -> Result<String, NodeOpError> {
    exec_path().map_err(NodeOpError::from_core)
}

#[op2(nofast)]
#[number]
fn op_node_process_write_stdout<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
) -> Result<usize, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>()
        && sinks.stdout.is_some()
    {
        sinks
            .write_stdout(&bytes)
            .map_err(|err| NodeOpError::new("Error", Some("EIO"), err.to_string()))?;
        return Ok(bytes.len());
    }
    write_stdout(&bytes).map_err(NodeOpError::from_core)
}

#[op2(nofast)]
#[number]
fn op_node_process_write_stderr<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
) -> Result<usize, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>()
        && sinks.stderr.is_some()
    {
        sinks
            .write_stderr(&bytes)
            .map_err(|err| NodeOpError::new("Error", Some("EIO"), err.to_string()))?;
        return Ok(bytes.len());
    }
    write_stderr(&bytes).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_process_cwd() -> Result<String, NodeOpError> {
    cwd()
        .map_err(NodeOpError::from_core)
        .and_then(path_to_string)
}

#[op2(fast)]
fn op_node_process_chdir(state: &mut OpState, #[string] dir: String) -> Result<(), NodeOpError> {
    if state
        .try_borrow::<NodeProcessState>()
        .is_some_and(|process| process.is_worker)
    {
        // Workers share the process working directory with their parent, so
        // Node makes `process.chdir()` unavailable instead of racing.
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_WORKER_UNSUPPORTED_OPERATION"),
            "process.chdir() is not supported in workers",
        ));
    }
    // In checked mode `chdir` is a privileged control effect: gate it on
    // `sys:control` for the `cwd` resource instead of silently rebasing
    // the process working directory under anchored relative paths.
    match state.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
        Some(perm) if perm.is_unrestricted_fast_path() => {}
        Some(perm) => {
            let engine = std::sync::Arc::clone(&perm.engine);
            crate::perm_state::check_sys(
                &engine,
                vaeljs_module_policy::permissions::SysVerb::Control,
                "cwd",
                "chdir",
                "node:process",
                "process.chdir",
            )
            .map_err(|denied| {
                NodeOpError::new(
                    "Error",
                    Some("ERR_ACCESS_DENIED"),
                    format!("Permission denied: {}", denied.verb.name()),
                )
            })?;
        }
        // Missing permission state fails closed.
        None => {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: sys:control",
            ));
        }
    }
    chdir(dir).map_err(NodeOpError::from_core)
}

/// Runtime permission gate for `node:process` env access. Denials use the
/// Node error code `ERR_ACCESS_DENIED` (never the Vael spelling).
fn check_node_env(
    state: &OpState,
    verb: vaeljs_module_policy::permissions::EnvVerb,
    key: &str,
    operation: &str,
) -> Result<(), NodeOpError> {
    let Some(perm) = state.try_borrow::<crate::perm_state::PermissionRuntimeState>() else {
        // Missing permission state fails closed.
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            format!(
                "Permission denied: {}",
                vaeljs_module_policy::permissions::Verb::Env(verb).name()
            ),
        ));
    };
    if perm.is_unrestricted_fast_path() {
        return Ok(());
    }
    crate::perm_state::check_env(&perm.engine, verb, key, "node:process", operation).map_err(
        |denied| {
            NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                format!("Permission denied: {}", denied.verb.name()),
            )
        },
    )
}

#[op2(fast)]
fn op_node_process_env_gate(
    state: &mut OpState,
    #[string] key: String,
    #[string] verb: &str,
) -> Result<bool, NodeOpError> {
    let verb = match verb {
        "read" => vaeljs_module_policy::permissions::EnvVerb::Read,
        "list" => vaeljs_module_policy::permissions::EnvVerb::List,
        "write" => vaeljs_module_policy::permissions::EnvVerb::Write,
        "remove" => vaeljs_module_policy::permissions::EnvVerb::Remove,
        _ => {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: env:unknown",
            ));
        }
    };
    check_node_env(state, verb, &key, "process.env")?;
    Ok(true)
}

/// Aggregate `env:list` gate for `process.env` enumeration: zero list
/// permission at all throws instead of silently yielding no keys.
#[op2(fast)]
fn op_node_process_env_list_gate(state: &mut OpState) -> Result<bool, NodeOpError> {
    let Some(perm) = state.try_borrow::<crate::perm_state::PermissionRuntimeState>() else {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: env:list",
        ));
    };
    if perm.is_unrestricted_fast_path() {
        return Ok(true);
    }
    let engine = std::sync::Arc::clone(&perm.engine);
    let cwd = perm.startup_cwd.clone();
    // Candidate keys from the same sources as the entries snapshot:
    // zero listable candidates (with a non-empty universe) also fails
    // closed, so a read-only surface cannot enumerate at all.
    let candidates: Vec<String> =
        if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            store
                .process_entries()
                .into_iter()
                .map(|(key, _)| key)
                .collect()
        } else if let Some(process) = state.try_borrow::<NodeProcessState>()
            && let Some(env) = process.env.as_ref()
        {
            env.keys().cloned().collect()
        } else {
            env_entries().into_iter().map(|(key, _)| key).collect()
        };
    if crate::perm_state::env_list_gate_denied(
        &engine,
        &cwd,
        &candidates,
        "node:process",
        "process.env",
    ) {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: env:list",
        ));
    }
    Ok(true)
}

/// Shared direct per-key env read: checks only `env:read` on this
/// single key and reads it straight from the env store.
fn node_process_env_get_impl(
    state: &mut OpState,
    key: &str,
) -> Result<Option<String>, NodeOpError> {
    check_node_env(
        state,
        vaeljs_module_policy::permissions::EnvVerb::Read,
        key,
        "process.env",
    )?;
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        return Ok(store.process_get(key));
    }
    if let Some(process) = state.try_borrow::<NodeProcessState>()
        && let Some(env) = process.env.as_ref()
    {
        return Ok(env.get(key).cloned());
    }
    if key.is_empty() || key.contains('\0') || key.contains('=') {
        return Ok(None);
    }
    env_get(key).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_process_env_get(
    state: &mut OpState,
    #[string] key: String,
) -> Result<Option<String>, NodeOpError> {
    node_process_env_get_impl(state, &key)
}

/// Direct per-key read for `process.env` cache misses: checks only
/// `env:read` on this single key and reads it straight from the env
/// store, so a read-only grant without `env:list` still resolves
/// `process.env.KEY` (the filtered snapshot cache cannot serve it).
#[op2]
#[string]
fn op_node_process_env_get_one(
    state: &mut OpState,
    #[string] key: String,
) -> Result<Option<String>, NodeOpError> {
    node_process_env_get_impl(state, &key)
}

#[op2(fast)]
fn op_node_process_env_set(
    state: &mut OpState,
    #[string] key: &str,
    #[string] value: &str,
) -> Result<bool, NodeOpError> {
    check_node_env(
        state,
        vaeljs_module_policy::permissions::EnvVerb::Write,
        key,
        "process.env",
    )?;
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        store
            .process_set(key, value)
            .map_err(|error| NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), error.message()))?;
        return Ok(true);
    }
    Ok(false)
}

#[op2(fast)]
fn op_node_process_env_delete(
    state: &mut OpState,
    #[string] key: &str,
) -> Result<bool, NodeOpError> {
    check_node_env(
        state,
        vaeljs_module_policy::permissions::EnvVerb::Remove,
        key,
        "process.env",
    )?;
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        store.process_delete(key);
        return Ok(true);
    }
    Ok(false)
}

#[op2]
#[serde]
fn op_node_process_env_entries(state: &mut OpState) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> =
        if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            store.process_entries()
        } else if let Some(process) = state.try_borrow::<NodeProcessState>()
            && let Some(env) = process.env.as_ref()
        {
            let mut entries: Vec<(String, String)> = env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            entries
        } else {
            env_entries()
        };
    // Scoped enumeration for the JS snapshot cache: only keys allowed by
    // both `env:list` and `env:read` are exposed, so a denied value can
    // never be served from the cache after a revocation.
    // Missing permission state fails closed (no entries exposed).
    match state.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
        None => return Vec::new(),
        Some(perm) if perm.is_unrestricted_fast_path() => {}
        Some(perm) => {
            let engine = std::sync::Arc::clone(&perm.engine);
            entries.retain(|(key, _)| {
                crate::perm_state::check_env(
                    &engine,
                    vaeljs_module_policy::permissions::EnvVerb::List,
                    key,
                    "node:process",
                    "process.env",
                )
                .is_ok()
                    && crate::perm_state::check_env(
                        &engine,
                        vaeljs_module_policy::permissions::EnvVerb::Read,
                        key,
                        "node:process",
                        "process.env",
                    )
                    .is_ok()
            });
        }
    }
    entries
}

#[op2]
#[string]
fn op_node_process_hrtime_nanos() -> String {
    hrtime_nanos().to_string()
}

#[op2(fast)]
fn op_node_process_hrtime_millis() -> f64 {
    vaeljs_node_core::process::hrtime_millis()
}

/// Cumulative host event-loop idle milliseconds (time the runtime spent
/// parked in `poll_event_loop`/`run_event_loop` futures), backing
/// `performance.eventLoopUtilization()` on V8. The counter lives in
/// `runtime.rs` (`track_event_loop_idle`) and is read here via OpState-free
/// thread-local access on the isolate thread.
#[op2(fast)]
fn op_node_process_event_loop_idle_millis() -> f64 {
    crate::runtime::event_loop_idle_nanos() as f64 / 1_000_000.0
}

#[op2(fast)]
fn op_node_process_epoch_millis() -> f64 {
    vaeljs_node_core::process::hrtime_epoch_millis()
}

#[op2]
fn op_node_process_getuid<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match process_uid() {
        Some(value) => v8::Integer::new_from_unsigned(scope, value).into(),
        None => v8::undefined(scope).into(),
    }
}

#[op2]
fn op_node_process_geteuid<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match process_euid() {
        Some(value) => v8::Integer::new_from_unsigned(scope, value).into(),
        None => v8::undefined(scope).into(),
    }
}

#[op2]
fn op_node_process_getgid<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match process_gid() {
        Some(value) => v8::Integer::new_from_unsigned(scope, value).into(),
        None => v8::undefined(scope).into(),
    }
}

#[op2]
fn op_node_process_getegid<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match process_egid() {
        Some(value) => v8::Integer::new_from_unsigned(scope, value).into(),
        None => v8::undefined(scope).into(),
    }
}

#[op2]
fn op_node_process_getgroups<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let groups = process_groups().map_err(NodeOpError::from_core)?;
    let values: Vec<v8::Local<'s, v8::Value>> = groups
        .into_iter()
        .map(|value| v8::Integer::new_from_unsigned(scope, value).into())
        .collect();
    Ok(v8::Array::new_with_elements(scope, &values).into())
}

#[op2]
fn op_node_process_get_exit_code<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let code = state
        .borrow::<Rc<RefCell<ProcessExitState>>>()
        .borrow()
        .exit_code;
    match code {
        Some(c) => v8::Integer::new(scope, c).into(),
        None => v8::undefined(scope).into(),
    }
}

#[op2]
fn op_node_process_set_exit_code(state: &mut OpState, #[smi] code: Option<i32>) {
    state
        .borrow::<Rc<RefCell<ProcessExitState>>>()
        .borrow_mut()
        .exit_code = code;
}

#[op2(fast)]
fn op_node_process_exit<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    code: v8::Local<'s, v8::Value>,
) {
    let parsed = if code.is_undefined() || code.is_null() {
        None
    } else {
        code.int32_value(scope)
    };
    let exit_state = state.borrow::<Rc<RefCell<ProcessExitState>>>().clone();
    {
        let mut guard = exit_state.borrow_mut();
        guard.exited = true;
        if let Some(c) = parsed {
            guard.exit_code = Some(c);
        } else if guard.exit_code.is_none() {
            guard.exit_code = Some(0);
        }
        guard.exit_notify.notify_waiters();
    }
    scope.terminate_execution();
}

#[op2]
#[serde]
fn op_node_process_hrtime_parts() -> (u64, u64) {
    hrtime_parts()
}

#[op2]
#[serde]
fn op_node_process_env_version(state: &mut OpState) -> u64 {
    let store_version = state
        .try_borrow::<crate::runtime::WorkerEnvStore>()
        .map(|store| store.version())
        .unwrap_or(0);
    // Fold the permission revision in so a `revokeSync` invalidates the JS
    // snapshot cache in `events.js` even when the store itself is unchanged.
    let revision = state
        .try_borrow::<crate::perm_state::PermissionRuntimeState>()
        .map_or(0, |perm| {
            if perm.is_unrestricted_fast_path() {
                0
            } else {
                perm.engine.revision()
            }
        });
    store_version.wrapping_add(revision.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

#[op2(fast)]
fn op_node_process_ppid() -> u32 {
    process_ppid()
}

#[op2(fast)]
fn op_node_process_umask(
    state: &mut OpState,
    scope: &mut v8::PinScope<'_, '_>,
    code: v8::Local<'_, v8::Value>,
) -> Result<u32, NodeOpError> {
    let mask = if code.is_null() || code.is_undefined() {
        None
    } else {
        Some(
            code.uint32_value(scope)
                .ok_or_else(|| NodeOpError::type_err("umask must be a number"))?,
        )
    };
    let is_worker = process_is_worker(state);
    if mask.is_some() && is_worker {
        return Err(worker_unsupported(
            "Setting process.umask() is not supported in workers",
        ));
    }
    process_umask_for_role_fn(is_worker, mask).map_err(|err| errno_op_error(err, "umask"))
}

#[op2(fast)]
fn op_node_process_kill(#[smi] pid: i32, #[smi] signal: i32) -> Result<(), NodeOpError> {
    process_kill_fn(pid, signal).map_err(|err| errno_op_error(err, "kill"))
}

#[op2(fast)]
fn op_node_process_setuid(state: &mut OpState, uid: u32) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setuid() is not supported in workers",
        ));
    }
    process_setuid(uid).map_err(|err| errno_op_error(err, "setuid"))
}

#[op2(fast)]
fn op_node_process_setuid_by_name(
    state: &mut OpState,
    #[string] name: String,
) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setuid() is not supported in workers",
        ));
    }
    process_setuid_by_name(&name).map_err(|err| errno_op_error(err, "setuid"))
}

#[op2(fast)]
fn op_node_process_seteuid(state: &mut OpState, uid: u32) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.seteuid() is not supported in workers",
        ));
    }
    process_seteuid(uid).map_err(|err| errno_op_error(err, "seteuid"))
}

#[op2(fast)]
fn op_node_process_setgid(state: &mut OpState, gid: u32) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setgid() is not supported in workers",
        ));
    }
    process_setgid(gid).map_err(|err| errno_op_error(err, "setgid"))
}

#[op2(fast)]
fn op_node_process_setgid_by_name(
    state: &mut OpState,
    #[string] name: String,
) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setgid() is not supported in workers",
        ));
    }
    process_setgid_by_name(&name).map_err(|err| errno_op_error(err, "setgid"))
}

#[op2(fast)]
fn op_node_process_setegid(state: &mut OpState, gid: u32) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setegid() is not supported in workers",
        ));
    }
    process_setegid(gid).map_err(|err| errno_op_error(err, "setegid"))
}

#[op2]
fn op_node_process_setgroups(
    state: &mut OpState,
    #[serde] groups: Vec<u32>,
) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.setgroups() is not supported in workers",
        ));
    }
    process_setgroups(&groups).map_err(|err| errno_op_error(err, "setgroups"))
}

#[op2(fast)]
fn op_node_process_initgroups(
    state: &mut OpState,
    #[string] user: String,
    gid: u32,
) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.initgroups() is not supported in workers",
        ));
    }
    process_initgroups(&user, gid).map_err(|err| errno_op_error(err, "initgroups"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessResourceUsageDto {
    #[serde(rename = "userCPUTime")]
    user_cpu_time: u64,
    #[serde(rename = "systemCPUTime")]
    system_cpu_time: u64,
    #[serde(rename = "maxRSS")]
    max_rss: u64,
    shared_memory_size: u64,
    unshared_data_size: u64,
    unshared_stack_size: u64,
    minor_page_fault: u64,
    major_page_fault: u64,
    swapped_out: u64,
    fs_read: u64,
    fs_write: u64,
    ipc_sent: u64,
    ipc_received: u64,
    signals_count: u64,
    voluntary_context_switches: u64,
    involuntary_context_switches: u64,
}

#[op2]
#[serde]
fn op_node_process_resource_usage() -> ProcessResourceUsageDto {
    let usage = process_resource_usage();
    ProcessResourceUsageDto {
        user_cpu_time: usage.user_cpu_time_us,
        system_cpu_time: usage.system_cpu_time_us,
        max_rss: usage.max_rss,
        shared_memory_size: usage.shared_memory_size,
        unshared_data_size: usage.unshared_data_size,
        unshared_stack_size: usage.unshared_stack_size,
        minor_page_fault: usage.minor_page_faults,
        major_page_fault: usage.major_page_faults,
        swapped_out: usage.swapped_out,
        fs_read: usage.fs_read,
        fs_write: usage.fs_write,
        ipc_sent: usage.ipc_sent,
        ipc_received: usage.ipc_received,
        signals_count: usage.signals_count,
        voluntary_context_switches: usage.voluntary_context_switches,
        involuntary_context_switches: usage.involuntary_context_switches,
    }
}

#[op2(fast)]
#[number]
fn op_node_process_rss() -> u64 {
    process_resident_bytes()
}

#[op2]
#[serde]
fn op_node_process_thread_cpu_usage() -> (u64, u64) {
    process_thread_cpu_times()
}

#[op2(fast)]
#[number]
fn op_node_process_constrained_memory() -> u64 {
    process_constrained_memory()
}

#[op2(fast)]
fn op_node_process_abort(state: &mut OpState) -> Result<(), NodeOpError> {
    if process_is_worker(state) {
        return Err(worker_unsupported(
            "process.abort() is not supported in workers",
        ));
    }
    vaeljs_node_core::tty::restore_all_raw_modes();
    std::process::abort()
}

// ---------------------------------------------------------------------------
// tty + stdin ops
// ---------------------------------------------------------------------------

#[op2]
#[serde]
fn op_node_tty_window_size(state: &mut OpState, fd: f64) -> Option<(u16, u16)> {
    let fd = validated_tty_fd(fd)?;
    if tty_fd_blocked_by_custom_io(state, fd) {
        return None;
    }
    vaeljs_node_core::tty::window_size(i64::from(fd))
}

#[op2(fast)]
fn op_node_tty_set_raw_mode(state: &mut OpState, fd: f64, raw: bool) -> bool {
    let Some(fd) = validated_tty_fd(fd) else {
        return false;
    };
    if tty_fd_blocked_by_custom_io(state, fd) {
        return false;
    }
    if raw {
        // Per-isolate stream counting: acquire the one global lease only
        // on this isolate's 0 -> 1 transition; further streams sharing the
        // fd just increment the local count.
        let Some(process) = state.try_borrow_mut::<NodeProcessState>() else {
            return vaeljs_node_core::tty::acquire_raw_mode(fd);
        };
        let existing = process.raw_mode_fds.get(&fd).copied().unwrap_or(0);
        if existing == 0 && !vaeljs_node_core::tty::acquire_raw_mode(fd) {
            return false;
        }
        let count = process.raw_mode_fds.entry(fd).or_insert(0);
        match count.checked_add(1) {
            Some(next) => {
                *count = next;
                true
            }
            None => false,
        }
    } else {
        // Only this isolate's own acquisitions count: decrement if held,
        // and release the global lease only when the count reaches zero.
        // A sibling isolate with count 0 is a no-op.
        let held = state
            .try_borrow::<NodeProcessState>()
            .map(|process| process.raw_mode_fds.get(&fd).copied().unwrap_or(0))
            .unwrap_or(0);
        if held == 0 {
            return true;
        }
        if held > 1 {
            if let Some(process) = state.try_borrow_mut::<NodeProcessState>()
                && let Some(count) = process.raw_mode_fds.get_mut(&fd)
            {
                *count -= 1;
            }
            return true;
        }
        let ok = vaeljs_node_core::tty::release_raw_mode_lease(fd);
        if ok && let Some(process) = state.try_borrow_mut::<NodeProcessState>() {
            process.raw_mode_fds.remove(&fd);
        }
        ok
    }
}

#[op2(fast)]
fn op_node_tty_restore_all_raw_modes(state: &mut OpState) -> bool {
    // Release only this isolate's leases; a sibling isolate's raw mode
    // must survive this runtime's exit.
    if let Some(process) = state.try_borrow_mut::<NodeProcessState>() {
        process.release_raw_mode_leases();
    }
    true
}

#[op2]
fn op_node_tty_read<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    fd: f64,
    #[smi] max_bytes: i32,
) -> Option<v8::Local<'s, v8::Value>> {
    let fd = validated_tty_fd(fd)?;
    if tty_fd_blocked_by_custom_io(state, fd) {
        return None;
    }
    let cap = usize::try_from(max_bytes.max(0))
        .unwrap_or(0)
        .min(1024 * 1024);
    let bytes = vaeljs_node_core::tty::read_fd_polled(fd, cap)?;
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    let array = v8::Uint8Array::new(scope, buffer, 0, len).unwrap();
    Some(array.into())
}

#[op2(nofast)]
fn op_node_tty_write<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    fd: f64,
    data: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let Some(fd) = validated_tty_fd(fd) else {
        return Err(NodeOpError::new(
            "Error",
            Some("ENOTTY"),
            "fd is not a terminal",
        ));
    };
    if tty_fd_blocked_by_custom_io(state, fd) {
        return Err(NodeOpError::new(
            "Error",
            Some("ENOTTY"),
            "fd is owned by a custom host I/O sink",
        ));
    }
    vaeljs_node_core::tty::write_fd(fd, &bytes)
        .map(|_| ())
        .map_err(NodeOpError::from_core)
}

#[op2]
fn op_node_process_read_stdin<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] max_bytes: i32,
) -> Option<v8::Local<'s, v8::Value>> {
    let cap = usize::try_from(max_bytes.max(0))
        .unwrap_or(0)
        .min(1024 * 1024);
    if cap == 0 {
        return None;
    }
    let bytes = if let Some(stdin) = state.try_borrow::<vaeljs_builtins::stdio::Stdin>() {
        // Host stdin can block forever on a terminal/pipe; only read when
        // the descriptor is already readable. Custom embedder readers
        // (in-memory cursors etc.) are read directly.
        if stdin.is_host_stdin() && !vaeljs_node_core::tty::poll_readable(0, 0) {
            return None;
        }
        match stdin.read(cap) {
            Ok(bytes) => bytes,
            Err(_) => return None,
        }
    } else {
        // No embedder stdin installed: gate fd 0 with a zero-timeout poll
        // so the JS thread never blocks, then read via std::io stdin (this
        // path serves piped stdin, which is not a TTY).
        if !vaeljs_node_core::tty::poll_readable(0, 0) {
            return None;
        }
        use std::io::Read as _;
        let handle = std::io::stdin();
        let mut buf = vec![0u8; cap];
        match handle.lock().read(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                buf
            }
            Err(_) => return None,
        }
    };
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    let array = v8::Uint8Array::new(scope, buffer, 0, len).unwrap();
    Some(array.into())
}

#[op2(nofast)]
fn op_node_process_write_stdout_string(
    state: &mut OpState,
    #[string] text: String,
) -> Result<(), NodeOpError> {
    write_stdout_text(state, true, &text)
}

#[op2(nofast)]
fn op_node_process_write_stderr_string(
    state: &mut OpState,
    #[string] text: String,
) -> Result<(), NodeOpError> {
    write_stdout_text(state, false, &text)
}

fn write_stdout_text(state: &mut OpState, stdout: bool, text: &str) -> Result<(), NodeOpError> {
    if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>() {
        let result = if stdout {
            sinks.write_stdout(text.as_bytes())
        } else {
            sinks.write_stderr(text.as_bytes())
        };
        return result.map_err(|err| {
            NodeOpError::new(
                "Error",
                Some(errno_code_str(err.raw_os_error())),
                err.to_string(),
            )
        });
    }
    if stdout {
        write_stdout(text.as_bytes())
            .map(|_| ())
            .map_err(NodeOpError::from_core)
    } else {
        write_stderr(text.as_bytes())
            .map(|_| ())
            .map_err(NodeOpError::from_core)
    }
}

// ---------------------------------------------------------------------------
// process lifecycle + signals
// ---------------------------------------------------------------------------

#[op2(fast)]
fn op_node_process_register_lifecycle<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    hooks: v8::Local<'s, v8::Object>,
) {
    let read_fn = |name: &str| -> Option<v8::Global<v8::Function>> {
        let key = v8::String::new(scope, name)?;
        let value = hooks.get(scope, key.into())?;
        let func = v8::Local::<v8::Function>::try_from(value).ok()?;
        Some(v8::Global::new(scope, func))
    };
    let lifecycle = state.borrow_mut::<crate::runtime::ProcessLifecycleState>();
    lifecycle.finish = read_fn("finish");
    lifecycle.finish_fatal = read_fn("finishFatal");
    lifecycle.signal = read_fn("signal");
    lifecycle.unhandled = read_fn("unhandled");
}

/// Dispatches an unhandled rejection to the JS `node:process` listeners
/// through the privately registered lifecycle hook (never a guest-visible
/// property on the `process` object).
#[op2(nofast)]
fn op_node_process_dispatch_unhandled<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    reason: v8::Local<'s, v8::Value>,
    promise: v8::Local<'s, v8::Value>,
) -> bool {
    let func_global = {
        let borrowed = state.borrow::<crate::runtime::ProcessLifecycleState>();
        borrowed.unhandled.clone()
    };
    let Some(func_global) = func_global else {
        return false;
    };
    let func = v8::Local::new(scope, &func_global);
    let receiver = v8::undefined(scope);
    match func.call(scope, receiver.into(), &[reason, promise]) {
        Some(value) => value.is_true(),
        None => false,
    }
}

#[op2(fast)]
fn op_node_process_signal_subscribe(state: &mut OpState, #[string] name: String) -> bool {
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    {
        if crate::worker_threads::is_worker() {
            return false;
        }
        let Some(signal) = vaeljs_std::os::signals::Signal::from_name(&name) else {
            return false;
        };
        // Already subscribed for this signal: don't churn dispatcher slots.
        if state
            .borrow::<crate::runtime::ProcessSignalState>()
            .subscriptions
            .contains_key(&name)
        {
            return true;
        }
        // Borrow the shared wake state first, then subscribe.
        let (pending, notify, alive) = {
            let signals = state.borrow::<crate::runtime::ProcessSignalState>();
            (
                std::sync::Arc::clone(&signals.pending),
                std::sync::Arc::clone(&signals.notify),
                std::sync::Arc::clone(&signals.alive),
            )
        };
        let callback_pending = std::sync::Arc::clone(&pending);
        let callback_notify = std::sync::Arc::clone(&notify);
        let callback_alive = std::sync::Arc::clone(&alive);
        match vaeljs_std::os::signals::subscribe(
            signal,
            std::sync::Arc::new(move |sig| {
                if !callback_alive.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                // Bounded queue of Copy signal tags: no per-signal String
                // allocation, and a signal flood cannot grow memory.
                let mut pending = callback_pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if pending.len() < crate::runtime::MAX_PENDING_PROCESS_SIGNALS {
                    pending.push_back(sig);
                }
                drop(pending);
                callback_notify.notify_waiters();
            }),
        ) {
            Ok(subscription) => {
                state
                    .borrow_mut::<crate::runtime::ProcessSignalState>()
                    .subscriptions
                    .insert(name, subscription);
                true
            }
            Err(_) => false,
        }
    }
    #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
    {
        let _ = (state, name);
        false
    }
}

#[op2(fast)]
fn op_node_process_signal_unsubscribe(state: &mut OpState, #[string] name: String) -> bool {
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    {
        state
            .borrow_mut::<crate::runtime::ProcessSignalState>()
            .subscriptions
            .remove(&name)
            .is_some()
    }
    #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
    {
        let _ = (state, name);
        false
    }
}

// ---------------------------------------------------------------------------
// buffer ops
// ---------------------------------------------------------------------------

#[op2(nofast)]
fn op_node_reject_sab<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    if value.is_shared_array_buffer() {
        return Err(NodeOpError::type_err(
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let Some(buffer) = view.buffer(scope) else {
            return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
        };
        if buffer.was_detached() {
            return Err(NodeOpError::type_err("ArrayBufferView buffer is detached"));
        }
        if buffer.is_immutable() {
            return Err(NodeOpError::type_err("ArrayBufferView buffer is immutable"));
        }
        if buffer.get_backing_store().is_shared() {
            return Err(NodeOpError::type_err(
                "SharedArrayBuffer-backed inputs are not supported",
            ));
        }
        if v8_view_is_detached_or_oob(scope, pristine_view_validators(state), view, buffer) {
            return Err(NodeOpError::type_err(
                "ArrayBufferView buffer is detached or out of bounds",
            ));
        }
    }
    Ok(())
}

fn v8_string_too_long() -> NodeOpError {
    NodeOpError::range_err(
        Some("ERR_STRING_TOO_LONG"),
        "Cannot create a string longer than the maximum length",
    )
}

/// Builds a V8 string from UTF-16 units with a fallible reservation —
/// never an infallible scratch allocation.
fn v8_string_from_utf16<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    units: impl Iterator<Item = u16>,
    count: usize,
) -> Result<v8::Local<'s, v8::String>, NodeOpError> {
    let mut buffer: Vec<u16> = Vec::new();
    buffer
        .try_reserve_exact(count)
        .map_err(|_| NodeOpError::range_err(Some("ENOMEM"), "buffer allocation failed"))?;
    buffer.extend(units);
    v8::String::new_from_two_byte(scope, &buffer, v8::NewStringType::Normal)
        .ok_or_else(v8_string_too_long)
}

/// Builds a V8 string from a Rust string explicitly, never via
/// V8's UTF-8 string constructor (which transcodes non-ASCII input
/// through an infallible internal scratch allocation): one-byte for pure ASCII
/// (hex/base64/ascii/all-ASCII UTF-8 output), and an exactly,
/// fallibly reserved UTF-16 (`new_from_two_byte`) construction for
/// non-ASCII output — so valid strings are never rejected solely for
/// their UTF-8 size.
fn v8_string_from_rust_str<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    text: &str,
) -> Result<v8::Local<'s, v8::String>, NodeOpError> {
    if text.is_ascii() {
        return v8::String::new_from_one_byte(scope, text.as_bytes(), v8::NewStringType::Normal)
            .ok_or_else(v8_string_too_long);
    }
    let units = text.encode_utf16().count();
    if units > MAX_STRING_LENGTH {
        return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
            limit: MAX_STRING_LENGTH,
            actual: Some(units),
        }));
    }
    v8_string_from_utf16(scope, text.encode_utf16(), units)
}

#[op2]
fn op_node_buffer_encode<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    bytes: v8::Local<'s, v8::Value>,
    #[string] encoding: String,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let enc = parse_encoding(&encoding)?;
    let type_msg = "bytes must be a TypedArray or DataView";
    // Resolve the view in place (detached/shared/out-of-bounds rejected,
    // including shrunk-resizable fixed views) and enforce
    // `MAX_STRING_LENGTH` against the exact UTF-16 length BEFORE any
    // allocation — for UTF-8 even when the input is malformed, via the
    // allocation-free `utf8_chunks` lossy lengths.
    let (store, start, end) =
        v8_view_store_slice(scope, pristine_view_validators(state), bytes, type_msg)?;
    let slice = v8_store_slice(&store, start, end)?;
    match enc {
        Encoding::Utf8 => {
            let (units, _) = utf8_lossy_lengths(slice);
            if units > MAX_STRING_LENGTH {
                return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                    limit: MAX_STRING_LENGTH,
                    actual: Some(units),
                }));
            }
            if let Ok(text) = std::str::from_utf8(slice) {
                // Valid UTF-8: pure-ASCII output goes one-byte in place;
                // non-ASCII output uses the fallibly reserved UTF-16
                // construction (never V8's UTF-8 constructor, whose
                // internal transcoding scratch is infallible). The UTF-16 length
                // was just proven to fit `MAX_STRING_LENGTH`.
                if text.is_ascii() {
                    let text = v8::String::new_from_one_byte(
                        scope,
                        text.as_bytes(),
                        v8::NewStringType::Normal,
                    )
                    .ok_or_else(v8_string_too_long)?;
                    return Ok(text.into());
                }
                let text = v8_string_from_utf16(scope, text.encode_utf16(), units)?;
                return Ok(text.into());
            }
            // Malformed UTF-8: fallible lossy Rust string (single
            // chunk pass, exact reservation), then explicit V8 build.
            let owned = buf_try_encode(slice, enc).map_err(NodeOpError::from_core)?;
            let text = v8_string_from_rust_str(scope, &owned)?;
            Ok(text.into())
        }
        Encoding::Latin1 => {
            // Latin1 source bytes ARE the output code points
            // (U+0000..=U+00FF): build the one-byte V8 string directly.
            if slice.len() > MAX_STRING_LENGTH {
                return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                    limit: MAX_STRING_LENGTH,
                    actual: Some(slice.len()),
                }));
            }
            let text = v8::String::new_from_one_byte(scope, slice, v8::NewStringType::Normal)
                .ok_or_else(v8_string_too_long)?;
            Ok(text.into())
        }
        Encoding::Ascii | Encoding::Hex | Encoding::Base64 | Encoding::Base64Url => {
            let estimate = encode_output_estimate(slice.len(), enc);
            if estimate > MAX_STRING_LENGTH {
                return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                    limit: MAX_STRING_LENGTH,
                    actual: Some(estimate),
                }));
            }
            // Hex/base64/ascii output is ASCII, so the fallible Rust
            // string's bytes are the output bytes for one-byte build.
            let owned = buf_try_encode(slice, enc).map_err(NodeOpError::from_core)?;
            let text =
                v8::String::new_from_one_byte(scope, owned.as_bytes(), v8::NewStringType::Normal)
                    .ok_or_else(v8_string_too_long)?;
            Ok(text.into())
        }
        Encoding::Utf16Le => {
            let units = slice.len() / 2;
            if units > MAX_STRING_LENGTH {
                return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
                    limit: MAX_STRING_LENGTH,
                    actual: Some(units),
                }));
            }
            let owned = buf_try_encode(slice, enc).map_err(NodeOpError::from_core)?;
            let text = v8_string_from_rust_str(scope, &owned)?;
            Ok(text.into())
        }
    }
}

/// Encodes UTF-16LE bytes into a JS string preserving lone surrogates,
/// which a Rust `String` cannot represent.
#[op2]
fn op_node_buffer_encode_utf16<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    bytes: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let bytes = read_v8_bytes_bounded(
        scope,
        pristine_view_validators(state),
        bytes,
        "bytes must be a TypedArray or DataView",
        MAX_STRING_LENGTH.saturating_mul(2),
    )?;
    let units = utf16le_units(&bytes).map_err(NodeOpError::from_core)?;
    let text = v8::String::new_from_two_byte(scope, &units, v8::NewStringType::Normal).ok_or_else(
        || {
            NodeOpError::range_err(
                Some("ERR_STRING_TOO_LONG"),
                "Cannot create a string longer than the maximum length",
            )
        },
    )?;
    Ok(text.into())
}

/// Lexicographic byte comparison without copying either operand.
#[op2(nofast)]
fn op_node_buffer_compare<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    a: v8::Local<'s, v8::Value>,
    b: v8::Local<'s, v8::Value>,
) -> Result<f64, NodeOpError> {
    let type_msg = "bytes must be a TypedArray or DataView";
    // Resolve and validate BOTH operands (detached/shared/out-of-bounds,
    // including materializing each backing store) before borrowing either
    // backing store. Both raw pointers are then fetched before any slice
    // is formed, so zero engine calls occur while a slice is live.
    let (store_a, a_start, a_end) =
        v8_view_store_slice(scope, pristine_view_validators(state), a, type_msg)?;
    let (store_b, b_start, b_end) =
        v8_view_store_slice(scope, pristine_view_validators(state), b, type_msg)?;
    let (a_ptr, a_len) = v8_store_bytes_ptr(&store_a, a_start, a_end)?;
    let (b_ptr, b_len) = v8_store_bytes_ptr(&store_b, b_start, b_end)?;
    // SAFETY: both ranges were validated against their stores' raw byte
    // lengths, both stores stay alive in this scope, and no JavaScript or
    // engine call runs between forming these slices and finishing the
    // comparison below.
    let slice_a = unsafe { std::slice::from_raw_parts(a_ptr, a_len) };
    let slice_b = unsafe { std::slice::from_raw_parts(b_ptr, b_len) };
    for (xv, yv) in slice_a.iter().zip(slice_b.iter()) {
        if xv != yv {
            return Ok(if xv < yv { -1.0 } else { 1.0 });
        }
    }
    Ok(match slice_a.len().cmp(&slice_b.len()) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    })
}

/// Fallibly converts a V8 string to a Rust `String`: length is checked
/// against `max_bytes` first, the output buffer is reserved with
/// `try_reserve_exact`, and `write_utf8_v2` with invalid-UTF-8
/// replacement fills it (lone surrogates become U+FFFD, matching the
/// previous lossy semantics) — never `to_rust_string_lossy`.
fn v8_bounded_buffer_string<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    max_bytes: usize,
) -> Result<String, NodeOpError> {
    let Ok(s) = v8::Local::<v8::String>::try_from(value) else {
        return Err(NodeOpError::type_err("input must be a string"));
    };
    let byte_len = s.utf8_length(scope);
    if s.length() > max_bytes || byte_len > max_bytes {
        return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
            limit: max_bytes,
            actual: None,
        }));
    }
    let mut buffer: Vec<u8> = Vec::new();
    buffer
        .try_reserve_exact(byte_len)
        .map_err(|_| NodeOpError::range_err(Some("ENOMEM"), "buffer allocation failed"))?;
    buffer.resize(byte_len, 0);
    let written = s.write_utf8_v2(
        scope,
        &mut buffer,
        v8::WriteFlags::kReplaceInvalidUtf8,
        None,
    );
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| {
        NodeOpError::from_core(NodeCoreError::InvalidEncoding {
            reason: "invalid utf8 in string input",
        })
    })
}

#[op2]
#[buffer]
fn op_node_buffer_decode<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    input: v8::Local<'s, v8::Value>,
    #[string] encoding: String,
) -> Result<Vec<u8>, NodeOpError> {
    let enc = parse_encoding(&encoding)?;
    let input = v8_bounded_buffer_string(scope, input, MAX_DECODE_INPUT_BYTES)?;
    buf_decode(&input, enc).map_err(NodeOpError::from_core)
}

/// Bounded-output lenient base64 decode for `Buffer#write` prefix
/// semantics: decodes at most `max_bytes` bytes natively (streaming,
/// stopping at `=` or `max_bytes`) without ever copying the whole
/// input string. The V8 string is read in UTF-16 code units
/// (`write_v2` into a fallibly reserved buffer); each code unit
/// `<= 0x7F` maps to its ASCII byte and every unit `> 0x7F` (including
/// each half of a surrogate pair and lone surrogates) maps to the
/// ignored sentinel byte `0xFF` the streaming decoder drops.
///
/// Rope bound, established before any string contents are touched:
/// `max == 0` returns empty in O(1) with zero string access, and
/// `s.length()` is an O(1) header read that never flattens or walks
/// rope nodes. If that total exceeds
/// [`base64_bounded_scan_budget`] the op rejects with
/// `ERR_OUT_OF_RANGE` before any `write_v2`. Only once
/// `total <= scan_budget` is proven does the op read contents, in
/// at most two bounded `write_v2` passes: pass 1 reads at most
/// `2 * max + 16` units (floor 4096) at offset 0 — enough valid
/// symbols to fill `max` output bytes plus slack, so it is the only
/// pass for ordinary valid inputs — and pass 2, taken only when
/// pass 1 neither finished the decoder nor reached the end of the
/// string, reads the remaining units in a single call. Because
/// `total <= scan_budget` was proven in O(1) beforehand, the rope
/// nodes traversed by those at most two calls are strictly bounded
/// by `total`; there is no window loop restarting root traversals.
#[op2]
#[buffer]
fn op_node_buffer_decode_base64_bounded<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    input: v8::Local<'s, v8::Value>,
    max_bytes: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let max = if max_bytes.is_finite() && max_bytes > 0.0 {
        max_bytes as usize
    } else {
        0
    };
    if max == 0 {
        return Ok(Vec::new());
    }
    let Ok(s) = v8::Local::<v8::String>::try_from(input) else {
        return Err(NodeOpError::type_err("input must be a string"));
    };
    let scan_budget = base64_bounded_scan_budget(max);
    // O(1) header read: never flattens or walks rope nodes.
    let total = s.length();
    if total > scan_budget {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            "base64 input exceeds the bounded non-flat traversal budget",
        ));
    }
    let mut decoder = Base64BoundedDecoder::new(max);
    if total == 0 {
        return decoder.finish().map_err(NodeOpError::from_core);
    }
    let alloc_failed = || NodeOpError::range_err(Some("ENOMEM"), "buffer allocation failed");
    // Pass 1: at most `2 * max + 16` units (floor 4096) at offset 0.
    let first_take = total.min(max.saturating_mul(2).saturating_add(16).max(4096));
    let mut units: Vec<u16> = Vec::new();
    units
        .try_reserve_exact(first_take)
        .map_err(|_| alloc_failed())?;
    units.resize(first_take, 0);
    let mut bytes: Vec<u8> = Vec::new();
    bytes
        .try_reserve_exact(first_take)
        .map_err(|_| alloc_failed())?;
    bytes.resize(first_take, 0);
    s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
    for (index, unit) in units.iter().enumerate() {
        bytes[index] = if *unit <= 0x7f { *unit as u8 } else { 0xff };
    }
    if decoder.push_bytes(&bytes).map_err(NodeOpError::from_core)? || first_take == total {
        return decoder.finish().map_err(NodeOpError::from_core);
    }
    // Pass 2: the remainder in one call. `total <= scan_budget` was
    // proven above, so this read is strictly bounded by the budget.
    let rem = total - first_take;
    let mut units: Vec<u16> = Vec::new();
    units.try_reserve_exact(rem).map_err(|_| alloc_failed())?;
    units.resize(rem, 0);
    let mut bytes: Vec<u8> = Vec::new();
    bytes.try_reserve_exact(rem).map_err(|_| alloc_failed())?;
    bytes.resize(rem, 0);
    s.write_v2(
        scope,
        first_take as u32,
        &mut units,
        v8::WriteFlags::empty(),
    );
    for (index, unit) in units.iter().enumerate() {
        bytes[index] = if *unit <= 0x7f { *unit as u8 } else { 0xff };
    }
    decoder.push_bytes(&bytes).map_err(NodeOpError::from_core)?;
    decoder.finish().map_err(NodeOpError::from_core)
}

#[op2(fast)]
#[number]
fn op_node_buffer_byte_length<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    input: v8::Local<'s, v8::Value>,
    #[string] encoding: String,
) -> Result<usize, NodeOpError> {
    let enc = parse_encoding(&encoding)?;
    let input = v8_bounded_buffer_string(scope, input, MAX_DECODE_INPUT_BYTES)?;
    buf_byte_length(&input, enc).map_err(NodeOpError::from_core)
}

#[op2(nofast)]
fn op_node_buffer_is_utf8<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    bytes: v8::Local<'s, v8::Value>,
) -> Result<bool, NodeOpError> {
    // Streamed validation over the backing store: no full copy is made,
    // however large the view is.
    let (store, start, end) = v8_view_store_slice(
        scope,
        pristine_view_validators(state),
        bytes,
        "bytes must be a TypedArray or DataView",
    )?;
    let slice = v8_store_slice(&store, start, end)?;
    let mut validator = Utf8Validator::new();
    for byte in slice {
        if !validator.feed(*byte) {
            return Ok(false);
        }
    }
    Ok(validator.is_complete())
}

#[op2(nofast)]
fn op_node_buffer_is_ascii<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    bytes: v8::Local<'s, v8::Value>,
) -> Result<bool, NodeOpError> {
    let (store, start, end) = v8_view_store_slice(
        scope,
        pristine_view_validators(state),
        bytes,
        "bytes must be a TypedArray or DataView",
    )?;
    let slice = v8_store_slice(&store, start, end)?;
    Ok(slice.iter().all(|byte| *byte <= 0x7f))
}

// ---------------------------------------------------------------------------
// url ops
// ---------------------------------------------------------------------------

fn v8_bounded_url_string<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    field_name: &str,
    max_bytes: usize,
) -> Result<String, NodeOpError> {
    let Ok(s) = v8::Local::<v8::String>::try_from(value) else {
        return Err(NodeOpError::type_err(format!(
            "{field_name} must be a string"
        )));
    };
    let byte_len = s.utf8_length(scope);
    if s.length() > max_bytes || byte_len > max_bytes {
        return Err(NodeOpError::from_core(NodeCoreError::InputTooLarge {
            limit: max_bytes,
            actual: None,
        }));
    }
    // Fallible UTF-8 write (see `v8_bounded_buffer_string`).
    let mut buffer: Vec<u8> = Vec::new();
    buffer
        .try_reserve_exact(byte_len)
        .map_err(|_| NodeOpError::range_err(Some("ENOMEM"), "buffer allocation failed"))?;
    buffer.resize(byte_len, 0);
    let written = s.write_utf8_v2(
        scope,
        &mut buffer,
        v8::WriteFlags::kReplaceInvalidUtf8,
        None,
    );
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| {
        NodeOpError::from_core(NodeCoreError::InvalidEncoding {
            reason: "invalid utf8 in string input",
        })
    })
}

#[op2]
#[string]
fn op_node_url_file_to_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    url_val: v8::Local<'s, v8::Value>,
    windows: Option<bool>,
) -> Result<String, NodeOpError> {
    let url_str =
        v8_bounded_url_string(scope, url_val, "url", vaeljs_node_core::url::MAX_URL_BYTES)?;
    file_url_to_path_with_windows(&url_str, windows)
        .map_err(NodeOpError::from_core)
        .and_then(path_to_string)
}

#[op2]
#[buffer]
fn op_node_url_file_to_path_buffer<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    url_val: v8::Local<'s, v8::Value>,
    windows: Option<bool>,
) -> Result<Vec<u8>, NodeOpError> {
    let url_str =
        v8_bounded_url_string(scope, url_val, "url", vaeljs_node_core::url::MAX_URL_BYTES)?;
    file_url_to_path_bytes_with_windows(&url_str, windows).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_url_path_to_file<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    path_val: v8::Local<'s, v8::Value>,
    windows: Option<bool>,
) -> Result<String, NodeOpError> {
    let path_str = v8_bounded_url_string(
        scope,
        path_val,
        "path",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    path_to_file_url_with_windows(&path_str, windows).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_url_domain_to_ascii<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    domain_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let domain = v8_bounded_url_string(
        scope,
        domain_val,
        "domain",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    domain_to_ascii(&domain).map_err(NodeOpError::from_core)
}

#[op2]
#[string]
fn op_node_url_domain_to_unicode<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    domain_val: v8::Local<'s, v8::Value>,
) -> Result<String, NodeOpError> {
    let domain = v8_bounded_url_string(
        scope,
        domain_val,
        "domain",
        vaeljs_node_core::url::MAX_URL_BYTES,
    )?;
    domain_to_unicode(&domain).map_err(NodeOpError::from_core)
}

// ---------------------------------------------------------------------------
// fs sync ops

#[cfg(feature = "npm")]
fn npm_fs_loader(state: &OpState) -> Result<&crate::npm_loader::NpmLoader, NodeOpError> {
    state
        .try_borrow::<Rc<crate::npm_loader::NpmLoader>>()
        .map(Rc::as_ref)
        .ok_or_else(|| npm_fs_error(vaeljs_npm::virtual_fs::VirtualFsError::NotFound))
}

#[cfg(feature = "npm")]
fn npm_fs_error(error: vaeljs_npm::virtual_fs::VirtualFsError) -> NodeOpError {
    NodeOpError::new("Error", Some(error.code()), error.to_string())
}

#[cfg(feature = "npm")]
struct NpmReadBudget {
    jobs: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
}

#[cfg(feature = "npm")]
impl Default for NpmReadBudget {
    fn default() -> Self {
        Self {
            jobs: Arc::new(Semaphore::new(64)),
            bytes: Arc::new(Semaphore::new(NPM_VIRTUAL_AGGREGATE_READ_BYTES as usize)),
        }
    }
}

#[cfg(feature = "npm")]
impl NpmReadBudget {
    fn reserve(&self, size: u64) -> Result<NpmReadReservation, NodeOpError> {
        if size > DEFAULT_MAX_FS_READ_BYTES {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_FS_FILE_TOO_LARGE"),
                "npm virtual file exceeds the read limit",
            ));
        }
        let exhausted =
            |_| NodeOpError::new("Error", Some("EAGAIN"), "npm virtual read budget exceeded");
        Ok(NpmReadReservation {
            _job: Arc::clone(&self.jobs)
                .try_acquire_owned()
                .map_err(exhausted)?,
            _bytes: Arc::clone(&self.bytes)
                .try_acquire_many_owned(size as u32)
                .map_err(exhausted)?,
        })
    }
}

#[cfg(feature = "npm")]
struct NpmReadReservation {
    _job: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

#[cfg(feature = "npm")]
struct NpmReadSnapshot {
    bytes: Vec<u8>,
    _reservation: NpmReadReservation,
}

#[cfg(feature = "npm")]
impl<'s> deno_core::ToV8<'s> for NpmReadSnapshot {
    type Error = NodeOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let len = self.bytes.len();
        let store = v8::ArrayBuffer::new_backing_store_from_vec(self.bytes).make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        let failure =
            || NodeOpError::new("Error", Some("EIO"), "cannot transfer npm read snapshot");
        let bytes = v8::Uint8Array::new(scope, buffer, 0, len).ok_or_else(failure)?;
        let null = v8::null(scope);
        let key = v8::String::new(scope, "bytes").ok_or_else(failure)?;
        let object = v8::Object::with_prototype_and_properties(
            scope,
            null.into(),
            &[key.into()],
            &[bytes.into()],
        );
        Ok(object.into())
    }
}

#[cfg(feature = "npm")]
#[op2(fast)]
fn op_node_fs_is_npm_path(#[string] path: &str) -> bool {
    vaeljs_node_core::url::npm_fs_path(path).is_some()
}

/// Rust permission gate consulted by the trusted `node:fs` facade before
/// it delegates to any host filesystem op. Returns `true` when allowed
/// (always on the sealed `allow_all` fast path) and throws
/// `ERR_ACCESS_DENIED` before any I/O when the engine denies the verb.
/// Host paths are resolved through the anchored checked resolver
/// (rejecting `..`, NUL bytes, and symlink components) in Rust.
#[op2(fast)]
fn op_node_fs_permission_gate(
    state: &mut OpState,
    #[string] path: String,
    #[string] verb: &str,
    #[string] namespace: &str,
    follow_leaf_allowed: bool,
) -> Result<bool, NodeOpError> {
    use vaeljs_module_policy::permissions::FsVerb;
    let Some(perm) = state.try_borrow::<crate::perm_state::PermissionRuntimeState>() else {
        // Missing permission state fails closed.
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    if perm.is_unrestricted_fast_path() {
        return Ok(true);
    }
    let verb = match verb {
        "read" => FsVerb::Read,
        "list" => FsVerb::List,
        "write" => FsVerb::Write,
        "remove" => FsVerb::Remove,
        "metadata" => FsVerb::Metadata,
        "link" => FsVerb::Link,
        "watch" => FsVerb::Watch,
        _ => {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:unknown",
            ));
        }
    };
    let result = if namespace == "npm" {
        crate::perm_state::check_fs_npm(&perm.engine, verb, &path, "node:fs", "fsPermissionGate")
    } else if namespace == "virtual" {
        crate::perm_state::check_fs_virtual(
            &perm.engine,
            verb,
            &path,
            "node:fs",
            "fsPermissionGate",
        )
    } else {
        let base = perm.startup_cwd.clone();
        crate::perm_state::check_fs_host_checked(
            &perm.engine,
            &base,
            verb,
            &path,
            follow_leaf_allowed,
            "node:fs",
            "fsPermissionGate",
        )
        .map(|_| ())
    };
    result.map(|()| true).map_err(|denied| {
        NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            format!("Permission denied: {}", denied.verb.name()),
        )
    })
}

/// Retained-descriptor gate for `node:fs` fd operations: rechecks the
/// descriptor's tagged authorized path against the live engine on every
/// read/write/stat/truncate/chmod/chown/utimes operation (close is not
/// gated here). Unknown/stdio/virtual descriptors are not host paths and
/// pass through.
#[op2(fast)]
fn op_node_fs_permission_gate_fd(
    state: &mut OpState,
    fd: f64,
    #[string] verb: &str,
) -> Result<bool, NodeOpError> {
    use vaeljs_module_policy::permissions::FsVerb;
    let Some(perm) = state.try_borrow::<crate::perm_state::PermissionRuntimeState>() else {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    if perm.is_unrestricted_fast_path() {
        return Ok(true);
    }
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    let Some((path, readable, writable)) = fd_table.path_info(fd) else {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Permission denied: fs:read",
        ));
    };
    let path_text = path.to_string_lossy().into_owned();
    let base = perm.startup_cwd.clone();
    let engine = std::sync::Arc::clone(&perm.engine);
    let check = |verb: FsVerb| {
        crate::perm_state::check_fs_host_checked(
            &engine,
            &base,
            verb,
            &path_text,
            true,
            "node:fs",
            "fsPermissionGateFd",
        )
        .map(|_| ())
        .map_err(|denied| {
            NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                format!("Permission denied: {}", denied.verb.name()),
            )
        })
    };
    match verb {
        "read" => {
            if !readable {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_ACCESS_DENIED"),
                    "Permission denied: fs:read",
                ));
            }
            check(FsVerb::Read)?;
        }
        "write" => {
            if !writable {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_ACCESS_DENIED"),
                    "Permission denied: fs:write",
                ));
            }
            check(FsVerb::Write)?;
        }
        "metadata" => check(FsVerb::Metadata)?,
        "truncate" => {
            check(FsVerb::Write)?;
            check(FsVerb::Metadata)?;
        }
        _ => {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:unknown",
            ));
        }
    }
    Ok(true)
}

#[cfg(feature = "npm")]
#[op2]
#[buffer]
fn op_node_fs_npm_read(state: &OpState, #[string] path: &str) -> Result<Vec<u8>, NodeOpError> {
    npm_fs_loader(state)?
        .with_virtual_entry(path, |entry| {
            entry.file()?.read(DEFAULT_MAX_FS_READ_BYTES as usize)
        })
        .map_err(npm_fs_error)
}

#[cfg(feature = "npm")]
#[op2]
#[serde]
fn op_node_fs_npm_stat(
    state: &OpState,
    #[string] path: &str,
) -> Result<vaeljs_npm::virtual_fs::VirtualMetadata, NodeOpError> {
    npm_fs_loader(state)?
        .with_virtual_entry(path, |entry| Ok(entry.metadata()))
        .map_err(npm_fs_error)
}

#[cfg(feature = "npm")]
#[op2]
#[serde]
fn op_node_fs_npm_readdir(
    state: &OpState,
    #[string] path: &str,
    recursive: bool,
) -> Result<Vec<vaeljs_npm::virtual_fs::VirtualDirEntry>, NodeOpError> {
    npm_fs_loader(state)?
        .with_virtual_entry(path, |entry| entry.read_dir(recursive))
        .map_err(npm_fs_error)
}
// ---------------------------------------------------------------------------

fn unlink_impl(path: &str) -> Result<(), NodeOpError> {
    let info = lstat(path).map_err(NodeOpError::from_fs)?;
    if info.is_directory {
        return Err(NodeOpError::new(
            "Error",
            Some("EISDIR"),
            "illegal operation on a directory, unlink",
        ));
    }
    remove(path, RemoveOptions { recursive: false }).map_err(NodeOpError::from_fs)
}

fn rm_impl(path: &str, recursive: bool, force: bool) -> Result<(), NodeOpError> {
    match remove(path, RemoveOptions { recursive }) {
        Ok(()) => Ok(()),
        Err(err) if force && err.code() == FsErrorCode::NotFound => Ok(()),
        Err(err) => Err(NodeOpError::from_fs(err)),
    }
}

fn open_in_table(
    fd_table: &Arc<FdTable>,
    path: &std::path::Path,
    flags: u32,
    mode: u32,
    checked: bool,
) -> Result<u32, NodeOpError> {
    if checked {
        fd_table
            .open_checked_nofollow(path, flags, mode)
            .map_err(NodeOpError::from_fs)
    } else {
        fd_table
            .open(path, flags, mode)
            .map_err(NodeOpError::from_fs)
    }
}

fn close_in_table(fd_table: &Arc<FdTable>, fd: u32) -> Result<(), NodeOpError> {
    fd_table.close(fd).map_err(NodeOpError::from_fs)
}

fn map_readdir_entries(path: &str) -> Result<Vec<DirEntryDto>, NodeOpError> {
    let entries = read_dir(path).map_err(NodeOpError::from_fs)?;
    Ok(entries
        .into_iter()
        .map(|e| DirEntryDto {
            name: e.name,
            parent_path: path.to_owned(),
            is_file: e.is_file,
            is_directory: e.is_directory,
            is_symbolic_link: e.is_symlink,
        })
        .collect())
}

fn map_readdir_recursive(path: &str) -> Result<Vec<RecursiveDirEntryDto>, NodeOpError> {
    let entries = read_dir_recursive(path).map_err(NodeOpError::from_fs)?;
    Ok(entries
        .into_iter()
        .map(|e| RecursiveDirEntryDto {
            name: e.name,
            relative_path: e.relative_path,
            parent_path: e.parent_path,
            is_file: e.is_file,
            is_directory: e.is_directory,
            is_symbolic_link: e.is_symlink,
        })
        .collect())
}

/// Checked-mode `readdir`: entries come from the pinned no-follow
/// directory descriptor, never a path re-open.
fn map_readdir_entries_checked(path: &str) -> Result<Vec<DirEntryDto>, NodeOpError> {
    let entries =
        read_dir_checked_nofollow(std::path::Path::new(path)).map_err(NodeOpError::from_fs)?;
    Ok(entries
        .into_iter()
        .map(|e| DirEntryDto {
            name: e.name,
            parent_path: path.to_owned(),
            is_file: e.is_file,
            is_directory: e.is_directory,
            is_symbolic_link: e.is_symlink,
        })
        .collect())
}

/// Checked-mode recursive `readdir` through pinned descriptors.
fn map_readdir_recursive_checked(path: &str) -> Result<Vec<RecursiveDirEntryDto>, NodeOpError> {
    let entries = read_dir_recursive_checked_nofollow(std::path::Path::new(path))
        .map_err(NodeOpError::from_fs)?;
    Ok(entries
        .into_iter()
        .map(|e| RecursiveDirEntryDto {
            name: e.name,
            relative_path: e.relative_path,
            parent_path: e.parent_path,
            is_file: e.is_file,
            is_directory: e.is_directory,
            is_symbolic_link: e.is_symlink,
        })
        .collect())
}

/// Snapshot of the runtime permission state for `node:fs` Rust ops.
/// `checked` is false only on the sealed unrestricted fast path; a
/// missing state is checked with no engine (fail closed).
#[derive(Clone)]
struct NodeFsPermSnapshot {
    engine: Option<std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>>,
    cwd: std::path::PathBuf,
    checked: bool,
}

fn node_fs_perm_snapshot(state: &OpState) -> NodeFsPermSnapshot {
    match state.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
        Some(perm) if !perm.is_unrestricted_fast_path() => NodeFsPermSnapshot {
            engine: Some(std::sync::Arc::clone(&perm.engine)),
            cwd: perm.startup_cwd.clone(),
            checked: true,
        },
        Some(_) => NodeFsPermSnapshot {
            engine: None,
            cwd: crate::perm_state::startup_cwd_fallback(),
            checked: false,
        },
        None => NodeFsPermSnapshot {
            engine: None,
            cwd: crate::perm_state::startup_cwd_fallback(),
            checked: true,
        },
    }
}

impl NodeFsPermSnapshot {
    fn check(
        &self,
        verb: vaeljs_module_policy::permissions::FsVerb,
        path: &str,
        follow_leaf_allowed: bool,
    ) -> Result<std::path::PathBuf, NodeOpError> {
        if !self.checked {
            return Ok(std::path::PathBuf::from(path));
        }
        let Some(engine) = self.engine.as_ref() else {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                format!(
                    "Permission denied: {}",
                    vaeljs_module_policy::permissions::Verb::Fs(verb).name()
                ),
            ));
        };
        crate::perm_state::check_fs_host_checked(
            engine,
            &self.cwd,
            verb,
            path,
            follow_leaf_allowed,
            "node:fs",
            "fsPermissionGate",
        )
        .map_err(|denied| {
            NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                format!("Permission denied: {}", denied.verb.name()),
            )
        })
    }
    fn visible(&self, child: &str, is_directory: bool) -> bool {
        use vaeljs_module_policy::permissions::FsVerb;
        if !self.checked {
            return true;
        }
        self.check(FsVerb::List, child, false).is_ok()
            && (is_directory || self.check(FsVerb::Read, child, false).is_ok())
    }
    /// Directory `renameat` relocates a subtree atomically, beyond
    /// per-descendant authorization during the move. Fail closed
    /// unless the whole source-tree scope is provably granted.
    fn ensure_directory_rename_atomic(&self, src: &std::path::Path) -> Result<(), NodeOpError> {
        use vaeljs_module_policy::permissions::{PermissionDomain, PermissionState};
        if !self.checked {
            return Ok(());
        }
        let denied = || {
            NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:remove".to_owned(),
            )
        };
        let Ok(meta) = std::fs::symlink_metadata(src) else {
            return Ok(());
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let Some(engine) = self.engine.as_ref() else {
            return Err(denied());
        };
        let selector = format!("tree:{}", src.to_string_lossy());
        match engine.query(PermissionDomain::Fs, None, Some(&selector), &self.cwd) {
            Ok(PermissionState::Granted) => Ok(()),
            _ => Err(denied()),
        }
    }
    /// Retained-descriptor revocation check enforced inside the Rust fd
    /// ops themselves (not only via the JS gate): rechecks the
    /// descriptor's tagged anchored path against the live engine.
    /// Fails closed when the descriptor carries no tagged path in
    /// checked mode.
    fn check_fd(&self, fd_table: &FdTable, fd: u32, verb: &str) -> Result<(), NodeOpError> {
        use vaeljs_module_policy::permissions::FsVerb;
        if !self.checked {
            return Ok(());
        }
        let denied = |verb_name: &str| {
            NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                format!("Permission denied: {verb_name}"),
            )
        };
        let Some((path, readable, writable)) = fd_table.path_info(fd) else {
            return Err(denied("fs:read"));
        };
        let path_text = path.to_string_lossy().into_owned();
        match verb {
            "read" | "stat" => {
                if verb == "read" && !readable {
                    return Err(denied("fs:read"));
                }
                self.check(FsVerb::Read, &path_text, true).map(|_| ())
            }
            "write" => {
                if !writable {
                    return Err(denied("fs:write"));
                }
                self.check(FsVerb::Write, &path_text, true).map(|_| ())
            }
            "metadata" => self.check(FsVerb::Metadata, &path_text, true).map(|_| ()),
            "truncate" => {
                if !writable {
                    return Err(denied("fs:write"));
                }
                self.check(FsVerb::Write, &path_text, true)?;
                self.check(FsVerb::Metadata, &path_text, true).map(|_| ())
            }
            _ => Err(denied("fs:read")),
        }
    }
}

fn filter_dir_entries(snap: &NodeFsPermSnapshot, entries: Vec<DirEntryDto>) -> Vec<DirEntryDto> {
    if !snap.checked {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            let child = std::path::Path::new(&entry.parent_path).join(&entry.name);
            snap.visible(&child.to_string_lossy(), entry.is_directory)
        })
        .collect()
}

fn filter_recursive_entries(
    snap: &NodeFsPermSnapshot,
    root: &str,
    entries: Vec<RecursiveDirEntryDto>,
) -> Vec<RecursiveDirEntryDto> {
    if !snap.checked {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            let child = std::path::Path::new(root).join(&entry.relative_path);
            snap.visible(&child.to_string_lossy(), entry.is_directory)
        })
        .collect()
}

/// Pre-authorizes every descendant of a recursive source tree before
/// any mutation, refusing symlinks and denied descendants. `cp` checks
/// List (directories) + Read on sources and Write on counterparts;
/// `rm` checks Remove on every descendant; `move`/`rename` check
/// Read + Remove on sources and Write on counterparts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeTreePrewalkMode {
    Cp,
    Rm,
    Move,
}

fn node_tree_prewalk(
    snap: &NodeFsPermSnapshot,
    src: &std::path::Path,
    dest: Option<&std::path::Path>,
    mode: NodeTreePrewalkMode,
) -> Result<(), NodeOpError> {
    use vaeljs_module_policy::permissions::FsVerb;
    if !snap.checked {
        return Ok(());
    }
    let Ok(meta) = std::fs::symlink_metadata(src) else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Ok(());
    }
    let mut stack = vec![src.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // Enumerate from the pinned no-follow descriptor; the
        // mutation that follows re-pins every level.
        let entries = read_dir_checked_nofollow(&dir).map_err(NodeOpError::from_fs)?;
        for entry in entries {
            if entry.is_symlink {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_ACCESS_DENIED"),
                    "Permission denied: fs:read",
                ));
            }
            let child = dir.join(&entry.name);
            let is_dir = entry.is_directory;
            let child_text = child.to_string_lossy().into_owned();
            match mode {
                NodeTreePrewalkMode::Cp => {
                    if is_dir {
                        snap.check(FsVerb::List, &child_text, false)?;
                    }
                    snap.check(FsVerb::Read, &child_text, false)?;
                }
                NodeTreePrewalkMode::Rm => {
                    snap.check(FsVerb::Remove, &child_text, false)?;
                }
                NodeTreePrewalkMode::Move => {
                    snap.check(FsVerb::Read, &child_text, false)?;
                    snap.check(FsVerb::Remove, &child_text, false)?;
                }
            }
            if let Some(dest) = dest {
                let rel = child.strip_prefix(src).unwrap_or(&child);
                let counterpart = dest.join(rel);
                snap.check(FsVerb::Write, &counterpart.to_string_lossy(), false)?;
            }
            if is_dir {
                stack.push(child);
            }
        }
    }
    Ok(())
}

fn node_cp_prewalk(
    snap: &NodeFsPermSnapshot,
    src: &std::path::Path,
    dest: &std::path::Path,
) -> Result<(), NodeOpError> {
    node_tree_prewalk(snap, src, Some(dest), NodeTreePrewalkMode::Cp)
}

fn node_rm_prewalk(snap: &NodeFsPermSnapshot, src: &std::path::Path) -> Result<(), NodeOpError> {
    node_tree_prewalk(snap, src, None, NodeTreePrewalkMode::Rm)
}

fn node_move_prewalk(
    snap: &NodeFsPermSnapshot,
    src: &std::path::Path,
    dest: &std::path::Path,
) -> Result<(), NodeOpError> {
    node_tree_prewalk(snap, src, Some(dest), NodeTreePrewalkMode::Move)
}

/// Checks a symlink target for `node:fs` symlink creation in checked
/// mode: resolved against the link's parent directory, rejecting `..`
/// and requiring Read + Link on the resolved target.
fn node_symlink_target_check(
    snap: &NodeFsPermSnapshot,
    target: &str,
    dest_resolved: &std::path::Path,
) -> Result<(), NodeOpError> {
    use vaeljs_module_policy::permissions::FsVerb;
    if !snap.checked {
        return Ok(());
    }
    let parent = dest_resolved
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("/"));
    let target_abs = if std::path::Path::new(target).is_absolute() {
        target.to_owned()
    } else {
        parent.join(target).to_string_lossy().into_owned()
    };
    let resolved = crate::perm_state::resolve_checked_host_path(
        &parent,
        &target_abs,
        FsVerb::Read,
        false,
        "symlink",
    )
    .map_err(|denied| {
        NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            format!("Permission denied: {}", denied.verb.name()),
        )
    })?;
    let target_text = resolved.to_string_lossy().into_owned();
    snap.check(FsVerb::Read, &target_text, false)?;
    snap.check(FsVerb::Link, &target_text, false)?;
    Ok(())
}

#[op2]
#[buffer]
fn op_node_fs_read_file_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<Vec<u8>, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?;
    let options = ReadOptions {
        max_bytes: Some(DEFAULT_MAX_FS_READ_BYTES),
    };
    if snap.checked {
        read_file_checked_nofollow(&resolved, options).map_err(NodeOpError::from_fs)
    } else {
        read_file(resolved, options).map_err(NodeOpError::from_fs)
    }
}

#[op2]
fn op_node_fs_write_file_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] path: String,
    data: v8::Local<'s, v8::Value>,
    append: bool,
    mode: u32,
    #[serde] opts: WriteFileOptsDto,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;

    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let opts = WriteOptions {
        create: opts.create.unwrap_or(true),
        create_new: opts.create_new.unwrap_or(false),
        append,
        truncate: opts.truncate.unwrap_or(true),
        open_flags: opts.open_flags.unwrap_or(0),
    };
    if snap.checked {
        write_file_checked_nofollow(&resolved, &bytes, opts, mode).map_err(NodeOpError::from_fs)
    } else {
        write_file_with_creation_mode(resolved, &bytes, opts, mode).map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_exists_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<bool, NodeOpError> {
    let path = node_fs_perm_snapshot(state)
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    exists(path).map_err(NodeOpError::from_fs)
}

#[op2]
#[serde]
fn op_node_fs_stat_sync(
    state: &mut OpState,
    #[string] path: String,
    follow: bool,
) -> Result<StatDto, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        !follow,
    )?;
    let info = if snap.checked {
        stat_checked_nofollow(&resolved, follow).map_err(NodeOpError::from_fs)?
    } else if follow {
        stat(resolved).map_err(NodeOpError::from_fs)?
    } else {
        lstat(resolved).map_err(NodeOpError::from_fs)?
    };
    Ok(StatDto::from(info))
}

#[op2]
#[serde]
fn op_node_fs_readdir_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<Vec<DirEntryDto>, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    // Rust-side anchored resolution (rejects `..`/symlinks) in checked mode.
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let entries = if snap.checked {
        map_readdir_entries_checked(&resolved.to_string_lossy())?
    } else {
        map_readdir_entries(&resolved.to_string_lossy())?
    };
    Ok(filter_dir_entries(&snap, entries))
}

#[op2]
#[serde]
fn op_node_fs_readdir_recursive_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<Vec<RecursiveDirEntryDto>, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let entries = if snap.checked {
        map_readdir_recursive_checked(&resolved.to_string_lossy())?
    } else {
        map_readdir_recursive(&resolved.to_string_lossy())?
    };
    Ok(filter_recursive_entries(
        &snap,
        &resolved.to_string_lossy(),
        entries,
    ))
}

#[op2(fast)]
fn op_node_fs_utimes_sync(
    state: &mut OpState,
    #[string] path: String,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;

    if snap.checked {
        utimes_checked_nofollow(&resolved, atime, mtime, true).map_err(NodeOpError::from_fs)
    } else {
        utimes(resolved, atime, mtime).map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_mkdir_sync(
    state: &mut OpState,
    #[string] path: String,
    recursive: bool,
    mode: u32,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    if snap.checked {
        mkdir_checked_nofollow(&resolved, recursive, Some(mode & 0o7777))
            .map_err(NodeOpError::from_fs)
    } else {
        mkdir_with_mode(
            resolved.to_string_lossy().into_owned(),
            recursive,
            Some(mode & 0o7777),
        )
        .map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_rm_sync(
    state: &mut OpState,
    #[string] path: String,
    recursive: bool,
    force: bool,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if recursive {
        node_rm_prewalk(&snap, &resolved)?;
    }
    if snap.checked {
        return match remove_checked_nofollow(&resolved, RemoveOptions { recursive }) {
            Ok(()) => Ok(()),
            Err(error) if force && error.code() == FsErrorCode::NotFound => Ok(()),
            Err(error) => Err(NodeOpError::from_fs(error)),
        };
    }
    let path = resolved.to_string_lossy().into_owned();

    rm_impl(&path, recursive, force)
}

#[op2(fast)]
fn op_node_fs_unlink_sync(state: &mut OpState, #[string] path: String) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if snap.checked {
        if stat_checked_nofollow(&resolved, false)
            .map(|info| info.is_directory)
            .unwrap_or(false)
        {
            return Err(NodeOpError::new(
                "Error",
                Some("EISDIR"),
                "illegal operation on a directory, unlink",
            ));
        }
        return unlink_checked_nofollow(&resolved).map_err(NodeOpError::from_fs);
    }
    unlink_impl(&resolved.to_string_lossy())
}

#[op2(fast)]
fn op_node_fs_rename_sync(
    state: &mut OpState,
    #[string] old_path: String,
    #[string] new_path: String,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let src_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &old_path,
        true,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &old_path,
        true,
    )?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &new_path,
        true,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &new_path,
        true,
    )?;
    node_move_prewalk(&snap, &src_resolved, &dest_resolved)?;
    snap.ensure_directory_rename_atomic(&src_resolved)?;
    if snap.checked {
        rename_checked_nofollow(&src_resolved, &dest_resolved).map_err(NodeOpError::from_fs)
    } else {
        rename(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
        )
        .map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_copy_file_sync(
    state: &mut OpState,
    #[string] src: String,
    #[string] dest: String,
    overwrite: bool,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let src_resolved = snap.check(vaeljs_module_policy::permissions::FsVerb::Read, &src, false)?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    if overwrite {
        snap.check(
            vaeljs_module_policy::permissions::FsVerb::Remove,
            &dest,
            false,
        )?;
    }
    if snap.checked {
        copy_file_checked_nofollow(&src_resolved, &dest_resolved, CopyOptions { overwrite })
            .map_err(NodeOpError::from_fs)
    } else {
        copy_file(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
            CopyOptions { overwrite },
        )
        .map_err(NodeOpError::from_fs)
    }
}

#[op2]
#[string]
fn op_node_fs_realpath_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<String, NodeOpError> {
    let path = node_fs_perm_snapshot(state)
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    realpath(path)
        .map_err(NodeOpError::from_fs)
        .and_then(path_to_string)
}

#[op2]
#[string]
fn op_node_fs_mkdtemp_sync(
    state: &mut OpState,
    #[string] prefix: String,
) -> Result<String, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let prefix = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Write,
            &prefix,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    if snap.checked {
        mkdtemp_checked(&prefix)
    } else {
        mkdtemp(&prefix)
    }
    .map_err(NodeOpError::from_core)
    .and_then(path_to_string)
}

/// Converts a `mkstemp` result to its DTO; when the path cannot be
/// represented as a string, the registered descriptor is closed and the
/// created file removed so neither leaks (SEC-R2-8).
fn mkstemp_result(
    fd_table: &Arc<FdTable>,
    res: Result<(u32, std::path::PathBuf), vaeljs_node_core::error::NodeCoreError>,
) -> Result<MkstempDto, NodeOpError> {
    let (fd, path) = res.map_err(NodeOpError::from_core)?;
    match path_to_string(path.clone()) {
        Ok(path_string) => Ok(MkstempDto {
            fd,
            path: path_string,
        }),
        Err(err) => {
            let _ = fd_table.close(fd);
            let _ = std::fs::remove_file(&path);
            Err(err)
        }
    }
}

#[op2]
#[serde]
fn op_node_fs_mkstemp_sync(
    state: &mut OpState,
    #[string] prefix: String,
) -> Result<MkstempDto, NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let prefix = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Write,
            &prefix,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    if snap.checked {
        mkstemp_result(&fd_table, mkstemp_checked(&prefix, &fd_table))
    } else {
        mkstemp_result(&fd_table, mkstemp(&prefix, &fd_table))
    }
}

#[op2]
#[serde]
fn op_node_fs_open_constants() -> FsOpenConstantsDto {
    let mut dto = FsOpenConstantsDto::default();
    for (name, value) in open_flag_constants() {
        match name {
            "O_RDONLY" => dto.o_rdonly = Some(value),
            "O_WRONLY" => dto.o_wronly = Some(value),
            "O_RDWR" => dto.o_rdwr = Some(value),
            "O_CREAT" => dto.o_creat = Some(value),
            "O_EXCL" => dto.o_excl = Some(value),
            "O_TRUNC" => dto.o_trunc = Some(value),
            "O_APPEND" => dto.o_append = Some(value),
            "O_NOFOLLOW" => dto.o_nofollow = Some(value),
            "O_DIRECTORY" => dto.o_directory = Some(value),
            "O_NONBLOCK" => dto.o_nonblock = Some(value),
            "O_SYNC" => dto.o_sync = Some(value),
            "O_DSYNC" => dto.o_dsync = Some(value),
            "O_CLOEXEC" => dto.o_cloexec = Some(value),
            "O_NOCTTY" => dto.o_noctty = Some(value),
            "O_DIRECT" => dto.o_direct = Some(value),
            "O_NOATIME" => dto.o_noatime = Some(value),
            _ => {}
        }
    }
    dto
}

#[op2(fast)]
fn op_node_fs_open_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] path: String,
    flags: v8::Local<'s, v8::Value>,
    mode: f64,
) -> Result<u32, NodeOpError> {
    let parsed_mode = parse_nonneg_u32(mode, "mode")?;
    let parsed_flags = if flags.is_string() {
        let s = flags.to_rust_string_lossy(scope);
        parse_open_flags(&s).map_err(NodeOpError::from_fs)?
    } else if flags.is_number() {
        let Some(num) = flags.number_value(scope) else {
            return Err(NodeOpError::type_err(
                "flags must be a string or non-negative integer",
            ));
        };
        parse_nonneg_u32(num, "flags")?
    } else {
        return Err(NodeOpError::type_err(
            "flags must be a string or non-negative integer",
        ));
    };
    let snap = node_fs_perm_snapshot(state);
    let flag_value = |name: &str| {
        open_flag_constants()
            .into_iter()
            .find(|(n, _)| n == &name)
            .map_or(0, |(_, v)| v)
    };
    let accmode = parsed_flags & 3;
    let readable = accmode == 0 || accmode == 2;
    let writable = accmode == 1
        || accmode == 2
        || (parsed_flags & flag_value("O_CREAT")) != 0
        || (parsed_flags & flag_value("O_TRUNC")) != 0
        || (parsed_flags & flag_value("O_APPEND")) != 0;
    use vaeljs_module_policy::permissions::FsVerb;
    let resolved = if readable && !writable {
        snap.check(FsVerb::Read, &path, false)?
    } else if writable && !readable {
        snap.check(FsVerb::Write, &path, false)?
    } else {
        snap.check(FsVerb::Read, &path, false)?;
        snap.check(FsVerb::Write, &path, false)?
    };
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    open_in_table(
        &fd_table,
        &resolved,
        parsed_flags,
        parsed_mode,
        snap.checked,
    )
}

#[op2]
#[number]
fn op_node_fs_read_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    fd: f64,
    target_view: v8::Local<'s, v8::Value>,
    position: Option<f64>,
) -> Result<usize, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let pos = parse_opt_nonneg_u64(position, "position")?;
    let (store, offset, end) = v8_view_store_slice_mut(
        scope,
        pristine_view_validators(state),
        target_view,
        "buffer must be a TypedArray or DataView",
    )?;
    validate_read_position(pos, end - offset)?;
    // NFS-04: read directly into the guest backing store. No staging
    // allocation, no zeroing, and no byte-wise copy — a huge caller
    // buffer no longer forces a second native buffer of the same size.
    // No JavaScript runs between slice formation and the read, so the
    // non-shared store cannot shrink underneath the slice.
    let slice = v8_store_slice_mut(&store, offset, end)?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "read")?;
    let n = fd_table
        .read(fd, slice, pos)
        .map_err(NodeOpError::from_fs)?;
    Ok(n)
}

#[op2]
#[number]
fn op_node_fs_write_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    fd: f64,
    data_view: v8::Local<'s, v8::Value>,
    position: Option<f64>,
) -> Result<usize, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let pos = parse_opt_nonneg_u64(position, "position")?;
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data_view,
        "data must be a TypedArray or DataView",
    )?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "write")?;
    fd_table
        .write(fd, &bytes, pos)
        .map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_close_sync(state: &mut OpState, fd: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    close_in_table(&fd_table, fd)
}

#[op2]
#[serde]
fn op_node_fs_fstat_sync(state: &mut OpState, fd: f64) -> Result<StatDto, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "stat")?;
    fd_table
        .fstat(fd)
        .map(StatDto::from)
        .map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_fsync_sync(state: &mut OpState, fd: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    fd_table.fsync(fd).map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_ftruncate_sync(state: &mut OpState, fd: f64, len: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let len = parse_nonneg_u64(len, "len")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "truncate")?;
    fd_table.ftruncate(fd, len).map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_truncate_sync(
    state: &mut OpState,
    #[string] path: String,
    len: f64,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &resolved.to_string_lossy(),
        false,
    )?;

    let len = parse_nonneg_u64(len, "len")?;
    if snap.checked {
        truncate_checked_nofollow(&resolved, len).map_err(NodeOpError::from_fs)
    } else {
        truncate(resolved.to_string_lossy().into_owned(), len).map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_access_sync(
    state: &mut OpState,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let path = node_fs_perm_snapshot(state)
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    let mode = parse_nonneg_u32(mode, "mode")?;
    access(path, mode).map_err(NodeOpError::from_fs)
}

#[op2]
fn op_node_fs_symlink_sync(
    state: &mut OpState,
    #[string] target: String,
    #[string] path: String,
    #[string] kind: Option<String>,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Link,
        &path,
        false,
    )?;
    node_symlink_target_check(&snap, &target, &dest_resolved)?;
    let kind = parse_symlink_kind(kind.as_deref())?;
    if snap.checked {
        symlink_checked_nofollow(std::path::Path::new(&target), &dest_resolved, Some(kind))
            .map_err(NodeOpError::from_fs)
    } else {
        symlink(target, dest_resolved.to_string_lossy().into_owned(), kind)
            .map_err(NodeOpError::from_fs)
    }
}

#[op2]
#[string]
fn op_node_fs_readlink_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<String, NodeOpError> {
    let path = node_fs_perm_snapshot(state)
        .check(vaeljs_module_policy::permissions::FsVerb::Read, &path, true)?
        .to_string_lossy()
        .into_owned();

    readlink(path).map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_chmod_sync(
    state: &mut OpState,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;

    let mode = parse_nonneg_u32(mode, "mode")?;
    if snap.checked {
        chmod_checked_nofollow(&resolved, mode, true).map_err(NodeOpError::from_fs)
    } else {
        chmod(resolved, mode).map_err(NodeOpError::from_fs)
    }
}

#[op2]
fn op_node_fs_cp_sync(
    state: &mut OpState,
    #[string] src: String,
    #[string] dest: String,
    #[serde] opts: CpOptsDto,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let src_resolved = snap.check(vaeljs_module_policy::permissions::FsVerb::Read, &src, false)?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    node_cp_prewalk(&snap, &src_resolved, &dest_resolved)?;
    let cp_opts = CpOptions::from(opts);
    // Checked single-file copies go through the pinned copy; directory
    // trees keep the std `cp` walker (itself dirfd-pinned per level on
    // Unix) because Node's merge/dereference semantics differ from
    // the `vael:fs` tree copy.
    let is_file = stat_checked_nofollow(&src_resolved, false)
        .map(|info| info.is_file)
        .unwrap_or(false);
    if snap.checked && is_file && !cp_opts.dereference {
        return copy_file_checked_nofollow(
            &src_resolved,
            &dest_resolved,
            CopyOptions {
                overwrite: cp_opts.force,
            },
        )
        .map_err(NodeOpError::from_fs);
    }
    cp(
        src_resolved.to_string_lossy().into_owned(),
        dest_resolved.to_string_lossy().into_owned(),
        &cp_opts,
    )
    .map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_link_sync(
    state: &mut OpState,
    #[string] existing_path: String,
    #[string] new_path: String,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let src_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &existing_path,
        false,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Link,
        &existing_path,
        false,
    )?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Link,
        &new_path,
        false,
    )?;
    if snap.checked {
        link_checked_nofollow(&src_resolved, &dest_resolved).map_err(NodeOpError::from_fs)
    } else {
        link(
            src_resolved.to_string_lossy().into_owned(),
            dest_resolved.to_string_lossy().into_owned(),
        )
        .map_err(NodeOpError::from_fs)
    }
}

#[op2]
fn op_node_fs_chown_sync(
    state: &mut OpState,
    #[string] path: String,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;

    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    if snap.checked {
        chown_checked_nofollow(&resolved, uid, gid, true).map_err(NodeOpError::from_fs)
    } else {
        chown(resolved, uid, gid).map_err(NodeOpError::from_fs)
    }
}

#[op2]
fn op_node_fs_lchown_sync(
    state: &mut OpState,
    #[string] path: String,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;

    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    if snap.checked {
        chown_checked_nofollow(&resolved, uid, gid, false).map_err(NodeOpError::from_fs)
    } else {
        lchown(resolved, uid, gid).map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_lchmod_sync(
    state: &mut OpState,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;

    let mode = parse_nonneg_u32(mode, "mode")?;
    if snap.checked {
        chmod_checked_nofollow(&resolved, mode, false).map_err(NodeOpError::from_fs)
    } else {
        lchmod(resolved, mode).map_err(NodeOpError::from_fs)
    }
}

#[op2(fast)]
fn op_node_fs_lutimes_sync(
    state: &mut OpState,
    #[string] path: String,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let snap = node_fs_perm_snapshot(state);
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;

    if snap.checked {
        utimes_checked_nofollow(&resolved, atime, mtime, false).map_err(NodeOpError::from_fs)
    } else {
        lutimes(resolved, atime, mtime).map_err(NodeOpError::from_fs)
    }
}

#[op2]
#[serde]
fn op_node_fs_statfs_sync(
    state: &mut OpState,
    #[string] path: String,
) -> Result<StatFsDto, NodeOpError> {
    let path = node_fs_perm_snapshot(state)
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    statfs(path)
        .map(StatFsDto::from)
        .map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_fdatasync_sync(state: &mut OpState, fd: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    fd_table.fdatasync(fd).map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_fchmod_sync(state: &mut OpState, fd: f64, mode: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let mode = parse_nonneg_u32(mode, "mode")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "metadata")?;
    fd_table.fchmod(fd, mode).map_err(NodeOpError::from_fs)
}

#[op2]
fn op_node_fs_fchown_sync(
    state: &mut OpState,
    fd: f64,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "metadata")?;
    fd_table.fchown(fd, uid, gid).map_err(NodeOpError::from_fs)
}

#[op2(fast)]
fn op_node_fs_futimes_sync(
    state: &mut OpState,
    fd: f64,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow::<NodeFdTable>().0.clone();
    node_fs_perm_snapshot(state).check_fd(&fd_table, fd, "metadata")?;
    fd_table
        .futimes(fd, atime, mtime)
        .map_err(NodeOpError::from_fs)
}

// ---------------------------------------------------------------------------
// fs/promises & async fd ops (Tokio spawn_blocking)
// ---------------------------------------------------------------------------

async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, NodeOpError> + Send + 'static,
) -> Result<T, NodeOpError> {
    tokio::task::spawn_blocking(f).await.map_err(|err| {
        NodeOpError::new("Error", Some("EIO"), format!("async task failed: {err}"))
    })?
}

#[op2]
#[buffer]
async fn op_node_fs_read_file_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<Vec<u8>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        false,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        let options = ReadOptions {
            max_bytes: Some(DEFAULT_MAX_FS_READ_BYTES),
        };
        if checked {
            read_file_checked_nofollow(&resolved, options).map_err(NodeOpError::from_fs)
        } else {
            read_file(resolved, options).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[cfg(feature = "npm")]
#[op2]
#[scoped]
async fn op_node_fs_npm_read_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<NpmReadSnapshot, NodeOpError> {
    let (file, reservation) = {
        let state = state.borrow();
        let file = npm_fs_loader(&state)?
            .with_virtual_entry(&path, |entry| entry.file())
            .map_err(npm_fs_error)?;
        let reservation = state.borrow::<NpmReadBudget>().reserve(file.size())?;
        (file, reservation)
    };
    run_blocking(move || {
        let bytes = file
            .read(DEFAULT_MAX_FS_READ_BYTES as usize)
            .map_err(npm_fs_error)?;
        Ok(NpmReadSnapshot {
            bytes,
            _reservation: reservation,
        })
    })
    .await
}

#[op2]
async fn op_node_fs_write_file_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    #[buffer(copy)] bytes: Vec<u8>,
    append: bool,
    mode: u32,
    #[serde] opts: WriteFileOptsDto,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        let opts = WriteOptions {
            create: opts.create.unwrap_or(true),
            create_new: opts.create_new.unwrap_or(false),
            append,
            truncate: opts.truncate.unwrap_or(true),
            open_flags: opts.open_flags.unwrap_or(0),
        };
        if checked {
            write_file_checked_nofollow(&resolved, &bytes, opts, mode).map_err(NodeOpError::from_fs)
        } else {
            write_file_with_creation_mode(resolved, &bytes, opts, mode)
                .map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
#[scoped]
async fn op_node_fs_stat_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    follow: bool,
) -> Result<AsyncFsResult<StatDto>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        !follow,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        let info = if checked {
            stat_checked_nofollow(&resolved, follow).map_err(NodeOpError::from_fs)?
        } else if follow {
            stat(resolved).map_err(NodeOpError::from_fs)?
        } else {
            lstat(resolved).map_err(NodeOpError::from_fs)?
        };
        Ok(AsyncFsResult(StatDto::from(info)))
    })
    .await
}

#[op2]
#[scoped]
async fn op_node_fs_readdir_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<AsyncFsResult<Vec<DirEntryDto>>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let resolved_text = resolved.to_string_lossy().into_owned();
    let checked = snap.checked;
    run_blocking(move || {
        let entries = if checked {
            map_readdir_entries_checked(&resolved_text)
        } else {
            map_readdir_entries(&resolved_text)
        };
        entries.map(|entries| AsyncFsResult(filter_dir_entries(&snap, entries)))
    })
    .await
}

#[op2]
#[scoped]
async fn op_node_fs_readdir_recursive_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<AsyncFsResult<Vec<RecursiveDirEntryDto>>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::List,
        &path,
        false,
    )?;
    let resolved_text = resolved.to_string_lossy().into_owned();
    let root_for_filter = resolved_text.clone();
    let checked = snap.checked;
    run_blocking(move || {
        let entries = if checked {
            map_readdir_recursive_checked(&resolved_text)
        } else {
            map_readdir_recursive(&resolved_text)
        };
        entries.map(|entries| {
            AsyncFsResult(filter_recursive_entries(&snap, &root_for_filter, entries))
        })
    })
    .await
}

#[op2]
async fn op_node_fs_utimes_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            utimes_checked_nofollow(&resolved, atime, mtime, true).map_err(NodeOpError::from_fs)
        } else {
            utimes(resolved, atime, mtime).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_mkdir_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    recursive: bool,
    mode: u32,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            mkdir_checked_nofollow(&resolved, recursive, Some(mode & 0o7777))
                .map_err(NodeOpError::from_fs)
        } else {
            mkdir_with_mode(
                resolved.to_string_lossy().into_owned(),
                recursive,
                Some(mode & 0o7777),
            )
            .map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_rm_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    recursive: bool,
    force: bool,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    if recursive {
        node_rm_prewalk(&snap, &resolved)?;
    }
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            return match remove_checked_nofollow(&resolved, RemoveOptions { recursive }) {
                Ok(()) => Ok(()),
                Err(error) if force && error.code() == FsErrorCode::NotFound => Ok(()),
                Err(error) => Err(NodeOpError::from_fs(error)),
            };
        }
        let path = resolved.to_string_lossy().into_owned();
        rm_impl(&path, recursive, force)
    })
    .await
}

#[op2]
async fn op_node_fs_unlink_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &path,
        true,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            if stat_checked_nofollow(&resolved, false)
                .map(|info| info.is_directory)
                .unwrap_or(false)
            {
                return Err(NodeOpError::new(
                    "Error",
                    Some("EISDIR"),
                    "illegal operation on a directory, unlink",
                ));
            }
            return unlink_checked_nofollow(&resolved).map_err(NodeOpError::from_fs);
        }
        unlink_impl(&resolved.to_string_lossy())
    })
    .await
}

#[op2]
async fn op_node_fs_rename_async(
    state: Rc<RefCell<OpState>>,
    #[string] old_path: String,
    #[string] new_path: String,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let src_path = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Read,
        &old_path,
        true,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &old_path,
        true,
    )?;
    let dest_path = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &new_path,
        true,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Remove,
        &new_path,
        true,
    )?;
    node_move_prewalk(&snap, &src_path, &dest_path)?;
    snap.ensure_directory_rename_atomic(&src_path)?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            rename_checked_nofollow(&src_path, &dest_path).map_err(NodeOpError::from_fs)
        } else {
            rename(
                src_path.to_string_lossy().into_owned(),
                dest_path.to_string_lossy().into_owned(),
            )
            .map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_copy_file_async(
    state: Rc<RefCell<OpState>>,
    #[string] src: String,
    #[string] dest: String,
    overwrite: bool,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let src_resolved = snap.check(vaeljs_module_policy::permissions::FsVerb::Read, &src, false)?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    if overwrite {
        snap.check(
            vaeljs_module_policy::permissions::FsVerb::Remove,
            &dest,
            false,
        )?;
    }
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            copy_file_checked_nofollow(&src_resolved, &dest_resolved, CopyOptions { overwrite })
                .map_err(NodeOpError::from_fs)
        } else {
            copy_file(
                src_resolved.to_string_lossy().into_owned(),
                dest_resolved.to_string_lossy().into_owned(),
                CopyOptions { overwrite },
            )
            .map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
#[string]
async fn op_node_fs_realpath_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<String, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let path = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    run_blocking(move || {
        realpath(path)
            .map_err(NodeOpError::from_fs)
            .and_then(path_to_string)
    })
    .await
}

#[op2]
#[string]
async fn op_node_fs_mkdtemp_async(
    state: Rc<RefCell<OpState>>,
    #[string] prefix: String,
) -> Result<String, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let prefix = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Write,
            &prefix,
            false,
        )?
        .to_string_lossy()
        .into_owned();
    let checked = snap.checked;

    run_blocking(move || {
        if checked {
            mkdtemp_checked(&prefix)
        } else {
            mkdtemp(&prefix)
        }
        .map_err(NodeOpError::from_core)
        .and_then(path_to_string)
    })
    .await
}

#[op2]
#[scoped]
async fn op_node_fs_mkstemp_async(
    state: Rc<RefCell<OpState>>,
    #[string] prefix: String,
) -> Result<AsyncFsResult<MkstempDto>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let prefix = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Write,
            &prefix,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    let checked = snap.checked;
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    run_blocking(move || {
        if checked {
            mkstemp_result(&fd_table, mkstemp_checked(&prefix, &fd_table))
        } else {
            mkstemp_result(&fd_table, mkstemp(&prefix, &fd_table))
        }
        .map(AsyncFsResult)
    })
    .await
}

/// Retains ownership across the blocking job and the isolate's completion queue.
/// A dropped result (including isolate shutdown) closes the unhanded-off fd.
struct PendingOpenFd {
    table: Arc<FdTable>,
    fd: Option<u32>,
}

impl Drop for PendingOpenFd {
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            let _ = close_in_table(&self.table, fd);
        }
    }
}

#[derive(Default)]
struct PendingFsOpens {
    next_id: u64,
    // Keep V8 handles in isolate-owned op state. Deno clears this state before
    // disposing the isolate, even if a queued completion never runs.
    resolvers: BTreeMap<u64, v8::Global<v8::PromiseResolver>>,
}

/// In-flight async-read results keyed by a numeric handle. The async op
/// resolves with only the numeric id (a primitive, so promise resolution
/// never performs thenable assimilation on a guest-visible object); the
/// synchronous store op retrieves and removes the bytes.
const MAX_PENDING_FS_READS: usize = 256;
const MAX_PENDING_FS_READ_BYTES: usize = 128 * 1024 * 1024;

#[derive(Default)]
struct PendingFsReads {
    next_id: u64,
    results: BTreeMap<u64, Vec<u8>>,
    total_bytes: usize,
}

struct FsOpenEventLoopRef(ExternalOpsTracker);

impl Drop for FsOpenEventLoopRef {
    fn drop(&mut self) {
        self.0.unref_op();
    }
}

#[op2]
fn op_node_fs_open_async<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    #[string] flags_str: Option<String>,
    flags_num: Option<f64>,
    mode: f64,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let parsed_mode = parse_nonneg_u32(mode, "mode")?;
    let parsed_flags = match (flags_str, flags_num) {
        (Some(s), _) => parse_open_flags(&s).map_err(NodeOpError::from_fs)?,
        (None, Some(n)) => parse_nonneg_u32(n, "flags")?,
        (None, None) => {
            return Err(NodeOpError::type_err(
                "flags must be a string or non-negative integer",
            ));
        }
    };
    // Rust-layer permission gate (mirrors the sync open): resolve and
    // authorize the anchored path here, then open that exact path.
    let (resolved_path, checked) = {
        let guard = state.borrow();
        let snap = node_fs_perm_snapshot(&guard);
        let flag_value = |name: &str| {
            open_flag_constants()
                .into_iter()
                .find(|(n, _)| n == &name)
                .map_or(0, |(_, v)| v)
        };
        let accmode = parsed_flags & 3;
        let readable = accmode == 0 || accmode == 2;
        let writable = accmode == 1
            || accmode == 2
            || (parsed_flags & flag_value("O_CREAT")) != 0
            || (parsed_flags & flag_value("O_TRUNC")) != 0
            || (parsed_flags & flag_value("O_APPEND")) != 0;
        use vaeljs_module_policy::permissions::FsVerb;
        let resolved = if readable && !writable {
            snap.check(FsVerb::Read, &path, false)?
        } else if writable && !readable {
            snap.check(FsVerb::Write, &path, false)?
        } else {
            snap.check(FsVerb::Read, &path, false)?;
            snap.check(FsVerb::Write, &path, false)?
        };
        (resolved, snap.checked)
    };
    // Use a native promise, not the async-op bridge: that bridge installs
    // promise ID metadata via prototype-sensitive assignment after dispatch.
    let internal_error = || NodeOpError::new("Error", Some("EIO"), "could not start async open");
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| internal_error())?;
    let resolver = v8::PromiseResolver::new(scope).ok_or_else(internal_error)?;
    let promise = resolver.get_promise(scope);
    let (id, table, spawner, waker, event_loop_ref) = {
        let mut state = state.borrow_mut();
        let table = state.borrow::<NodeFdTable>().0.clone();
        let spawner = state.borrow::<V8CrossThreadTaskSpawner>().clone();
        let waker = state.waker.clone();
        let tracker = state.external_ops_tracker.clone();
        let pending = state.borrow_mut::<PendingFsOpens>();
        let id = pending.next_id;
        pending.next_id = id.checked_add(1).ok_or_else(internal_error)?;
        pending
            .resolvers
            .insert(id, v8::Global::new(scope, resolver));
        tracker.ref_op();
        (id, table, spawner, waker, FsOpenEventLoopRef(tracker))
    };

    runtime.spawn(async move {
        let result = run_blocking(move || {
            let fd = open_in_table(&table, &resolved_path, parsed_flags, parsed_mode, checked)?;
            Ok(PendingOpenFd {
                table,
                fd: Some(fd),
            })
        })
        .await;
        spawner.spawn(move |scope| {
            let _event_loop_ref = event_loop_ref;
            let state = JsRuntime::op_state_from(scope);
            let resolver = state
                .borrow_mut()
                .borrow_mut::<PendingFsOpens>()
                .resolvers
                .remove(&id);
            if let Some(resolver) = resolver
                && !scope.is_execution_terminating()
            {
                v8::tc_scope!(let scope, scope);
                let resolver = v8::Local::new(scope, resolver);
                match result {
                    Ok(mut pending) => {
                        let fd =
                            v8::Integer::new_from_unsigned(scope, pending.fd.expect("owned fd"));
                        if resolver.resolve(scope, fd.into()) == Some(true) {
                            pending.fd = None;
                        }
                    }
                    Err(err) => {
                        let error = deno_core::error::to_v8_error(scope, &err);
                        let _ = resolver.reject(scope, error);
                    }
                }
            }
        });
        // Also wake the event loop's already-registered waker. Posting can
        // race the task spawner's own waker registration on the first poll.
        waker.wake();
    });
    Ok(promise.into())
}

fn validate_read_position(position: Option<u64>, len: usize) -> Result<(), NodeOpError> {
    if position.is_some_and(|pos| {
        pos.checked_add(len as u64)
            .is_none_or(|end| end > i64::MAX as u64)
    }) {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            "position is out of range",
        ));
    }
    Ok(())
}

/// Validated byte length of a mutable read target (detached, immutable,
/// shared, and out-of-bounds views are all rejected here, before any
/// async work starts).
#[op2(nofast)]
#[number]
fn op_node_fs_read_target_len<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    target_view: v8::Local<'s, v8::Value>,
) -> Result<usize, NodeOpError> {
    let (_store, offset, end) = v8_view_store_slice_mut(
        scope,
        pristine_view_validators(state),
        target_view,
        "buffer must be a TypedArray or DataView",
    )?;
    Ok(end - offset)
}

/// Copies async-read bytes into the target view in a synchronous op that
/// re-validates detached/immutable/shared/bounds state at store time, so
/// a buffer transferred to immutable or detached while the read was in
/// flight is never mutated (SEC-R2-1).
#[op2(nofast)]
#[number]
fn op_node_fs_read_store<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    target_view: v8::Local<'s, v8::Value>,
    result_id: f64,
) -> Result<usize, NodeOpError> {
    // Remove the parked bytes FIRST (SEC-M1): if the target view was
    // detached/immutable/shrunk during `.await`, re-validation below
    // fails but the `Vec<u8>` has already been taken out of the map
    // and is dropped with this call instead of leaking in
    // `PendingFsReads` forever.
    if !result_id.is_finite()
        || result_id.fract() != 0.0
        || result_id < 0.0
        || result_id > 9_007_199_254_740_991.0
    {
        return Err(NodeOpError::new(
            "Error",
            Some("EIO"),
            "async read result is missing",
        ));
    }
    let data = {
        let pending = state.borrow_mut::<PendingFsReads>();
        let removed = pending.results.remove(&(result_id as u64)).ok_or_else(|| {
            NodeOpError::new("Error", Some("EIO"), "async read result is missing")
        })?;
        pending.total_bytes = pending.total_bytes.saturating_sub(removed.len());
        removed
    };
    let validators = pristine_view_validators(state);
    let (store, offset, end) = v8_view_store_slice_mut(
        scope,
        validators,
        target_view,
        "buffer must be a TypedArray or DataView",
    )?;
    let slice = v8_store_slice_mut(&store, offset, end)?;
    let copy_len = data.len().min(slice.len());
    slice[..copy_len].copy_from_slice(&data[..copy_len]);
    Ok(copy_len)
}

#[op2]
#[number]
async fn op_node_fs_read_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    len: f64,
    position: Option<f64>,
    #[string] big_position: Option<String>,
) -> Result<u64, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let pos = match big_position {
        Some(text) => Some(text.parse::<u64>().map_err(|_| {
            NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "position is out of range")
        })?),
        None => parse_opt_nonneg_u64(position, "position")?,
    };
    let max_len = parse_nonneg_u32(len, "length")? as usize;
    validate_read_position(pos, max_len)?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "read")?;

    // Read into an owned `Vec<u8>` and park it under a numeric handle;
    // the guest buffer is only written by the synchronous
    // `op_node_fs_read_store` after re-validation, never through a
    // buffer retained across `.await`, and the numeric resolution value
    // undergoes no thenable assimilation.
    let data = run_blocking(move || {
        let mut buf = Vec::new();
        buf.try_reserve_exact(max_len).map_err(|_| {
            NodeOpError::new(
                "RangeError",
                Some("ENOMEM"),
                "read buffer allocation failed",
            )
        })?;
        buf.resize(max_len, 0);
        let n = fd_table
            .read(fd, &mut buf, pos)
            .map_err(NodeOpError::from_fs)?;
        buf.truncate(n);
        Ok(buf)
    })
    .await?;
    let mut state_ref = state.borrow_mut();
    let pending = state_ref.borrow_mut::<PendingFsReads>();
    // Hard entry & aggregate byte cap (SEC-M1): `PendingFsReads` is
    // unconditionally bounded even if a completion is never stored.
    if pending.results.len() >= MAX_PENDING_FS_READS
        || pending
            .total_bytes
            .checked_add(data.len())
            .is_none_or(|total| total > MAX_PENDING_FS_READ_BYTES)
    {
        return Err(NodeOpError::new(
            "Error",
            Some("ENOMEM"),
            "too many pending async fs reads",
        ));
    }
    let id = pending.next_id;
    pending.next_id = id
        .checked_add(1)
        .ok_or_else(|| NodeOpError::new("Error", Some("EIO"), "async read result id exhausted"))?;
    pending.total_bytes += data.len();
    pending.results.insert(id, data);
    Ok(id)
}

#[op2]
#[number]
async fn op_node_fs_write_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    #[buffer(copy)] bytes: Vec<u8>,
    position: Option<f64>,
    #[string] big_position: Option<String>,
) -> Result<usize, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let pos = match big_position {
        Some(text) => Some(text.parse::<u64>().map_err(|_| {
            NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "position is out of range")
        })?),
        None => parse_opt_nonneg_u64(position, "position")?,
    };
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "write")?;
    run_blocking(move || {
        fd_table
            .write(fd, &bytes, pos)
            .map_err(NodeOpError::from_fs)
    })
    .await
}

#[op2]
async fn op_node_fs_close_async(state: Rc<RefCell<OpState>>, fd: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    run_blocking(move || close_in_table(&fd_table, fd)).await
}

#[op2]
#[scoped]
async fn op_node_fs_fstat_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
) -> Result<AsyncFsResult<StatDto>, NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "stat")?;
    run_blocking(move || {
        fd_table
            .fstat(fd)
            .map(StatDto::from)
            .map(AsyncFsResult)
            .map_err(NodeOpError::from_fs)
    })
    .await
}

#[op2]
async fn op_node_fs_fsync_async(state: Rc<RefCell<OpState>>, fd: f64) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    run_blocking(move || fd_table.fsync(fd).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_fdatasync_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    run_blocking(move || fd_table.fdatasync(fd).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_ftruncate_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    len: f64,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let len = parse_nonneg_u64(len, "len")?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "truncate")?;
    run_blocking(move || fd_table.ftruncate(fd, len).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_fchmod_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    mode: f64,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let mode = parse_nonneg_u32(mode, "mode")?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "metadata")?;
    run_blocking(move || fd_table.fchmod(fd, mode).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_truncate_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    len: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &path,
        false,
    )?;
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &resolved.to_string_lossy(),
        false,
    )?;

    let len = parse_nonneg_u64(len, "len")?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            truncate_checked_nofollow(&resolved, len).map_err(NodeOpError::from_fs)
        } else {
            truncate(resolved.to_string_lossy().into_owned(), len).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_access_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let path = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    let mode = parse_nonneg_u32(mode, "mode")?;
    run_blocking(move || access(path, mode).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_symlink_async(
    state: Rc<RefCell<OpState>>,
    #[string] target: String,
    #[string] path: String,
    #[string] kind: Option<String>,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Link,
        &path,
        false,
    )?;
    node_symlink_target_check(&snap, &target, &dest_resolved)?;
    let dest_text = dest_resolved.to_string_lossy().into_owned();
    let kind = parse_symlink_kind(kind.as_deref())?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            symlink_checked_nofollow(
                std::path::Path::new(&target),
                std::path::Path::new(&dest_text),
                Some(kind),
            )
            .map_err(NodeOpError::from_fs)
        } else {
            symlink(target, dest_text, kind).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
#[string]
async fn op_node_fs_readlink_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<String, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let path = snap
        .check(vaeljs_module_policy::permissions::FsVerb::Read, &path, true)?
        .to_string_lossy()
        .into_owned();

    run_blocking(move || readlink(path).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_chmod_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let checked = snap.checked;
    let mode = parse_nonneg_u32(mode, "mode")?;
    run_blocking(move || {
        if checked {
            chmod_checked_nofollow(&resolved, mode, true).map_err(NodeOpError::from_fs)
        } else {
            chmod(resolved, mode).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_cp_async(
    state: Rc<RefCell<OpState>>,
    #[string] src: String,
    #[string] dest: String,
    #[serde] opts: CpOptsDto,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let src_resolved = snap.check(vaeljs_module_policy::permissions::FsVerb::Read, &src, false)?;
    let dest_resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Write,
        &dest,
        false,
    )?;
    node_cp_prewalk(&snap, &src_resolved, &dest_resolved)?;
    let cp_opts = CpOptions::from(opts);
    let checked = snap.checked;
    let is_file = stat_checked_nofollow(&src_resolved, false)
        .map(|info| info.is_file)
        .unwrap_or(false);
    run_blocking(move || {
        if checked && is_file && !cp_opts.dereference {
            return copy_file_checked_nofollow(
                &src_resolved,
                &dest_resolved,
                CopyOptions {
                    overwrite: cp_opts.force,
                },
            )
            .map_err(NodeOpError::from_fs);
        }
        let src_text = src_resolved.to_string_lossy().into_owned();
        let dest_text = dest_resolved.to_string_lossy().into_owned();
        cp(src_text, dest_text, &cp_opts).map_err(NodeOpError::from_fs)
    })
    .await
}

#[op2]
async fn op_node_fs_link_async(
    state: Rc<RefCell<OpState>>,
    #[string] existing_path: String,
    #[string] new_path: String,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let src_text = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &existing_path,
            false,
        )?
        .to_string_lossy()
        .into_owned();
    snap.check(
        vaeljs_module_policy::permissions::FsVerb::Link,
        &existing_path,
        false,
    )?;
    let dest_text = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Link,
            &new_path,
            false,
        )?
        .to_string_lossy()
        .into_owned();
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            link_checked_nofollow(
                std::path::Path::new(&src_text),
                std::path::Path::new(&dest_text),
            )
            .map_err(NodeOpError::from_fs)
        } else {
            link(src_text, dest_text).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_chown_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        false,
    )?;
    let checked = snap.checked;
    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    run_blocking(move || {
        if checked {
            chown_checked_nofollow(&resolved, uid, gid, true).map_err(NodeOpError::from_fs)
        } else {
            chown(resolved, uid, gid).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_lchown_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    let checked = snap.checked;
    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    run_blocking(move || {
        if checked {
            chown_checked_nofollow(&resolved, uid, gid, false).map_err(NodeOpError::from_fs)
        } else {
            lchown(resolved, uid, gid).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_lchmod_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    mode: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    let checked = snap.checked;
    let mode = parse_nonneg_u32(mode, "mode")?;
    run_blocking(move || {
        if checked {
            chmod_checked_nofollow(&resolved, mode, false).map_err(NodeOpError::from_fs)
        } else {
            lchmod(resolved, mode).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
async fn op_node_fs_lutimes_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let resolved = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        true,
    )?;
    let checked = snap.checked;
    run_blocking(move || {
        if checked {
            utimes_checked_nofollow(&resolved, atime, mtime, false).map_err(NodeOpError::from_fs)
        } else {
            lutimes(resolved, atime, mtime).map_err(NodeOpError::from_fs)
        }
    })
    .await
}

#[op2]
#[scoped]
async fn op_node_fs_statfs_async(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<AsyncFsResult<StatFsDto>, NodeOpError> {
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let path = snap
        .check(
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            false,
        )?
        .to_string_lossy()
        .into_owned();

    run_blocking(move || {
        statfs(path)
            .map(StatFsDto::from)
            .map(AsyncFsResult)
            .map_err(NodeOpError::from_fs)
    })
    .await
}

#[op2]
async fn op_node_fs_fchown_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    uid: Option<f64>,
    gid: Option<f64>,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let uid = parse_opt_owner_id(uid)?;
    let gid = parse_opt_owner_id(gid)?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "metadata")?;
    run_blocking(move || fd_table.fchown(fd, uid, gid).map_err(NodeOpError::from_fs)).await
}

#[op2]
async fn op_node_fs_futimes_async(
    state: Rc<RefCell<OpState>>,
    fd: f64,
    atime: f64,
    mtime: f64,
) -> Result<(), NodeOpError> {
    let fd = parse_nonneg_u32(fd, "fd")?;
    let snap = {
        let guard = state.borrow();
        node_fs_perm_snapshot(&guard)
    };
    let fd_table = state.borrow().borrow::<NodeFdTable>().0.clone();
    snap.check_fd(&fd_table, fd, "metadata")?;
    run_blocking(move || {
        fd_table
            .futimes(fd, atime, mtime)
            .map_err(NodeOpError::from_fs)
    })
    .await
}

// ---------------------------------------------------------------------------
// fs watch ops (Tokio-backed polling watcher)
// ---------------------------------------------------------------------------

fn map_watch_io_error(context: &'static str, err: std::io::Error) -> NodeOpError {
    let code = match err.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        std::io::ErrorKind::NotADirectory => "ENOTDIR",
        std::io::ErrorKind::IsADirectory => "EISDIR",
        _ => "EIO",
    };
    NodeOpError::new("Error", Some(code), format!("{context}: {err}"))
}

fn scan_dir_snapshot(
    root: &Path,
    recursive: bool,
) -> Result<BTreeMap<String, FileSnap>, NodeOpError> {
    let mut map = BTreeMap::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(it) => it,
            Err(err) => {
                return Err(map_watch_io_error("watch directory", err));
            }
        };
        for item in entries {
            let Ok(entry) = item else { continue };
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            let entry_path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&entry_path) else {
                continue;
            };
            let is_dir = meta.is_dir();
            // NFS-30: fail loudly instead of silently truncating the
            // snapshot at the entry/depth caps.
            if map.len() >= MAX_WATCH_ENTRIES {
                return Err(NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    format!("watch tree exceeds maximum entries ({MAX_WATCH_ENTRIES})"),
                ));
            }
            map.insert(
                rel.clone(),
                FileSnap {
                    is_dir,
                    modified: meta.modified().ok(),
                    len: meta.len(),
                },
            );
            if recursive && is_dir {
                if depth >= MAX_WATCH_DEPTH {
                    return Err(NodeOpError::range_err(
                        Some("ERR_OUT_OF_RANGE"),
                        format!("watch tree exceeds maximum depth ({MAX_WATCH_DEPTH})"),
                    ));
                }
                stack.push((entry_path, rel, depth + 1));
            }
        }
    }
    Ok(map)
}

fn take_initial_snapshot(path: &Path, recursive: bool) -> Result<WatchTargetSnap, NodeOpError> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|err| map_watch_io_error("watch path", err))?;
    if meta.is_dir() {
        let map = scan_dir_snapshot(path, recursive)?;
        Ok(WatchTargetSnap::Dir(map))
    } else {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned();
        Ok(WatchTargetSnap::File {
            name,
            state: Some(FileSnap {
                is_dir: false,
                modified: meta.modified().ok(),
                len: meta.len(),
            }),
        })
    }
}

fn poll_watch_diff(state: &mut WatchState) -> Result<Vec<WatchEventDto>, NodeOpError> {
    if let Some(native) = state.native.as_mut() {
        let native_events = native.poll_events().map_err(NodeOpError::from_fs)?;
        return Ok(native_events
            .into_iter()
            .map(|ev| WatchEventDto {
                event_type: if ev.event_type == "change" {
                    "change"
                } else {
                    "rename"
                },
                filename: ev.filename,
            })
            .collect());
    }
    let mut events = Vec::new();
    let path = state.path.clone();
    let recursive = state.recursive;
    match &mut state.snapshot {
        WatchTargetSnap::File { name, state: prev } => match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                let current = FileSnap {
                    is_dir: meta.is_dir(),
                    modified: meta.modified().ok(),
                    len: meta.len(),
                };
                match prev {
                    None => {
                        events.push(WatchEventDto {
                            event_type: "rename",
                            filename: if name.is_empty() {
                                None
                            } else {
                                Some(name.clone())
                            },
                        });
                        *prev = Some(current);
                    }
                    Some(old) if old != &current => {
                        events.push(WatchEventDto {
                            event_type: "change",
                            filename: if name.is_empty() {
                                None
                            } else {
                                Some(name.clone())
                            },
                        });
                        *prev = Some(current);
                    }
                    _ => {}
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if prev.is_some() {
                    events.push(WatchEventDto {
                        event_type: "rename",
                        filename: if name.is_empty() {
                            None
                        } else {
                            Some(name.clone())
                        },
                    });
                    *prev = None;
                }
            }
            Err(err) => {
                return Err(map_watch_io_error("watch path", err));
            }
        },
        WatchTargetSnap::Dir(old_map) => {
            let new_map = scan_dir_snapshot(&path, recursive)?;
            for (rel, new_snap) in &new_map {
                match old_map.get(rel) {
                    None => events.push(WatchEventDto {
                        event_type: "rename",
                        filename: Some(rel.clone()),
                    }),
                    Some(old_snap) if old_snap != new_snap => events.push(WatchEventDto {
                        event_type: "change",
                        filename: Some(rel.clone()),
                    }),
                    _ => {}
                }
            }
            for rel in old_map.keys() {
                if !new_map.contains_key(rel) {
                    events.push(WatchEventDto {
                        event_type: "rename",
                        filename: Some(rel.clone()),
                    });
                }
            }
            *old_map = new_map;
        }
    }
    Ok(events)
}

#[op2(fast)]
fn op_node_fs_watch_create(
    state: &mut OpState,
    #[string] path: String,
    recursive: bool,
) -> Result<u32, NodeOpError> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(NodeOpError::new(
            "Error",
            Some("EINVAL"),
            "invalid watch path",
        ));
    }
    let snap = node_fs_perm_snapshot(state);
    let path_buf = snap.check(
        vaeljs_module_policy::permissions::FsVerb::Watch,
        &path,
        false,
    )?;
    // NFS-05/NFS-30: prefer the kernel watcher; only `Unsupported` (no
    // inotify on this platform) falls back to polling snapshots. Cap
    // overflows and missing paths fail at creation.
    let (native, snapshot) = match FsNativeWatch::start(&path_buf, recursive) {
        Ok(watcher) => (Some(watcher), WatchTargetSnap::Dir(BTreeMap::new())),
        Err(err) if err.code() == FsErrorCode::Unsupported => {
            (None, take_initial_snapshot(&path_buf, recursive)?)
        }
        Err(err) => return Err(NodeOpError::from_fs(err)),
    };
    let entry = WatchEntry {
        state: Arc::new(Mutex::new(WatchState {
            path: path_buf.clone(),
            canonical_path: path_buf,
            recursive,
            snapshot,
            native,
        })),
        cancel: Arc::new(Notify::new()),
        closed: Arc::new(AtomicBool::new(false)),
    };
    state.borrow_mut::<NodeWatcherTable>().insert(entry)
}

#[op2]
#[serde]
async fn op_node_fs_watch_poll(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
) -> Result<Option<Vec<WatchEventDto>>, NodeOpError> {
    let entry = {
        let state = state.borrow();
        state.borrow::<NodeWatcherTable>().entries.get(&id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(None);
    };

    loop {
        let notified = entry.cancel.notified();
        if entry.closed.load(Ordering::Acquire) {
            return Ok(None);
        }
        tokio::select! {
            biased;
            () = notified => return Ok(None),
            () = tokio::time::sleep(Duration::from_millis(WATCH_POLL_INTERVAL_MS)) => {}
        }
        if entry.closed.load(Ordering::Acquire) {
            return Ok(None);
        }
        // Recheck the watched canonical path against the live engine on
        // every poll: a post-creation revocation closes the watcher and
        // surfaces ERR_ACCESS_DENIED instead of leaking events.
        {
            let snap = {
                let guard = state.borrow();
                node_fs_perm_snapshot(&guard)
            };
            if snap.checked {
                let canonical = entry
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .canonical_path
                    .clone();
                if let Err(err) = snap.check(
                    vaeljs_module_policy::permissions::FsVerb::Watch,
                    &canonical.to_string_lossy(),
                    false,
                ) {
                    entry.closed.store(true, Ordering::Release);
                    entry.cancel.notify_waiters();
                    return Err(err);
                }
            }
        }
        let watch_state = Arc::clone(&entry.state);
        let events = run_blocking(move || {
            let mut guard = watch_state.lock().unwrap_or_else(|p| p.into_inner());
            poll_watch_diff(&mut guard)
        })
        .await?;
        if !events.is_empty() {
            return Ok(Some(events));
        }
    }
}

#[op2(fast)]
fn op_node_fs_watch_close(state: &mut OpState, #[smi] id: u32) {
    state.borrow_mut::<NodeWatcherTable>().close(id);
}

// ---------------------------------------------------------------------------
// child_process ops
// ---------------------------------------------------------------------------

fn parse_stdio_mode(raw: Option<&str>) -> StdioMode {
    raw.and_then(StdioMode::parse).unwrap_or(StdioMode::Pipe)
}

fn build_spawn_options(dto: SpawnOptsDto, stdin: Option<Vec<u8>>) -> SpawnOptions {
    let clear_env = dto.clear_env || dto.env.is_some();
    SpawnOptions {
        cwd: dto.cwd.map(PathBuf::from),
        env: dto.env,
        clear_env,
        stdin,
        // NCP-15 defence in depth: timeout 0 means no timeout.
        timeout_ms: dto.timeout_ms.filter(|ms| *ms > 0),
        max_buffer: dto.max_buffer.unwrap_or(DEFAULT_MAX_BUFFER),
        stdin_mode: parse_stdio_mode(dto.stdin_mode.as_deref()),
        stdout_mode: parse_stdio_mode(dto.stdout_mode.as_deref()),
        stderr_mode: parse_stdio_mode(dto.stderr_mode.as_deref()),
        uid: dto.uid,
        gid: dto.gid,
        groups: dto.groups,
        argv0: dto.argv0,
    }
}

fn validate_child_limits(args: &[String], opts: &SpawnOptsDto) -> Result<(), NodeOpError> {
    if args.len() > MAX_CHILD_ARGS {
        return Err(NodeOpError::new(
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            format!("args length exceeds maximum ({MAX_CHILD_ARGS})"),
        ));
    }
    if let Some(env) = &opts.env
        && env.len() > MAX_CHILD_ENV
    {
        return Err(NodeOpError::new(
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            format!("options.env exceeds maximum entries ({MAX_CHILD_ENV})"),
        ));
    }
    if let Some(max_buf) = opts.max_buffer
        && max_buf > MAX_MAX_BUFFER
    {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("options.maxBuffer exceeds maximum ({MAX_MAX_BUFFER})"),
        ));
    }
    Ok(())
}

fn spawn_impl(
    cmd: &str,
    args: &[String],
    opts: &SpawnOptions,
    budget: Option<Arc<AtomicUsize>>,
) -> (Result<SpawnResultDto, NodeOpError>, ChildBufferReservation) {
    // R3-H2: when a shared budget is supplied, readers charge ACTUAL
    // retained bytes against the same 64 MiB counter streaming pipes
    // use; the reservation stays alive in the caller until the DTO has
    // been built for JS conversion.
    match spawn_sync_with_budget(cmd, args, opts, budget.as_ref()) {
        Ok((out, reservation)) => {
            // NCP-16: truncated output is an ENOBUFS failure with
            // `status: null` — never a silent status-0 success. Shared
            // budget exhaustion surfaces as ERR_CHILD_PROCESS_STDIO_MAXBUFFER.
            let truncated = out.truncated;
            let budget_exceeded = out.budget_exceeded;
            (
                Ok(SpawnResultDto {
                    status: if truncated { None } else { out.status },
                    signal: out.signal,
                    stdout: out.stdout.into(),
                    stderr: out.stderr.into(),
                    error_code: if budget_exceeded {
                        Some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER")
                    } else if truncated {
                        Some("ENOBUFS")
                    } else if out.timed_out {
                        Some("ETIMEDOUT")
                    } else {
                        None
                    },
                    error_message: if budget_exceeded {
                        Some("child stdio exceeded maximum total buffer".to_owned())
                    } else if truncated {
                        Some(format!("spawnSync {cmd} ENOBUFS"))
                    } else if out.timed_out {
                        Some("Command timed out".to_owned())
                    } else {
                        None
                    },
                    timed_out: out.timed_out,
                    truncated,
                    pid: out.pid,
                }),
                reservation,
            )
        }
        Err(err)
            if matches!(
                err.code(),
                NodeCoreErrorCode::NotFound
                    | NodeCoreErrorCode::PermissionDenied
                    | NodeCoreErrorCode::Io
                    | NodeCoreErrorCode::ProcessError
            ) =>
        {
            (
                Ok(SpawnResultDto {
                    status: None,
                    signal: None,
                    stdout: Vec::new().into(),
                    stderr: Vec::new().into(),
                    error_code: Some(node_error_code_str(&err)),
                    error_message: Some(err.to_string()),
                    timed_out: false,
                    truncated: false,
                    pid: 0,
                }),
                ChildBufferReservation::empty(),
            )
        }
        Err(err) => (
            Err(NodeOpError::from_core(err)),
            ChildBufferReservation::empty(),
        ),
    }
}

#[op2]
#[serde]
fn op_node_child_spawn_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] command: String,
    #[serde] args: Vec<String>,
    #[serde] opts: SpawnOptsDto,
    input: v8::Local<'s, v8::Value>,
) -> Result<SpawnResultDto, NodeOpError> {
    validate_child_limits(&args, &opts)?;
    let stdin = read_optional_v8_bytes(
        scope,
        pristine_view_validators(state),
        input,
        "input must be a TypedArray or DataView",
    )?;
    let spawn_opts = build_spawn_options(opts, stdin);
    // Synchronous spawn: no shared-budget charge (single-threaded JS;
    // per-child max_buffer still caps each stream).
    spawn_impl(&command, &args, &spawn_opts, None).0
}

#[op2]
#[serde]
async fn op_node_child_exec_file_async(
    state: Rc<RefCell<OpState>>,
    #[string] command: String,
    #[serde] args: Vec<String>,
    #[serde] opts: SpawnOptsDto,
    has_input: bool,
    #[buffer(copy)] input: Vec<u8>,
) -> Result<SpawnResultDto, NodeOpError> {
    validate_child_limits(&args, &opts)?;
    // SEC-H4.2/R3-H2+H3: `execFile` shares the 256-slot cap with
    // streaming spawn via an RAII slot guard (released on ANY early
    // return or future drop), and its readers charge ACTUAL retained
    // bytes against the ONE shared 64 MiB `total_buffered` counter.
    // The buffer reservation is held here until the DTO is built for
    // JS conversion (the op's final return), so completed output
    // cannot pile up uncounted.
    let (exec_guard, budget) = {
        let state = state.borrow();
        let table = state.borrow::<crate::node_child_spawn::NodeChildTable>();
        match table.try_acquire_exec_slot() {
            Some(guard) => (guard, table.total_budget()),
            None => {
                return Err(NodeOpError::new(
                    "Error",
                    Some("EMFILE"),
                    "too many child processes",
                ));
            }
        }
    };
    let _exec_guard = exec_guard;
    let stdin = if has_input { Some(input) } else { None };
    let spawn_opts = build_spawn_options(opts, stdin);
    let (outcome, _reservation) =
        run_blocking(move || Ok(spawn_impl(&command, &args, &spawn_opts, Some(budget)))).await?;
    outcome
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildSpawnHandleDto {
    id: u32,
    pid: u32,
    error_code: Option<&'static str>,
    error_message: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildReadDto {
    chunk: Option<deno_core::ToJsBuffer>,
    overflow: bool,
    /// R3-H2: never serialized; keeps the chunk's shared-budget charge
    /// alive inside the async op until the DTO has been converted for
    /// JS (`TypedArray`/`Buffer` construction), then drops it.
    #[serde(skip)]
    #[allow(dead_code)]
    reservation: ChildBufferReservation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildWaitDto {
    status: Option<i32>,
    signal: Option<String>,
    error_code: Option<&'static str>,
    error_message: Option<String>,
}

#[op2]
#[serde]
fn op_node_child_spawn(
    state: &mut OpState,
    #[string] command: String,
    #[serde] args: Vec<String>,
    #[serde] opts: SpawnOptsDto,
) -> Result<ChildSpawnHandleDto, NodeOpError> {
    validate_child_limits(&args, &opts)?;
    let spawn_opts = build_spawn_options(opts, None);
    match state
        .borrow_mut::<crate::node_child_spawn::NodeChildTable>()
        .start(&command, &args, &spawn_opts)
    {
        Ok(started) => Ok(ChildSpawnHandleDto {
            id: started.id,
            pid: started.pid,
            error_code: None,
            error_message: None,
        }),
        Err(crate::node_child_spawn::SpawnStartError::Validation(err)) => {
            Err(NodeOpError::from_core(err))
        }
        Err(crate::node_child_spawn::SpawnStartError::Failed { code, message }) => {
            Ok(ChildSpawnHandleDto {
                id: 0,
                pid: 0,
                error_code: Some(code),
                error_message: Some(message),
            })
        }
    }
}

#[op2]
#[serde]
async fn op_node_child_read(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    #[smi] which: u32,
) -> Result<ChildReadDto, NodeOpError> {
    let child = {
        let state = state.borrow();
        state
            .borrow::<crate::node_child_spawn::NodeChildTable>()
            .get(id)
    };
    let Some(child) = child else {
        return Ok(ChildReadDto {
            chunk: None,
            overflow: false,
            reservation: ChildBufferReservation::empty(),
        });
    };
    let which = u8::try_from(which).unwrap_or(0);
    let read = crate::node_child_spawn::read_child(&child, which).await;
    // R3-H2: the reservation rides along in the DTO (serde-skipped), so
    // the shared-budget charge stays alive until JS conversion of the
    // returned chunk finishes — zero uncounted streaming chunks.
    Ok(ChildReadDto {
        chunk: read.bytes.map(Into::into),
        overflow: read.overflow,
        reservation: read.reservation,
    })
}

#[op2]
async fn op_node_child_stdin_write(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    #[buffer(copy)] bytes: Vec<u8>,
) -> Result<u32, NodeOpError> {
    let child = {
        let state = state.borrow();
        state
            .borrow::<crate::node_child_spawn::NodeChildTable>()
            .get(id)
    };
    let Some(child) = child else {
        return Err(NodeOpError::new(
            "Error",
            Some("EPIPE"),
            "child stdin is closed",
        ));
    };
    let written = crate::node_child_spawn::write_stdin(&child, &bytes)
        .await
        .map_err(|_| NodeOpError::new("Error", Some("EPIPE"), "failed to write child stdin"))?;
    u32::try_from(written)
        .map_err(|_| NodeOpError::new("RangeError", Some("ERR_OUT_OF_RANGE"), "write too large"))
}

#[op2]
async fn op_node_child_stdin_close(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
) -> Result<(), NodeOpError> {
    let child = {
        let state = state.borrow();
        state
            .borrow::<crate::node_child_spawn::NodeChildTable>()
            .get(id)
    };
    if let Some(child) = child {
        crate::node_child_spawn::close_stdin(&child)
            .await
            .map_err(|_| NodeOpError::new("Error", Some("EPIPE"), "failed to close child stdin"))?;
    }
    Ok(())
}

#[op2]
#[serde]
async fn op_node_child_wait(
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
) -> Result<ChildWaitDto, NodeOpError> {
    let child = {
        let state = state.borrow();
        state
            .borrow::<crate::node_child_spawn::NodeChildTable>()
            .get(id)
    };
    let Some(child) = child else {
        return Ok(ChildWaitDto {
            status: None,
            signal: None,
            error_code: Some("ECHILD"),
            error_message: Some("child process is not running".to_owned()),
        });
    };
    let waited = crate::node_child_spawn::wait_child(&child).await;
    Ok(ChildWaitDto {
        status: waited.status,
        signal: waited.signal,
        error_code: waited.error_code,
        error_message: waited.error_message,
    })
}

#[op2]
fn op_node_child_kill(
    state: &mut OpState,
    #[smi] id: u32,
    #[string] signal: Option<String>,
) -> Result<bool, NodeOpError> {
    state
        .borrow_mut::<crate::node_child_spawn::NodeChildTable>()
        .kill(id, signal.as_deref())
        .map_err(|code| {
            // Sec M1-residual: never echo an unbounded attacker string;
            // signals longer than 16 bytes get a static message without
            // copying/formatting the input.
            let message = match signal.as_deref() {
                Some(sig) if sig.len() <= 16 => format!("Unknown signal: {sig}"),
                _ => "Unknown signal".to_owned(),
            };
            NodeOpError::new("TypeError", Some(code), message)
        })
}

#[op2(fast)]
fn op_node_child_release(state: &mut OpState, #[smi] id: u32) {
    state
        .borrow_mut::<crate::node_child_spawn::NodeChildTable>()
        .release(id);
}

/// NCP-19: records `unref()` on the native child so runtime shutdown
/// detaches it instead of killing it with the rest of the table.
#[op2(fast)]
fn op_node_child_set_unref(state: &mut OpState, #[smi] id: u32, unref: bool) {
    state
        .borrow::<crate::node_child_spawn::NodeChildTable>()
        .set_unref(id, unref);
}

// ---------------------------------------------------------------------------
// crypto ops
// ---------------------------------------------------------------------------

fn map_random_bytes_err(err: vaeljs_node_core::crypto::envelope::EnvelopeError) -> NodeOpError {
    let class = match err.code() {
        EnvelopeErrorCode::Limit => "RangeError",
        _ => "Error",
    };
    NodeOpError::new(class, Some(err.code().as_str()), err.to_string())
}

#[op2]
#[buffer]
fn op_node_crypto_random_bytes(size: f64) -> Result<Vec<u8>, NodeOpError> {
    let size = parse_nonneg_usize(size, "size")?;
    random_bytes(size).map_err(map_random_bytes_err)
}

const ASYMMETRIC_BYTES_TYPE: &str = "asymmetric input must be a Uint8Array";

fn map_asymmetric_error(
    error: vaeljs_node_core::crypto_asymmetric::AsymmetricError,
) -> NodeOpError {
    NodeOpError::new("Error", Some(error.code()), error.to_string())
}

#[op2]
#[buffer]
fn op_node_crypto_asymmetric<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] operation: &str,
    #[string] options: &str,
    key: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
    extra: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, NodeOpError> {
    use vaeljs_node_core::crypto_asymmetric::{run, validate_input_sizes};
    let size = |value| {
        v8::Local::<v8::Uint8Array>::try_from(value)
            .map(|view| view.byte_length())
            .map_err(|_| NodeOpError::type_err(ASYMMETRIC_BYTES_TYPE))
    };
    validate_input_sizes(
        operation,
        options.len(),
        size(key)?,
        size(data)?,
        size(extra)?,
    )
    .map_err(map_asymmetric_error)?;
    let mut read = |value| {
        read_v8_bytes(
            scope,
            pristine_view_validators(state),
            value,
            ASYMMETRIC_BYTES_TYPE,
        )
        .map(Zeroizing::new)
    };
    let key = read(key)?;
    let data = read(data)?;
    let extra = read(extra)?;
    Ok(run(operation, options, &key, &data, &extra)
        .map_err(map_asymmetric_error)?
        .to_vec())
}

struct AsymmetricBudget {
    jobs: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
}

impl Default for AsymmetricBudget {
    fn default() -> Self {
        Self {
            jobs: Arc::new(Semaphore::new(64)),
            bytes: Arc::new(Semaphore::new(
                vaeljs_node_core::crypto_asymmetric::MAX_DATA,
            )),
        }
    }
}

/// Bounded concurrency + byte budget for asynchronous KDF/randomness work,
/// mirroring the Lite engine budget (jobs and charged bytes; a single
/// oversize job may run alone so one legitimate large scrypt is not
/// rejected merely for exceeding the aggregate byte window).
struct CryptoAsyncBudget {
    state: std::sync::Mutex<CryptoBudgetState>,
}

#[derive(Default)]
struct CryptoBudgetState {
    pending_jobs: usize,
    pending_bytes: usize,
    kdf_jobs: usize,
    kdf_bytes: usize,
}

const MAX_PENDING_CRYPTO_JOBS: usize = 64;
const MAX_PENDING_CRYPTO_BYTES: usize = 64 * 1024 * 1024;
/// Heavy KDFs (pbkdf2/scrypt) get their own bounded pool so one large
/// derivation can never starve fast ops (randomBytes/hkdf) in the main pool.
const MAX_PENDING_KDF_JOBS: usize = 64;
const MAX_PENDING_KDF_BYTES: usize = 64 * 1024 * 1024;

struct CryptoReservation {
    budget: Arc<CryptoAsyncBudget>,
    bytes: usize,
    kdf: bool,
}

impl Drop for CryptoReservation {
    fn drop(&mut self) {
        let mut guard = self
            .budget
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.kdf {
            guard.kdf_jobs = guard.kdf_jobs.saturating_sub(1);
            guard.kdf_bytes = guard.kdf_bytes.saturating_sub(self.bytes);
        } else {
            guard.pending_jobs = guard.pending_jobs.saturating_sub(1);
            guard.pending_bytes = guard.pending_bytes.saturating_sub(self.bytes);
        }
    }
}

impl Default for CryptoAsyncBudget {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(CryptoBudgetState::default()),
        }
    }
}

fn crypto_reserve(
    state: &Rc<RefCell<OpState>>,
    bytes: usize,
) -> Result<CryptoReservation, NodeOpError> {
    let busy = || {
        NodeOpError::new(
            "RangeError",
            Some("ERR_CRYPTO_BUSY"),
            "too much asynchronous crypto work is pending",
        )
    };
    let budget = {
        let borrowed = state.borrow();
        Arc::clone(borrowed.borrow::<Arc<CryptoAsyncBudget>>())
    };
    {
        let mut guard = budget
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.pending_jobs >= MAX_PENDING_CRYPTO_JOBS {
            return Err(busy());
        }
        let next_bytes = guard.pending_bytes.saturating_add(bytes);
        if next_bytes > MAX_PENDING_CRYPTO_BYTES && guard.pending_jobs > 0 {
            return Err(busy());
        }
        guard.pending_jobs += 1;
        guard.pending_bytes = next_bytes;
    }
    Ok(CryptoReservation {
        budget,
        bytes,
        kdf: false,
    })
}

/// Reserve from the heavy-KDF pool (pbkdf2/scrypt), bounded separately
/// from fast operations.
fn crypto_reserve_kdf(
    state: &Rc<RefCell<OpState>>,
    bytes: usize,
) -> Result<CryptoReservation, NodeOpError> {
    let busy = || {
        NodeOpError::new(
            "RangeError",
            Some("ERR_CRYPTO_BUSY"),
            "too much asynchronous crypto work is pending",
        )
    };
    let budget = {
        let borrowed = state.borrow();
        Arc::clone(borrowed.borrow::<Arc<CryptoAsyncBudget>>())
    };
    {
        let mut guard = budget
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.kdf_jobs >= MAX_PENDING_KDF_JOBS {
            return Err(busy());
        }
        let next_bytes = guard.kdf_bytes.saturating_add(bytes);
        if next_bytes > MAX_PENDING_KDF_BYTES && guard.kdf_jobs > 0 {
            return Err(busy());
        }
        guard.kdf_jobs += 1;
        guard.kdf_bytes = next_bytes;
    }
    Ok(CryptoReservation {
        budget,
        bytes,
        kdf: true,
    })
}

/// O(1) open-digest counter (avoids scanning the whole resource table on
/// every hash creation).
struct DigestHandleCount(usize);

struct AsymmetricOutput(Zeroizing<Vec<u8>>);

impl<'s> deno_core::ToV8<'s> for AsymmetricOutput {
    type Error = NodeOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        // Only hand off the bytes after allocating the property name. The
        // promise resolves the null-prototype envelope, never the byte view.
        let failure = || NodeOpError::type_err("cannot transfer asymmetric result");
        let key = v8::String::new(scope, "bytes").ok_or_else(failure)?;
        let len = self.0.len();
        let store = v8::ArrayBuffer::new_backing_store_from_vec(self.0.to_vec()).make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        let bytes = v8::Uint8Array::new(scope, buffer, 0, len).ok_or_else(failure)?;
        let null = v8::null(scope);
        Ok(v8::Object::with_prototype_and_properties(
            scope,
            null.into(),
            &[key.into()],
            &[bytes.into()],
        )
        .into())
    }
}

#[op2]
#[scoped]
async fn op_node_crypto_asymmetric_async(
    state: Rc<RefCell<OpState>>,
    #[string] operation: String,
    #[string] options: String,
    #[buffer] key: JsBuffer,
    #[buffer] data: JsBuffer,
    #[buffer] extra: JsBuffer,
) -> Result<AsymmetricOutput, NodeOpError> {
    use vaeljs_node_core::crypto_asymmetric::{run, validate_input_sizes};
    validate_input_sizes(
        &operation,
        options.len(),
        key.len(),
        data.len(),
        extra.len(),
    )
    .map_err(map_asymmetric_error)?;
    let pending_bytes = (key.len() + data.len() + extra.len()) as u32;
    let busy = || {
        NodeOpError::new(
            "RangeError",
            Some("ERR_CRYPTO_BUSY"),
            "too much asynchronous crypto work is pending",
        )
    };
    let (job, memory) = {
        let state = state.borrow();
        let budget = state.borrow::<AsymmetricBudget>();
        (
            Arc::clone(&budget.jobs)
                .try_acquire_owned()
                .map_err(|_| busy())?,
            Arc::clone(&budget.bytes)
                .try_acquire_many_owned(pending_bytes)
                .map_err(|_| busy())?,
        )
    };
    let key = Zeroizing::new(key.to_vec());
    let data = Zeroizing::new(data.to_vec());
    let extra = Zeroizing::new(extra.to_vec());
    run_blocking(move || {
        let _reservation = (job, memory);
        run(&operation, &options, &key, &data, &extra)
            .map(AsymmetricOutput)
            .map_err(map_asymmetric_error)
    })
    .await
}

#[op2]
#[buffer]
#[scoped]
async fn op_node_crypto_random_bytes_async(
    state: Rc<RefCell<OpState>>,
    size: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let size = parse_nonneg_usize(size, "size")?;
    let reservation = crypto_reserve(&state, size)?;
    run_blocking(move || {
        let _reservation = reservation;
        random_bytes(size).map_err(map_random_bytes_err)
    })
    .await
}

#[op2]
#[string]
fn op_node_crypto_random_uuid() -> Result<String, NodeOpError> {
    random_uuid().map_err(NodeOpError::from_core)
}

#[op2(fast)]
fn op_node_crypto_random_int(min: f64, max: f64) -> Result<f64, NodeOpError> {
    let min_i = parse_safe_i64(min, "min")?;
    let max_i = parse_safe_i64(max, "max")?;
    let val = random_int(min_i, max_i).map_err(map_random_bytes_err)?;
    Ok(val as f64)
}

fn ensure_digest_capacity(state: &OpState) -> Result<(), NodeOpError> {
    if state.borrow::<DigestHandleCount>().0 >= MAX_OPEN_DIGESTS {
        return Err(NodeOpError::new(
            "RangeError",
            Some("ERR_CRYPTO_TOO_MANY_OBJECTS"),
            "too many open digest handles",
        ));
    }
    Ok(())
}

#[op2(fast)]
fn op_node_crypto_hash_close(state: &mut OpState, #[smi] id: ResourceId) {
    if state.resource_table.take::<NodeDigestResource>(id).is_ok() {
        let count = &mut state.borrow_mut::<DigestHandleCount>().0;
        *count = count.saturating_sub(1);
    }
}

#[op2(nofast)]
#[smi]
fn op_node_crypto_hash_clone(
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> Result<ResourceId, NodeOpError> {
    ensure_digest_capacity(state)?;
    let resource = state
        .resource_table
        .get::<NodeDigestResource>(id)
        .map_err(|_| {
            NodeOpError::new(
                "Error",
                Some("ERR_CRYPTO_INVALID_STATE"),
                "Digest already called",
            )
        })?;
    let cloned = resource.0.borrow().as_ref().cloned().ok_or_else(|| {
        NodeOpError::new(
            "Error",
            Some("ERR_CRYPTO_INVALID_STATE"),
            "Digest already called",
        )
    })?;
    let new_id = state
        .resource_table
        .add(NodeDigestResource(RefCell::new(Some(cloned))));
    state.borrow_mut::<DigestHandleCount>().0 += 1;
    Ok(new_id)
}

fn unsupported_digest() -> NodeOpError {
    NodeOpError::new(
        "Error",
        Some("ERR_CRYPTO_HASH_UNKNOWN"),
        "Digest method not supported",
    )
}

fn parse_hash_alg_for_kdf(name: &str) -> Result<HashAlgorithm, NodeOpError> {
    HashAlgorithm::parse(name).ok_or_else(|| {
        NodeOpError::new(
            "TypeError",
            Some("ERR_CRYPTO_INVALID_DIGEST"),
            "Invalid digest",
        )
    })
}

#[op2(fast)]
#[smi]
fn op_node_crypto_hash_create(
    state: &mut OpState,
    #[string] algorithm: String,
) -> Result<ResourceId, NodeOpError> {
    ensure_digest_capacity(state)?;
    let alg = HashAlgorithm::parse(&algorithm).ok_or_else(unsupported_digest)?;
    let res = NodeDigestResource(RefCell::new(Some(DigestState::hash(alg))));
    let id = state.resource_table.add(res);
    state.borrow_mut::<DigestHandleCount>().0 += 1;
    Ok(id)
}

#[op2(nofast)]
#[smi]
fn op_node_crypto_hmac_create<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] algorithm: String,
    key: v8::Local<'s, v8::Value>,
) -> Result<ResourceId, NodeOpError> {
    ensure_digest_capacity(state)?;
    let alg = HmacAlgorithm::parse(&algorithm).ok_or_else(unsupported_digest)?;
    let key_bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        key,
        "key must be a TypedArray or DataView",
    )?;
    let digest = DigestState::hmac(alg, &key_bytes).map_err(|err| {
        let class = if err.code() == vaeljs_node_core::crypto::hash::HashErrorCode::Limit {
            "RangeError"
        } else {
            "Error"
        };
        NodeOpError::new(class, Some(err.code().as_str()), err.to_string())
    })?;
    let res = NodeDigestResource(RefCell::new(Some(digest)));
    let id = state.resource_table.add(res);
    state.borrow_mut::<DigestHandleCount>().0 += 1;
    Ok(id)
}

#[op2(nofast)]
fn op_node_crypto_hash_update<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    data: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let res = state
        .resource_table
        .get::<NodeDigestResource>(id)
        .map_err(|_| {
            NodeOpError::new(
                "Error",
                Some("ERR_CRYPTO_INVALID_STATE"),
                "Digest already called",
            )
        })?;
    let mut guard = res.0.borrow_mut();
    let Some(digest) = guard.as_mut() else {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_CRYPTO_INVALID_STATE"),
            "Digest already called",
        ));
    };
    digest
        .update(&bytes)
        .map_err(|err| NodeOpError::new("Error", Some(err.code().as_str()), err.to_string()))
}

#[op2]
#[buffer]
fn op_node_crypto_hash_digest(
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> Result<Vec<u8>, NodeOpError> {
    let res = state
        .resource_table
        .take::<NodeDigestResource>(id)
        .map_err(|_| {
            NodeOpError::new(
                "Error",
                Some("ERR_CRYPTO_INVALID_STATE"),
                "Digest already called",
            )
        })?;
    let digest = res.0.borrow_mut().take().ok_or_else(|| {
        NodeOpError::new(
            "Error",
            Some("ERR_CRYPTO_INVALID_STATE"),
            "Digest already called",
        )
    })?;
    let count = &mut state.borrow_mut::<DigestHandleCount>().0;
    *count = count.saturating_sub(1);
    Ok(digest.finalize())
}

fn pbkdf2_impl(
    alg: HashAlgorithm,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    keylen: usize,
) -> Result<Vec<u8>, NodeOpError> {
    if keylen == 0 {
        return Ok(Vec::new());
    }
    let derived =
        core_pbkdf2_zeroizing(alg, password, salt, iterations, keylen).map_err(|err| {
            let (class, code) = match err.code() {
                vaeljs_node_core::crypto::password::PasswordErrorCode::Range => {
                    ("RangeError", Some("ERR_OUT_OF_RANGE"))
                }
                _ => ("Error", err.code().as_str()),
            };
            NodeOpError::new(class, code, err.to_string())
        })?;
    Ok(derived.to_vec())
}

#[op2]
#[buffer]
fn op_node_crypto_pbkdf2_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    iterations: f64,
    keylen: f64,
    #[string] digest: String,
) -> Result<Vec<u8>, NodeOpError> {
    let iterations = parse_nonneg_u32(iterations, "iterations")?;
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let alg = parse_hash_alg_for_kdf(&digest)?;
    let pw_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        password,
        "password must be a TypedArray or DataView",
    )?);
    let salt_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        salt,
        "salt must be a TypedArray or DataView",
    )?);
    pbkdf2_impl(alg, &pw_bytes, &salt_bytes, iterations, keylen)
}

#[op2]
#[buffer]
#[scoped]
async fn op_node_crypto_pbkdf2_async(
    state: Rc<RefCell<OpState>>,
    #[string] digest: String,
    #[buffer] password: JsBuffer,
    #[buffer] salt: JsBuffer,
    iterations: f64,
    keylen: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let password = Zeroizing::new(password.to_vec());
    let salt = Zeroizing::new(salt.to_vec());
    let iterations = parse_nonneg_u32(iterations, "iterations")?;
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let alg = parse_hash_alg_for_kdf(&digest)?;
    let charge = password
        .len()
        .saturating_add(salt.len())
        .saturating_add(keylen);
    let reservation =
        crypto_reserve_kdf(&state, (iterations as usize).saturating_mul(32).max(charge))?;
    run_blocking(move || {
        let _reservation = reservation;
        pbkdf2_impl(alg, &password, &salt, iterations, keylen)
    })
    .await
}

#[op2(nofast)]
fn op_node_crypto_timing_safe_equal<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    a: v8::Local<'s, v8::Value>,
    b: v8::Local<'s, v8::Value>,
) -> Result<bool, NodeOpError> {
    let a_bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        a,
        "buf1 must be a TypedArray or DataView",
    )?;
    let b_bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        b,
        "buf2 must be a TypedArray or DataView",
    )?;
    timing_safe_equal(&a_bytes, &b_bytes).map_err(|err| {
        NodeOpError::range_err(Some("ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH"), err.to_string())
    })
}

#[op2]
#[buffer]
#[allow(clippy::too_many_arguments)]
fn op_node_crypto_scrypt_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    password: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    keylen: f64,
    log_n: f64,
    r: f64,
    p: f64,
    maxmem: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let log_n_u32 = parse_nonneg_u32(log_n, "logN")?;
    let log_n = u8::try_from(log_n_u32)
        .map_err(|_| NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "logN out of range"))?;
    let r = parse_nonneg_u32(r, "r")?;
    let p = parse_nonneg_u32(p, "p")?;
    let maxmem = parse_opt_nonneg_usize(maxmem, "maxmem")?;
    let pw_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        password,
        "password must be a TypedArray or DataView",
    )?);
    let salt_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        salt,
        "salt must be a TypedArray or DataView",
    )?);
    core_scrypt_derive(&pw_bytes, &salt_bytes, keylen, log_n, r, p, maxmem)
        .map_err(NodeOpError::from_scrypt)
}

#[op2]
#[buffer]
#[scoped]
async fn op_node_crypto_scrypt_async(
    state: Rc<RefCell<OpState>>,
    #[buffer] password: JsBuffer,
    #[buffer] salt: JsBuffer,
    keylen: f64,
    log_n: f64,
    r: f64,
    p: f64,
    maxmem: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let password = Zeroizing::new(password.to_vec());
    let salt = Zeroizing::new(salt.to_vec());
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let log_n_u32 = parse_nonneg_u32(log_n, "logN")?;
    let log_n = u8::try_from(log_n_u32)
        .map_err(|_| NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "logN out of range"))?;
    let r = parse_nonneg_u32(r, "r")?;
    let p = parse_nonneg_u32(p, "p")?;
    let maxmem = parse_opt_nonneg_usize(maxmem, "maxmem")?;
    // Validate parameters (log_n < 31, r/p > 0, effective memory within
    // maxmem and the hard cap) BEFORE reserving budget so invalid input
    // always surfaces its parameter error, never ERR_CRYPTO_BUSY. The
    // validated scratch size also becomes the budget charge.
    let scratch = vaeljs_node_core::crypto::scrypt::scrypt_scratch_bytes(log_n, r, p, maxmem)
        .map_err(NodeOpError::from_scrypt)?;
    let charge = scratch
        .saturating_add(password.len())
        .saturating_add(salt.len())
        .saturating_add(keylen);
    let reservation = crypto_reserve_kdf(&state, charge)?;
    run_blocking(move || {
        let _reservation = reservation;
        core_scrypt_derive(&password, &salt, keylen, log_n, r, p, maxmem)
            .map_err(NodeOpError::from_scrypt)
    })
    .await
}

#[op2]
#[buffer]
fn op_node_crypto_hkdf_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] digest: String,
    ikm: v8::Local<'s, v8::Value>,
    salt: v8::Local<'s, v8::Value>,
    info: v8::Local<'s, v8::Value>,
    keylen: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let alg = parse_hash_alg_for_kdf(&digest)?;
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let ikm_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        ikm,
        "ikm must be a TypedArray or DataView",
    )?);
    let salt_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        salt,
        "salt must be a TypedArray or DataView",
    )?);
    let info_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        info,
        "info must be a TypedArray or DataView",
    )?);
    core_hkdf(alg, &ikm_bytes, &salt_bytes, &info_bytes, keylen).map_err(NodeOpError::from_hkdf)
}

#[op2]
#[buffer]
#[scoped]
async fn op_node_crypto_hkdf_async(
    state: Rc<RefCell<OpState>>,
    #[string] digest: String,
    #[buffer] ikm: JsBuffer,
    #[buffer] salt: JsBuffer,
    #[buffer] info: JsBuffer,
    keylen: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let ikm = Zeroizing::new(ikm.to_vec());
    let salt = Zeroizing::new(salt.to_vec());
    let info = Zeroizing::new(info.to_vec());
    let alg = parse_hash_alg_for_kdf(&digest)?;
    let keylen = parse_nonneg_usize(keylen, "keylen")?;
    let charge = ikm
        .len()
        .saturating_add(salt.len())
        .saturating_add(info.len())
        .saturating_add(keylen);
    let reservation = crypto_reserve(&state, charge)?;
    run_blocking(move || {
        let _reservation = reservation;
        core_hkdf(alg, &ikm, &salt, &info, keylen).map_err(NodeOpError::from_hkdf)
    })
    .await
}

#[op2(nofast)]
fn op_node_crypto_cipher_create<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    is_encrypt: bool,
    #[string] algorithm: String,
    key: v8::Local<'s, v8::Value>,
    iv: v8::Local<'s, v8::Value>,
    padding: bool,
    auth_tag_length: f64,
) -> Result<u32, NodeOpError> {
    let tag_len = parse_nonneg_usize(auth_tag_length, "authTagLength")?;
    let alg = SymmetricAlgorithm::parse(&algorithm).ok_or_else(|| {
        NodeOpError::new("Error", Some("ERR_CRYPTO_UNKNOWN_CIPHER"), "Unknown cipher")
    })?;
    let dir = if is_encrypt {
        CipherDirection::Encrypt
    } else {
        CipherDirection::Decrypt
    };
    let key_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        key,
        "key must be a TypedArray or DataView",
    )?);
    let iv_bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        iv,
        "iv must be a TypedArray or DataView",
    )?);
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .create_symmetric_with_tag_len(dir, alg, &key_bytes, &iv_bytes, padding, tag_len)
        .map_err(NodeOpError::from_cipher)
}

/// Validates a JS `plaintextLength` number for CCM declaration.
fn parse_ccm_plaintext_length(value: f64) -> Result<u64, NodeOpError> {
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value >= 18446744073709551616.0
    {
        return Err(NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            "The property 'options.plaintextLength' is invalid",
        ));
    }
    Ok(value as u64)
}

#[op2]
#[buffer]
fn op_node_crypto_cipher_update<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    handle: f64,
    data: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let bytes = Zeroizing::new(read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?);
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .get_mut(id)
        .map_err(NodeOpError::from_cipher)?
        .update(&bytes)
        .map_err(NodeOpError::from_cipher)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CipherFinalDto {
    data: deno_core::ToJsBuffer,
    auth_tag: Option<deno_core::ToJsBuffer>,
}

#[op2]
#[serde]
fn op_node_crypto_cipher_final(
    state: &mut OpState,
    handle: f64,
) -> Result<CipherFinalDto, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let table = &mut state.borrow_mut::<NodeCipherTable>().0;
    let res = (|| {
        let cipher = table.get_mut(id).map_err(NodeOpError::from_cipher)?;
        let data = cipher.finalize().map_err(NodeOpError::from_cipher)?;
        let auth_tag = cipher
            .auth_tag()
            .ok()
            .map(|tag| deno_core::ToJsBuffer::from(tag.to_vec()));
        Ok(CipherFinalDto {
            data: deno_core::ToJsBuffer::from(data),
            auth_tag,
        })
    })();
    table.close(id);
    res
}

#[op2(fast)]
fn op_node_crypto_cipher_set_padding(
    state: &mut OpState,
    handle: f64,
    auto_padding: bool,
) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .get_mut(id)
        .map_err(NodeOpError::from_cipher)?
        .set_padding(auto_padding)
        .map_err(NodeOpError::from_cipher)
}

#[op2(nofast)]
fn op_node_crypto_cipher_set_aad<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    handle: f64,
    aad: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        aad,
        "aad must be a TypedArray or DataView",
    )?;
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .get_mut(id)
        .map_err(NodeOpError::from_cipher)?
        .set_aad(bytes)
        .map_err(NodeOpError::from_cipher)
}

#[op2(fast)]
fn op_node_crypto_cipher_set_plaintext_length(
    state: &mut OpState,
    handle: f64,
    plaintext_length: f64,
) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let len = parse_ccm_plaintext_length(plaintext_length)?;
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .get_mut(id)
        .map_err(NodeOpError::from_cipher)?
        .set_ccm_plaintext_length(len)
        .map_err(NodeOpError::from_cipher)
}

#[op2(nofast)]
fn op_node_crypto_cipher_set_tag<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    handle: f64,
    tag: v8::Local<'s, v8::Value>,
) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        tag,
        "tag must be a TypedArray or DataView",
    )?;
    state
        .borrow_mut::<NodeCipherTable>()
        .0
        .get_mut(id)
        .map_err(NodeOpError::from_cipher)?
        .set_tag(&bytes)
        .map_err(NodeOpError::from_cipher)
}

#[op2(fast)]
fn op_node_crypto_cipher_close(state: &mut OpState, handle: f64) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    state.borrow_mut::<NodeCipherTable>().0.close(id);
    Ok(())
}

#[op2]
#[buffer]
fn op_node_crypto_cipher_auth_tag(
    state: &mut OpState,
    handle: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let table = &mut state.borrow_mut::<NodeCipherTable>().0;
    let tag = table
        .get(id)
        .map_err(NodeOpError::from_cipher)?
        .auth_tag()
        .map_err(NodeOpError::from_cipher)?;
    Ok(tag.to_vec())
}

// ---------------------------------------------------------------------------
// zlib ops (sync + async)
// ---------------------------------------------------------------------------

/// Decompression result carrying the decoder's consumed-input count for
/// `info: true` (`engine.bytesWritten`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ZlibDecompressDto {
    data: deno_core::ToJsBuffer,
    bytes_written: usize,
}

impl ZlibDecompressDto {
    fn new(data: Vec<u8>, consumed: usize) -> Self {
        Self {
            data: deno_core::ToJsBuffer::from(data),
            bytes_written: consumed,
        }
    }
}

/// Per-isolate budget for asynchronous zlib work: at most 32 concurrent
/// jobs and 256 MiB of aggregate pending input/output charge.
struct ZlibAsyncBudget {
    state: std::sync::Mutex<(usize, usize)>,
}

const MAX_PENDING_ZLIB_JOBS: usize = 32;
const MAX_PENDING_ZLIB_BYTES: usize = 256 * 1024 * 1024;

struct ZlibReservation {
    budget: Arc<ZlibAsyncBudget>,
    bytes: usize,
}

impl Drop for ZlibReservation {
    fn drop(&mut self) {
        let mut guard = self
            .budget
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.0 = guard.0.saturating_sub(1);
        guard.1 = guard.1.saturating_sub(self.bytes);
    }
}

impl Default for ZlibAsyncBudget {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new((0, 0)),
        }
    }
}

fn zlib_reserve(
    state: &Rc<RefCell<OpState>>,
    bytes: usize,
) -> Result<ZlibReservation, NodeOpError> {
    let budget = {
        let borrowed = state.borrow();
        Arc::clone(borrowed.borrow::<Arc<ZlibAsyncBudget>>())
    };
    {
        let mut guard = budget
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.0 >= MAX_PENDING_ZLIB_JOBS {
            return Err(NodeOpError::new(
                "RangeError",
                Some("ERR_BUFFER_TOO_LARGE"),
                "too much asynchronous zlib work is pending",
            ));
        }
        let next = guard.1.saturating_add(bytes);
        if next > MAX_PENDING_ZLIB_BYTES && guard.0 > 0 {
            return Err(NodeOpError::new(
                "RangeError",
                Some("ERR_BUFFER_TOO_LARGE"),
                "too much asynchronous zlib work is pending",
            ));
        }
        guard.0 += 1;
        guard.1 = next;
    }
    Ok(ZlibReservation { budget, bytes })
}

fn zlib_async_charge(input_len: usize, max_output: Option<usize>, dictionary_len: usize) -> usize {
    input_len
        .saturating_add(max_output.unwrap_or(input_len))
        .saturating_add(dictionary_len)
}

#[op2]
#[buffer]
fn op_node_zlib_gzip_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: None,
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    zlib_gzip_with(&bytes, opts).map_err(NodeOpError::from_core)
}

#[op2]
#[serde]
fn op_node_zlib_gunzip_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let (data, consumed) =
        zlib_gunzip_with_consumed(&bytes, max_output).map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
#[buffer]
fn op_node_zlib_deflate_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    zlib_deflate_with(&bytes, opts).map_err(NodeOpError::from_core)
}

#[op2]
#[serde]
fn op_node_zlib_inflate_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
    };
    let (data, consumed) =
        zlib_inflate_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
#[buffer]
fn op_node_zlib_deflate_raw_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    zlib_deflate_raw_with(&bytes, opts).map_err(NodeOpError::from_core)
}

#[op2]
#[serde]
fn op_node_zlib_inflate_raw_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
    };
    let (data, consumed) =
        zlib_inflate_raw_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
#[serde]
fn op_node_zlib_unzip_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
    };
    let (data, consumed) =
        zlib_unzip_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
fn op_node_zlib_crc32<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    initial: Option<f64>,
) -> Result<u32, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let initial = parse_opt_nonneg_u32(initial, "value")?;
    Ok(zlib_crc32(&bytes, initial))
}

#[op2]
#[buffer]
async fn op_node_zlib_gzip_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: None,
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        zlib_gzip_with(&bytes, opts).map_err(NodeOpError::from_core)
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_gunzip_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let reservation = zlib_reserve(&state, zlib_async_charge(bytes.len(), max_output, 0))?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) =
            zlib_gunzip_with_consumed(&bytes, max_output).map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

#[op2]
#[buffer]
async fn op_node_zlib_deflate_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    #[buffer(copy)] dictionary: Vec<u8>,
) -> Result<Vec<u8>, NodeOpError> {
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: (!dictionary.is_empty()).then_some(dictionary),
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        zlib_deflate_with(&bytes, opts).map_err(NodeOpError::from_core)
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_inflate_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    #[buffer(copy)] dictionary: Vec<u8>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: (!dictionary.is_empty()).then_some(dictionary),
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) =
            zlib_inflate_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

#[op2]
#[buffer]
async fn op_node_zlib_deflate_raw_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    level: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    #[buffer(copy)] dictionary: Vec<u8>,
) -> Result<Vec<u8>, NodeOpError> {
    let opts = CompressOptions {
        level: parse_opt_nonneg_u32(level, "level")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: (!dictionary.is_empty()).then_some(dictionary),
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        zlib_deflate_raw_with(&bytes, opts).map_err(NodeOpError::from_core)
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_inflate_raw_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    #[buffer(copy)] dictionary: Vec<u8>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: (!dictionary.is_empty()).then_some(dictionary),
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) =
            zlib_inflate_raw_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_unzip_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    #[buffer(copy)] dictionary: Vec<u8>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let opts = InflateOptions {
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary: (!dictionary.is_empty()).then_some(dictionary),
    };
    let reservation = zlib_reserve(
        &state,
        zlib_async_charge(
            bytes.len(),
            opts.max_output,
            opts.dictionary.as_ref().map_or(0, Vec::len),
        ),
    )?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) =
            zlib_unzip_with_consumed(&bytes, opts).map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

fn zlib_stream_opts(
    level: Option<f64>,
    quality: Option<f64>,
    lgwin: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: Option<Vec<u8>>,
    reject_trailing: bool,
) -> Result<ZlibStreamOptions, NodeOpError> {
    Ok(ZlibStreamOptions {
        level: parse_opt_signed_i32(level, "level")?,
        quality: parse_opt_nonneg_u32(quality, "quality")?,
        lgwin: parse_opt_nonneg_u32(lgwin, "lgwin")?,
        max_output: parse_opt_nonneg_usize(max_output, "maxOutputLength")?,
        window_bits: parse_opt_nonneg_u32(window_bits, "windowBits")?,
        dictionary,
        reject_trailing,
    })
}

#[op2]
#[buffer]
fn op_node_zlib_brotli_compress_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    quality: Option<f64>,
    lgwin: Option<f64>,
    max_output: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let quality = parse_opt_nonneg_u32(quality, "quality")?;
    let lgwin = parse_opt_nonneg_u32(lgwin, "lgwin")?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    zlib_brotli_compress_with(&bytes, quality, lgwin, max_output).map_err(NodeOpError::from_core)
}

#[op2]
#[serde]
fn op_node_zlib_brotli_decompress_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let (data, consumed) =
        zlib_brotli_decompress_with_consumed(&bytes, max_output).map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
#[buffer]
async fn op_node_zlib_brotli_compress_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    quality: Option<f64>,
    lgwin: Option<f64>,
    max_output: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let quality = parse_opt_nonneg_u32(quality, "quality")?;
    let lgwin = parse_opt_nonneg_u32(lgwin, "lgwin")?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let reservation = zlib_reserve(&state, zlib_async_charge(bytes.len(), max_output, 0))?;
    run_blocking(move || {
        let _reservation = reservation;
        zlib_brotli_compress_with(&bytes, quality, lgwin, max_output)
            .map_err(NodeOpError::from_core)
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_brotli_decompress_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let reservation = zlib_reserve(&state, zlib_async_charge(bytes.len(), max_output, 0))?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) = zlib_brotli_decompress_with_consumed(&bytes, max_output)
            .map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

#[op2]
#[buffer]
fn op_node_zlib_zstd_compress_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    level: Option<f64>,
    max_output: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let level = parse_opt_signed_i32(level, "level")?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    zlib_zstd_compress_with(&bytes, level, max_output).map_err(NodeOpError::from_core)
}

#[op2]
#[serde]
fn op_node_zlib_zstd_decompress_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    data: v8::Local<'s, v8::Value>,
    max_output: Option<f64>,
    window_log_max: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "data must be a TypedArray or DataView",
    )?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let window_log_max = parse_opt_nonneg_u32(window_log_max, "windowLogMax")?;
    let (data, consumed) = zlib_zstd_decompress_with_consumed(&bytes, max_output, window_log_max)
        .map_err(NodeOpError::from_core)?;
    Ok(ZlibDecompressDto::new(data, consumed))
}

#[op2]
#[buffer]
async fn op_node_zlib_zstd_compress_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    level: Option<f64>,
    max_output: Option<f64>,
) -> Result<Vec<u8>, NodeOpError> {
    let level = parse_opt_signed_i32(level, "level")?;
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let reservation = zlib_reserve(&state, zlib_async_charge(bytes.len(), max_output, 0))?;
    run_blocking(move || {
        let _reservation = reservation;
        zlib_zstd_compress_with(&bytes, level, max_output).map_err(NodeOpError::from_core)
    })
    .await
}

#[op2]
#[serde]
async fn op_node_zlib_zstd_decompress_async(
    state: Rc<RefCell<OpState>>,
    #[buffer(copy)] bytes: Vec<u8>,
    max_output: Option<f64>,
    window_log_max: Option<f64>,
) -> Result<ZlibDecompressDto, NodeOpError> {
    let max_output = parse_opt_nonneg_usize(max_output, "maxOutputLength")?;
    let window_log_max = parse_opt_nonneg_u32(window_log_max, "windowLogMax")?;
    let reservation = zlib_reserve(&state, zlib_async_charge(bytes.len(), max_output, 0))?;
    run_blocking(move || {
        let _reservation = reservation;
        let (data, consumed) =
            zlib_zstd_decompress_with_consumed(&bytes, max_output, window_log_max)
                .map_err(NodeOpError::from_core)?;
        Ok(ZlibDecompressDto::new(data, consumed))
    })
    .await
}

#[op2]
fn op_node_zlib_stream_create<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] kind: String,
    level: Option<f64>,
    quality: Option<f64>,
    lgwin: Option<f64>,
    max_output: Option<f64>,
    window_bits: Option<f64>,
    dictionary: v8::Local<'s, v8::Value>,
    strict_trailing: Option<f64>,
) -> Result<u32, NodeOpError> {
    let kind = ZlibStreamKind::parse(&kind).map_err(NodeOpError::from_core)?;
    let dictionary = read_opt_dictionary(scope, state, dictionary)?;
    let reject_trailing = match strict_trailing {
        None => false,
        Some(0.0) => false,
        Some(1.0) => true,
        Some(_) => {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                "strictTrailing must be 0 or 1",
            ));
        }
    };
    let opts = zlib_stream_opts(
        level,
        quality,
        lgwin,
        max_output,
        window_bits,
        dictionary,
        reject_trailing,
    )?;
    state
        .borrow_mut::<ZlibStreamTable>()
        .create(kind, opts)
        .map_err(NodeOpError::from_core)
}

#[op2]
#[buffer]
fn op_node_zlib_stream_write<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    handle: f64,
    data: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    let bytes = read_v8_bytes(
        scope,
        pristine_view_validators(state),
        data,
        "chunk must be a TypedArray or DataView",
    )?;
    state
        .borrow_mut::<ZlibStreamTable>()
        .write(id, &bytes)
        .map_err(NodeOpError::from_core)
}

#[op2]
#[buffer]
fn op_node_zlib_stream_finish(state: &mut OpState, handle: f64) -> Result<Vec<u8>, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    state
        .borrow_mut::<ZlibStreamTable>()
        .finish(id)
        .map_err(NodeOpError::from_core)
}

#[op2]
#[buffer]
fn op_node_zlib_stream_flush(
    state: &mut OpState,
    handle: f64,
    kind: f64,
) -> Result<Vec<u8>, NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    if !kind.is_finite() || kind.fract() != 0.0 || !(0.0..=5.0).contains(&kind) {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            "flush kind must be an integer in 0..=5",
        ));
    }
    state
        .borrow_mut::<ZlibStreamTable>()
        .flush_kind(id, kind as i32)
        .map_err(NodeOpError::from_core)
}

#[op2(fast)]
fn op_node_zlib_stream_destroy(state: &mut OpState, handle: f64) -> Result<(), NodeOpError> {
    let id = parse_nonneg_u32(handle, "handle")?;
    state.borrow_mut::<ZlibStreamTable>().destroy(id);
    Ok(())
}

// ---------------------------------------------------------------------------
// timers ops (Tokio-backed, V8 only)
// ---------------------------------------------------------------------------

#[op2(fast)]
fn op_node_timer_create(state: &mut OpState) -> Result<u32, NodeOpError> {
    state.borrow_mut::<NodeTimerTable>().create()
}

#[op2]
async fn op_node_timer_wait(state: Rc<RefCell<OpState>>, #[smi] id: u32, delay_ms: f64) -> bool {
    let (cancel, cancelled) = {
        let state = state.borrow();
        let Some(entry) = state.borrow::<NodeTimerTable>().entries.get(&id) else {
            return false;
        };
        (Arc::clone(&entry.cancel), Arc::clone(&entry.cancelled))
    };

    const TIMEOUT_MAX_MS: f64 = 2_147_483_647.0;
    let ms = if !delay_ms.is_finite() || delay_ms <= 0.0 {
        0u64
    } else if delay_ms >= TIMEOUT_MAX_MS {
        TIMEOUT_MAX_MS as u64
    } else {
        delay_ms as u64
    };

    let notified = cancel.notified();
    if cancelled.load(Ordering::Acquire) {
        return false;
    }

    tokio::select! {
        biased;
        () = notified => false,
        () = tokio::time::sleep(Duration::from_millis(ms)) => !cancelled.load(Ordering::Acquire),
    }
}

#[op2(fast)]
fn op_node_timer_cancel(state: &mut OpState, #[smi] id: u32) {
    state.borrow_mut::<NodeTimerTable>().cancel(id);
}

// ---------------------------------------------------------------------------
// util ops
// ---------------------------------------------------------------------------

#[op2(fast)]
fn op_node_util_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

/// Side-effect-free Promise brand check. Uses the V8 internal slot, so
/// `Object.create(Promise.prototype)` is rejected and `.then` is never read.
#[op2(fast)]
fn op_node_util_is_promise(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_promise()
}

/// Native handled-mark for `util.markPromiseAsHandled` (R3): calls V8's
/// internal `Promise::mark_as_handled`, which reads no `constructor`,
/// `then`, or `Symbol.species`, works on frozen promises, and never
/// mutates the promise object. Returns `false` for non-promises.
#[op2(fast)]
fn op_node_util_mark_promise_as_handled(value: v8::Local<'_, v8::Value>) -> bool {
    if !value.is_promise() {
        return false;
    }
    value.cast::<v8::Promise>().mark_as_handled();
    true
}

/// Species-free promise reaction attach for `util.callbackify` /
/// `debounce` / `throttle` adoption (R4). V8's
/// `Promise::then2` (`v8::Promise::Then(context, on_fulfilled,
/// on_rejected)`) goes straight to the internal `PerformPromiseThen`,
/// creating a base-%Promise% capability without reading the promise's
/// `constructor` or `Promise[Symbol.species]` - so a frozen
/// Promise-subclass instance under a throwing species getter is adopted
/// without being mutated. Only genuine promises (V8 internal slot) are
/// attached; anything else returns `false` so JS can fall back. The
/// derived promise is marked handled so a throwing callback cannot
/// surface as a spurious unhandled rejection.
#[op2(fast)]
fn op_node_util_attach_promise_reaction<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    on_fulfilled: v8::Local<'s, v8::Value>,
    on_rejected: v8::Local<'s, v8::Value>,
) -> bool {
    let Ok(promise) = v8::Local::<v8::Promise>::try_from(value) else {
        return false;
    };
    let Ok(on_fulfilled) = v8::Local::<v8::Function>::try_from(on_fulfilled) else {
        return false;
    };
    let Ok(on_rejected) = v8::Local::<v8::Function>::try_from(on_rejected) else {
        return false;
    };
    let Some(derived) = promise.then2(scope, on_fulfilled, on_rejected) else {
        return false;
    };
    derived.mark_as_handled();
    true
}

/// Like [`op_node_util_attach_promise_reaction`], but returns the derived
/// promise to JS WITHOUT marking it handled: the caller owns the derived
/// promise, so ignoring it emits exactly one `unhandledRejection` while
/// the original promise is marked handled by the attach itself. This is
/// the `performance.timerify` async path (Node v26 returns the derived
/// promise). Species-free via `Promise::then2`, like the op above.
#[op2]
fn op_node_util_attach_promise_reaction_derived<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
    on_fulfilled: v8::Local<'s, v8::Value>,
    on_rejected: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Value>> {
    let Ok(promise) = v8::Local::<v8::Promise>::try_from(value) else {
        return None;
    };
    let Ok(on_fulfilled) = v8::Local::<v8::Function>::try_from(on_fulfilled) else {
        return None;
    };
    let Ok(on_rejected) = v8::Local::<v8::Function>::try_from(on_rejected) else {
        return None;
    };
    let derived = promise.then2(scope, on_fulfilled, on_rejected)?;
    Some(derived.into())
}

/// Per-isolate OS `SIGINT` subscription state for
/// `util.setTraceSigInt` (R3/R4). The subscription callback (dispatcher
/// thread) only bumps an atomic counter; JS polls and drains it.
///
/// `vaeljs-core` has no `vael-os` feature (its `vaeljs-std` dependency
/// always enables the `os` module), so the subscription slot is gated
/// only by target: on `wasm32` there is no OS signal source and
/// `op_node_util_set_trace_sigint(true)` returns `false` (and
/// `op_node_util_trace_sigint_pending()` stays `0`).
struct UtilTraceSigIntState {
    pending: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(not(target_arch = "wasm32"))]
    subscription: Option<vaeljs_std::os::Subscription>,
}

impl Default for UtilTraceSigIntState {
    fn default() -> Self {
        Self {
            pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            #[cfg(not(target_arch = "wasm32"))]
            subscription: None,
        }
    }
}

#[op2(fast)]
fn op_node_util_set_trace_sigint(state: &mut OpState, enabled: bool) -> bool {
    // Workers must never install a process-wide OS signal subscription
    // (R4; Node throws `ERR_WORKER_UNSUPPORTED_OPERATION` in workers).
    if crate::runtime::is_worker() {
        return false;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = &*state;
        let _ = enabled;
        return false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let trace = state.borrow_mut::<UtilTraceSigIntState>();
        if enabled {
            if trace.subscription.is_none() {
                let pending = Arc::clone(&trace.pending);
                match vaeljs_std::os::subscribe_signal(
                    vaeljs_std::os::Signal::SigInt,
                    Arc::new(move |_sig| {
                        pending.fetch_add(1, Ordering::Release);
                    }),
                ) {
                    Ok(subscription) => trace.subscription = Some(subscription),
                    Err(_) => return false,
                }
            }
            true
        } else {
            trace.subscription = None;
            trace.pending.store(0, Ordering::Release);
            true
        }
    }
}

#[op2(fast)]
fn op_node_util_trace_sigint_pending(state: &OpState) -> u32 {
    state
        .borrow::<UtilTraceSigIntState>()
        .pending
        .swap(0, Ordering::AcqRel) as u32
}

/// Side-effect-free Map iterator brand check. Structural lookalikes are rejected.
#[op2(fast)]
fn op_node_util_is_map_iterator(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_map_iterator()
}

/// Side-effect-free Set iterator brand check. Structural lookalikes are rejected.
#[op2(fast)]
fn op_node_util_is_set_iterator(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_set_iterator()
}

/// Side-effect-free module-namespace brand check. A null-proto object with
/// `Symbol.toStringTag === "Module"` is not a module namespace.
#[op2(fast)]
fn op_node_util_is_module_namespace_object(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_module_namespace_object()
}

/// Side-effect-free async-function brand check (V8 internal slot). Prototype
/// rewiring and `Symbol.toStringTag` forgery cannot satisfy it (NUTIL-03).
#[op2(fast)]
fn op_node_util_is_async_function(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_async_function()
}

/// Side-effect-free generator-function brand check (V8 internal slot).
#[op2(fast)]
fn op_node_util_is_generator_function(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_generator_function()
}

/// Side-effect-free generator-object brand check (V8 internal slot).
#[op2(fast)]
fn op_node_util_is_generator_object(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_generator_object()
}

/// Side-effect-free arguments-object brand check (V8 internal slot).
#[op2(fast)]
fn op_node_util_is_arguments_object(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_arguments_object()
}

/// Side-effect-free native-error brand check (V8 internal slot).
#[op2(fast)]
fn op_node_util_is_native_error(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_native_error()
}

/// Reads a Proxy's internal target without firing any trap. Revoked
/// proxies (and non-proxies) yield `None`, which JS renders as
/// `<Revoked Proxy>`; neither trap is ever invoked by this op.
#[op2]
fn op_node_util_proxy_target<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Value>> {
    let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(value) else {
        return None;
    };
    if proxy.is_revoked() {
        return None;
    }
    Some(proxy.get_target(scope))
}

/// Reads a Proxy's internal handler without firing any trap.
#[op2]
fn op_node_util_proxy_handler<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Value>> {
    let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(value) else {
        return None;
    };
    if proxy.is_revoked() {
        return None;
    }
    Some(proxy.get_handler(scope))
}

/// Reads a genuine Promise's settled state without touching `.then`.
#[op2]
#[string]
fn op_node_util_promise_state(value: v8::Local<'_, v8::Value>) -> String {
    let Ok(promise) = v8::Local::<v8::Promise>::try_from(value) else {
        return "pending".to_owned();
    };
    match promise.state() {
        v8::PromiseState::Pending => "pending".to_owned(),
        v8::PromiseState::Fulfilled => "fulfilled".to_owned(),
        v8::PromiseState::Rejected => "rejected".to_owned(),
    }
}

/// Reads a genuine Promise's internal result (value or reason) without
/// attaching reactions, marking it handled, or reading `.then`.
#[op2]
fn op_node_util_promise_result<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Value>> {
    let Ok(promise) = v8::Local::<v8::Promise>::try_from(value) else {
        return None;
    };
    if promise.state() == v8::PromiseState::Pending {
        return None;
    }
    Some(promise.result(scope))
}

// ---------------------------------------------------------------------------
// Standard WHATWG fetch transport ops (allows private/loopback IPs)
// ---------------------------------------------------------------------------

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct WebFetchStartCleanup {
    shared: Arc<WebFetchShared>,
    request_id: u32,
    pending: Arc<PendingWebFetch>,
    completed: bool,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for WebFetchStartCleanup {
    fn drop(&mut self) {
        {
            let mut inner = self.shared.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.opens.remove(&self.request_id);
        }
        if !self.completed {
            self.pending.abort();
        }
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
struct StreamReadingGuard {
    stream: Arc<OpenWebFetchStream>,
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
impl Drop for StreamReadingGuard {
    fn drop(&mut self) {
        self.stream.reading.store(false, Ordering::Release);
    }
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
async fn acquire_active_fetch_job(
    shared: &Arc<WebFetchShared>,
    slot: Result<WebFetchActiveJobGuard, WebFetchQueuedJobGuard>,
    is_aborted: impl Fn() -> bool,
    notify: &Notify,
    deadline: Option<Instant>,
) -> Result<WebFetchActiveJobGuard, NodeOpError> {
    let queue_guard = match slot {
        Ok(active) => return Ok(active),
        Err(queue_guard) => queue_guard,
    };
    let permit_fut = shared.active_sem.clone().acquire_owned();
    tokio::pin!(permit_fut);
    let active_permit = loop {
        let notified = notify.notified();
        if is_aborted() {
            return Err(NodeOpError::type_err("Fetch request was aborted"));
        }
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                return Err(NodeOpError::type_err("Fetch request timed out"));
            }
            tokio::select! {
                biased;
                () = notified => {
                    if is_aborted() {
                        return Err(NodeOpError::type_err("Fetch request was aborted"));
                    }
                }
                () = tokio::time::sleep_until(dl.into()) => {
                    return Err(NodeOpError::type_err("Fetch request timed out"));
                }
                res = &mut permit_fut => {
                    break res.map_err(|_| NodeOpError::type_err("Fetch runtime is shut down"))?;
                }
            }
        } else {
            tokio::select! {
                biased;
                () = notified => {
                    if is_aborted() {
                        return Err(NodeOpError::type_err("Fetch request was aborted"));
                    }
                }
                res = &mut permit_fut => {
                    break res.map_err(|_| NodeOpError::type_err("Fetch runtime is shut down"))?;
                }
            }
        }
    };
    if is_aborted() {
        return Err(NodeOpError::type_err("Fetch request was aborted"));
    }
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Err(NodeOpError::type_err("Fetch request timed out"));
    }
    drop(queue_guard);
    shared.active_jobs.fetch_add(1, Ordering::AcqRel);
    Ok(WebFetchActiveJobGuard {
        shared: Arc::clone(shared),
        _permit: active_permit,
    })
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn string_pair_retained_bytes(pairs: &[(String, String)], vec_cap: usize) -> Option<usize> {
    let mut total = vec_cap.checked_mul(std::mem::size_of::<(String, String)>())?;
    for (k, v) in pairs {
        total = total.checked_add(k.capacity())?.checked_add(v.capacity())?;
    }
    Some(total)
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
fn shrink_chunk_to_fit(mut chunk: Vec<u8>) -> Vec<u8> {
    if chunk.capacity() > chunk.len() {
        chunk = chunk.into_boxed_slice().into_vec();
    }
    chunk
}

#[op2(fast)]
fn op_node_web_fetch_cancel(state: &mut OpState, #[smi] request_id: u32) {
    state.borrow::<WebFetchTable>().shared.cancel_id(request_id);
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[op2]
#[serde]
#[allow(clippy::too_many_arguments)]
async fn op_node_web_fetch_start(
    state: Rc<RefCell<OpState>>,
    #[string] url: String,
    #[string] method: String,
    #[serde] headers: Vec<(String, String)>,
    #[buffer] body: JsBuffer,
    has_body: bool,
    #[string] redirect: String,
    #[smi] request_id: u32,
) -> Result<WebFetchStartDto, NodeOpError> {
    let shared = Arc::clone(&state.borrow().borrow::<WebFetchTable>().shared);
    // Capture request deadline at JS op admission time rather than after worker
    // queue delays.
    let deadline = Instant::now() + shared.effective_timeout();
    let redirect_policy = match redirect.as_str() {
        "follow" => RedirectPolicy::Follow,
        "manual" => RedirectPolicy::Manual,
        "error" => RedirectPolicy::Error,
        _ => return Err(NodeOpError::type_err("Invalid redirect mode")),
    };
    if url.len() > vaeljs_node_core::url::MAX_URL_BYTES {
        return Err(NodeOpError::type_err("URL exceeds maximum length"));
    }
    if headers.len() > MAX_REQUEST_HEADERS {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("too many request headers (limit {MAX_REQUEST_HEADERS})"),
        ));
    }
    let header_bytes: usize = headers
        .iter()
        .try_fold(0usize, |acc, (k, v)| {
            acc.checked_add(k.len())?.checked_add(v.len())
        })
        .ok_or_else(|| {
            NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "request headers too large")
        })?;
    if header_bytes > MAX_REQUEST_HEADER_BYTES {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("request headers exceed maximum byte limit ({MAX_REQUEST_HEADER_BYTES})"),
        ));
    }
    let body_len = if has_body { body.len() } else { 0 };
    if body_len > MAX_REQUEST_BODY_BYTES {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            format!("request body exceeds maximum size of {MAX_REQUEST_BODY_BYTES} bytes"),
        ));
    }
    let header_retained =
        string_pair_retained_bytes(&headers, headers.capacity()).ok_or_else(|| {
            NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "request headers too large")
        })?;
    let req_bytes = url
        .capacity()
        .checked_add(method.capacity())
        .and_then(|n| n.checked_add(header_retained))
        .and_then(|n| n.checked_add(body_len))
        .ok_or_else(|| NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "request size overflow"))?;

    shared.reap_expired_streams();
    // Reserve request bytes BEFORE allocating/copying payload into Rust.
    let req_reservation = shared.byte_budget.reserve(req_bytes)?;
    let copied_body = if has_body {
        let mut buf = Vec::new();
        buf.try_reserve_exact(body_len).map_err(|_| {
            NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "request body allocation failed")
        })?;
        buf.extend_from_slice(body.as_ref());
        Some(buf)
    } else {
        None
    };

    let slot = shared.acquire_active_or_queued()?;
    let pending = Arc::new(PendingWebFetch {
        cancel: FetchCancelToken::new(),
        payload: Mutex::new(Some(QueuedWebFetchPayload {
            url,
            method,
            headers,
            body: copied_body,
            redirect: redirect_policy,
            _reservation: req_reservation,
        })),
        aborted: AtomicBool::new(false),
        notify: Notify::new(),
    });
    {
        let mut inner = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.closed {
            return Err(NodeOpError::type_err("runtime is shutting down"));
        }
        if inner.streams.len() >= MAX_OPEN_WEB_FETCH_STREAMS {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                format!("too many open fetch streams (limit {MAX_OPEN_WEB_FETCH_STREAMS})"),
            ));
        }
        if inner.opens.contains_key(&request_id) || inner.streams.contains_key(&request_id) {
            return Err(NodeOpError::range_err(
                Some("ERR_OUT_OF_RANGE"),
                "duplicate fetch request id",
            ));
        }
        inner.opens.insert(request_id, Arc::clone(&pending));
    }

    let mut cleanup = WebFetchStartCleanup {
        shared: Arc::clone(&shared),
        request_id,
        pending: Arc::clone(&pending),
        completed: false,
    };

    let active_guard = acquire_active_fetch_job(
        &shared,
        slot,
        || pending.aborted.load(Ordering::Acquire) || pending.cancel.is_cancelled(),
        &pending.notify,
        Some(deadline),
    )
    .await?;

    let Some(payload) = pending
        .payload
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return Err(NodeOpError::type_err("Fetch request was aborted"));
    };
    let cancel_token = pending.cancel.clone();
    let shared_worker = Arc::clone(&shared);
    let mut join = tokio::task::spawn_blocking(move || {
        // Hold active job permit until network open finishes and unwinds.
        let _active_guard = active_guard;
        let QueuedWebFetchPayload {
            url,
            method,
            headers,
            body,
            redirect,
            _reservation,
        } = payload;
        let fetch_body = match body {
            Some(bytes) => FetchBody::Bytes(bytes),
            None => FetchBody::None,
        };
        let opts = FetchOptions {
            method,
            headers,
            body: fetch_body,
            max_redirects: 20,
            max_response_bytes: MAX_WEB_FETCH_NATIVE_BYTES,
            allow_private_ips: true,
            redirect,
            ..Default::default()
        };
        let memory_budget = Arc::clone(&shared_worker.byte_budget) as Arc<dyn FetchMemoryBudget>;
        let res = fetch_stream_open_with_budget(
            &url,
            &opts,
            deadline,
            &cancel_token,
            Some(memory_budget),
        );
        drop(opts);
        drop(_reservation);
        let mut resp = match res {
            Ok(resp) => resp,
            Err(FetchError::Cancelled) => {
                return Err(NodeOpError::type_err("Fetch request was aborted"));
            }
            Err(err) => return Err(NodeOpError::type_err(err.to_string())),
        };
        resp.status_text.shrink_to_fit();
        resp.url.shrink_to_fit();
        resp.headers.shrink_to_fit();
        for (k, v) in &mut resp.headers {
            k.shrink_to_fit();
            v.shrink_to_fit();
        }
        let hdr_bytes = string_pair_retained_bytes(&resp.headers, resp.headers.capacity())
            .and_then(|n| n.checked_add(resp.status_text.capacity()))
            .and_then(|n| n.checked_add(resp.url.capacity()))
            .unwrap_or(usize::MAX);
        // Reserve response header bytes INSIDE the worker before returning Ok so
        // oversized headers are dropped immediately on denial.
        match shared_worker.byte_budget.reserve(hdr_bytes) {
            Ok(hdr_res) => Ok((resp, hdr_res)),
            Err(err) => {
                drop(resp);
                Err(err)
            }
        }
    });

    let (stream_resp, _hdr_res) = loop {
        let notified = pending.notify.notified();
        if pending.aborted.load(Ordering::Acquire) {
            return Err(NodeOpError::type_err("Fetch request was aborted"));
        }
        tokio::select! {
            biased;
            () = notified => {
                if pending.aborted.load(Ordering::Acquire) {
                    return Err(NodeOpError::type_err("Fetch request was aborted"));
                }
            }
            res = &mut join => break match res {
                Ok(Ok(item)) => item,
                Ok(Err(err)) => return Err(err),
                Err(err) => return Err(NodeOpError::new("Error", Some("EIO"), format!("fetch task failed: {err}"))),
            },
        }
    };

    if pending.aborted.load(Ordering::Acquire) || pending.cancel.is_cancelled() {
        drop(stream_resp);
        return Err(NodeOpError::type_err("Fetch request was aborted"));
    }

    let (body_id, empty_body) = if let Some(reader) = stream_resp.body {
        if reader.is_eof() {
            // Immediate EOF (e.g. Content-Length: 0): drop reader now so zero
            // open stream slots or reaper timers are held.
            drop(reader);
            (None, true)
        } else {
            let stream_entry = Arc::new(OpenWebFetchStream {
                cancel: pending.cancel.clone(),
                deadline,
                reader: Mutex::new(Some(reader)),
                aborted: AtomicBool::new(false),
                reading: AtomicBool::new(false),
                read_notify: Notify::new(),
                reaper_abort: Mutex::new(None),
            });
            let (expired, insert_res) = {
                let mut inner = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
                let expired = WebFetchShared::reap_expired_locked(&mut inner, Instant::now());
                let insert_res = if inner.closed || pending.aborted.load(Ordering::Acquire) {
                    Err(NodeOpError::type_err("Fetch request was aborted"))
                } else if inner.streams.len() >= MAX_OPEN_WEB_FETCH_STREAMS {
                    Err(NodeOpError::range_err(
                        Some("ERR_OUT_OF_RANGE"),
                        format!("too many open fetch streams (limit {MAX_OPEN_WEB_FETCH_STREAMS})"),
                    ))
                } else {
                    inner.opens.remove(&request_id);
                    inner.streams.insert(request_id, Arc::clone(&stream_entry));
                    let shared_reaper = Arc::clone(&shared);
                    let stream_reaper = Arc::clone(&stream_entry);
                    let reaper_handle = tokio::spawn(async move {
                        tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                        let removed = {
                            let mut inner = shared_reaper
                                .inner
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let is_same = inner
                                .streams
                                .get(&request_id)
                                .is_some_and(|entry| Arc::ptr_eq(entry, &stream_reaper));
                            if is_same {
                                inner.streams.remove(&request_id)
                            } else {
                                None
                            }
                        };
                        if let Some(expired) = removed {
                            expired.abort();
                        }
                    })
                    .abort_handle();
                    *stream_entry
                        .reaper_abort
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(reaper_handle);
                    Ok(())
                };
                (expired, insert_res)
            };
            for s in expired {
                s.abort();
            }
            insert_res?;
            (Some(request_id), false)
        }
    } else {
        (None, false)
    };

    cleanup.completed = true;
    Ok(WebFetchStartDto {
        status: stream_resp.status,
        status_text: stream_resp.status_text,
        url: stream_resp.url,
        redirected: stream_resp.redirected,
        headers: stream_resp.headers,
        body_id,
        empty_body,
    })
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
enum WorkerWebFetchReadErr {
    Fetch(FetchError),
    Op(NodeOpError),
}

#[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
#[op2]
#[serde]
async fn op_node_web_fetch_read(
    state: Rc<RefCell<OpState>>,
    #[smi] body_id: u32,
) -> Result<WebFetchReadDto, NodeOpError> {
    let shared = Arc::clone(&state.borrow().borrow::<WebFetchTable>().shared);
    shared.reap_expired_streams();
    let stream = {
        let inner = shared.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.streams.get(&body_id).cloned()
    }
    .ok_or_else(|| NodeOpError::type_err("Fetch request was aborted"))?;

    if stream.aborted.load(Ordering::Acquire) || stream.cancel.is_cancelled() {
        return Err(NodeOpError::type_err("Fetch request was aborted"));
    }
    if stream.reading.swap(true, Ordering::AcqRel) {
        return Err(NodeOpError::type_err(
            "fetch body stream read already in progress",
        ));
    }
    let _reading_guard = StreamReadingGuard {
        stream: Arc::clone(&stream),
    };

    let slot = shared.acquire_active_or_queued()?;
    let active_guard = acquire_active_fetch_job(
        &shared,
        slot,
        || stream.aborted.load(Ordering::Acquire) || stream.cancel.is_cancelled(),
        &stream.read_notify,
        None,
    )
    .await?;

    let stream_worker = Arc::clone(&stream);
    let shared_worker = Arc::clone(&shared);
    let mut join = tokio::task::spawn_blocking(move || {
        let _active_guard = active_guard;
        let mut guard = stream_worker
            .reader
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(reader) = guard.as_mut() else {
            return Err(WorkerWebFetchReadErr::Fetch(FetchError::Cancelled));
        };
        let res = reader.read_chunk(WEB_FETCH_CHUNK_BYTES);
        match &res {
            Ok((_, true)) | Err(_) => {
                *guard = None;
            }
            Ok((_, false)) => {}
        }
        drop(guard);
        match res {
            Ok((chunk, eof)) => {
                let chunk = shrink_chunk_to_fit(chunk);
                let cap = chunk.capacity();
                let resv = if cap > 0 {
                    match shared_worker.byte_budget.reserve(cap) {
                        Ok(resv) => Some(resv),
                        Err(err) => {
                            drop(chunk);
                            return Err(WorkerWebFetchReadErr::Op(err));
                        }
                    }
                } else {
                    None
                };
                Ok((chunk, eof, resv))
            }
            Err(err) => Err(WorkerWebFetchReadErr::Fetch(err)),
        }
    });

    let (chunk, eof, _chunk_res) = loop {
        let notified = stream.read_notify.notified();
        if stream.aborted.load(Ordering::Acquire) {
            return Err(NodeOpError::type_err("Fetch request was aborted"));
        }
        tokio::select! {
            biased;
            () = notified => {
                if stream.aborted.load(Ordering::Acquire) {
                    return Err(NodeOpError::type_err("Fetch request was aborted"));
                }
            }
            res = &mut join => break match res {
                Ok(Ok(item)) => item,
                Ok(Err(WorkerWebFetchReadErr::Fetch(FetchError::Cancelled))) => {
                    if let Some(removed) = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).streams.remove(&body_id) {
                        removed.abort();
                    }
                    return Err(NodeOpError::type_err("Fetch request was aborted"));
                }
                Ok(Err(WorkerWebFetchReadErr::Fetch(err))) => {
                    if let Some(removed) = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).streams.remove(&body_id) {
                        removed.abort();
                    }
                    return Err(NodeOpError::type_err(err.to_string()));
                }
                Ok(Err(WorkerWebFetchReadErr::Op(err))) => {
                    if let Some(removed) = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).streams.remove(&body_id) {
                        removed.abort();
                    }
                    return Err(err);
                }
                Err(err) => {
                    if let Some(removed) = shared.inner.lock().unwrap_or_else(|e| e.into_inner()).streams.remove(&body_id) {
                        removed.abort();
                    }
                    return Err(NodeOpError::new("Error", Some("EIO"), format!("fetch read task failed: {err}")));
                }
            },
        }
    };

    if stream.aborted.load(Ordering::Acquire) || stream.cancel.is_cancelled() {
        if let Some(removed) = shared
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .streams
            .remove(&body_id)
        {
            removed.abort();
        }
        return Err(NodeOpError::type_err("Fetch request was aborted"));
    }

    if eof
        && let Some(removed) = shared
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .streams
            .remove(&body_id)
    {
        removed.disarm_reaper();
    }

    let chunk = if chunk.is_empty() {
        None
    } else {
        Some(deno_core::ToJsBuffer::from(chunk))
    };
    Ok(WebFetchReadDto { chunk, done: eof })
}

#[cfg(not(all(feature = "vael-fetch", not(target_arch = "wasm32"))))]
#[allow(clippy::unused_async)]
#[op2]
#[serde]
#[allow(clippy::too_many_arguments)]
async fn op_node_web_fetch_start(
    _state: Rc<RefCell<OpState>>,
    #[string] _url: String,
    #[string] _method: String,
    #[serde] _headers: Vec<(String, String)>,
    #[buffer] _body: JsBuffer,
    _has_body: bool,
    #[string] _redirect: String,
    #[smi] _request_id: u32,
) -> Result<WebFetchStartDto, NodeOpError> {
    Err(NodeOpError::type_err(
        "fetch is not available in this build",
    ))
}

#[cfg(not(all(feature = "vael-fetch", not(target_arch = "wasm32"))))]
#[allow(clippy::unused_async)]
#[op2]
#[serde]
async fn op_node_web_fetch_read(
    _state: Rc<RefCell<OpState>>,
    #[smi] _body_id: u32,
) -> Result<WebFetchReadDto, NodeOpError> {
    Err(NodeOpError::type_err(
        "fetch is not available in this build",
    ))
}

/// Per-isolate single-executable application asset set.
#[derive(Clone, Default)]
pub(crate) struct SeaRuntimeState {
    assets: Option<Arc<SeaAssets>>,
}

impl SeaRuntimeState {
    pub(crate) fn new(assets: Option<Arc<SeaAssets>>) -> Self {
        Self { assets }
    }
}

#[op2(fast)]
fn op_node_sea_is_sea(state: &OpState) -> bool {
    state
        .try_borrow::<SeaRuntimeState>()
        .is_some_and(|state| state.assets.is_some())
}

#[op2]
#[serde]
fn op_node_sea_get_asset_keys(state: &OpState) -> Vec<String> {
    state
        .try_borrow::<SeaRuntimeState>()
        .and_then(|state| {
            state
                .assets
                .as_ref()
                .map(|assets| assets.keys().map(str::to_owned).collect())
        })
        .unwrap_or_default()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeaRawAssetDto {
    found: bool,
    byte_length: Option<usize>,
    bytes: Option<ToJsBuffer>,
}

#[op2]
#[serde]
fn op_node_sea_get_raw_asset(state: &OpState, #[string] key: &str) -> SeaRawAssetDto {
    let asset = state.try_borrow::<SeaRuntimeState>().and_then(|state| {
        state
            .assets
            .as_ref()
            .and_then(|assets| assets.get(key).map(|bytes| (bytes.len(), bytes.to_vec())))
    });
    match asset {
        Some((len, bytes)) => SeaRawAssetDto {
            found: true,
            byte_length: Some(len),
            bytes: Some(ToJsBuffer::from(bytes)),
        },
        None => SeaRawAssetDto {
            found: false,
            byte_length: None,
            bytes: None,
        },
    }
}

/// Returns the asset length without copying any bytes, so the JS layer can
/// enforce the 64 MiB decode/Blob bound before allocating a copy.
#[op2]
#[serde]
fn op_node_sea_asset_length(state: &OpState, #[string] key: &str) -> Option<usize> {
    state.try_borrow::<SeaRuntimeState>().and_then(|state| {
        state
            .assets
            .as_ref()
            .and_then(|assets| assets.byte_len(key))
    })
}

#[op2(reentrant)]
fn op_node_load_lazy_group<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    #[string] group: &str,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    let Some(src) = vaeljs_node_core::lazy_node_group_source(group, true) else {
        return Err(NodeOpError::type_err(format!(
            "unknown or unsupported node module group: {group}"
        )));
    };
    crate::builtins::eval_static_v8(scope, src, group)
        .map_err(|msg| NodeOpError::new("Error", None, msg))
}

#[cfg(not(target_arch = "wasm32"))]
#[op2(reentrant)]
fn op_node_load_worker_host<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> Result<v8::Local<'s, v8::Value>, NodeOpError> {
    crate::builtins::eval_static_v8(
        scope,
        crate::worker_threads::HOST_INSTALLER_SOURCE,
        "worker_threads host",
    )
    .map_err(|msg| NodeOpError::new("Error", None, msg))
}

#[op2(fast)]
fn op_node_test_managed(state: &OpState) -> bool {
    state
        .borrow::<Rc<RefCell<ProcessExitState>>>()
        .borrow()
        .node_test_managed
}

#[op2(fast)]
fn op_node_test_on_entry_done(
    scope: &mut v8::PinScope<'_, '_>,
    state: &OpState,
    done: v8::Local<v8::Function>,
) -> bool {
    let mut exit = state.borrow::<Rc<RefCell<ProcessExitState>>>().borrow_mut();
    if !exit.node_test_entry_active {
        return false;
    }
    exit.node_test_entry_done = Some(v8::Global::new(scope, done));
    true
}

deno_core::extension!(
    vaeljs_node_compat,
    ops = [
        op_node_load_lazy_group,
        op_node_sea_is_sea,
        op_node_sea_get_asset_keys,
        op_node_sea_get_raw_asset,
        op_node_sea_asset_length,
        op_node_test_managed,
        op_node_test_on_entry_done,
        op_node_v8_heap,
        op_node_vm_check,
        op_node_vm_run,
        op_node_vm_compile_function,
        op_node_vm_call,
        op_node_v8_spaces,
        op_node_v8_code,
        op_node_v8_clone,
        op_node_v8_reader,
        op_node_v8_writer,
        #[cfg(not(target_arch = "wasm32"))]
        op_node_load_worker_host,
        op_node_path_info,
        op_node_path_join,
        op_node_path_resolve,
        op_node_path_normalize,
        op_node_path_relative,
        op_node_path_dirname,
        op_node_path_basename,
        op_node_path_extname,
        op_node_path_parse,
        op_node_path_format,
        op_node_path_is_absolute,
        op_node_path_matches_glob,
        op_node_path_to_namespaced_path,
        op_node_os_info,
        op_node_os_homedir,
        op_node_os_tmpdir,
        op_node_os_hostname,
        op_node_os_available_parallelism,
        op_node_os_release,
        op_node_os_dev_null,
        op_node_os_user_info,
        op_node_os_network_interfaces,
        op_node_os_cpus,
        op_node_os_totalmem,
        op_node_os_freemem,
        op_node_os_available_memory,
        op_node_os_uptime,
        op_node_os_loadavg,
        op_node_os_version,
        op_node_os_get_priority,
        op_node_os_set_priority,
        op_node_process_info,
        op_node_process_exec_path,
        op_node_process_write_stdout,
        op_node_process_write_stderr,
        op_node_process_cwd,
        op_node_process_chdir,
        op_node_process_env_get,
        op_node_process_env_get_one,
        op_node_process_env_gate,
        op_node_process_env_list_gate,
        op_node_process_env_set,
        op_node_process_env_delete,
        op_node_process_env_entries,
        op_node_process_hrtime_nanos,
        op_node_process_hrtime_millis,
        op_node_process_event_loop_idle_millis,
        op_node_process_epoch_millis,
        op_node_process_getuid,
        op_node_process_geteuid,
        op_node_process_getgid,
        op_node_process_getegid,
        op_node_process_getgroups,
        op_node_process_get_exit_code,
        op_node_process_set_exit_code,
        op_node_process_exit,
        op_node_process_hrtime_parts,
        op_node_process_env_version,
        op_node_process_ppid,
        op_node_process_umask,
        op_node_process_kill,
        op_node_process_setuid,
        op_node_process_setuid_by_name,
        op_node_process_seteuid,
        op_node_process_setgid,
        op_node_process_setgid_by_name,
        op_node_process_setegid,
        op_node_process_setgroups,
        op_node_process_initgroups,
        op_node_process_resource_usage,
        op_node_process_rss,
        op_node_process_abort,
        op_node_process_thread_cpu_usage,
        op_node_process_constrained_memory,
        op_node_process_dispatch_unhandled,
        op_node_process_read_stdin,
        op_node_process_write_stdout_string,
        op_node_process_write_stderr_string,
        op_node_process_register_lifecycle,
        op_node_process_signal_subscribe,
        op_node_process_signal_unsubscribe,
        op_node_reject_sab,
        op_node_buffer_encode,
        op_node_buffer_encode_utf16,
        op_node_buffer_compare,
        op_node_buffer_decode,
        op_node_buffer_decode_base64_bounded,
        op_node_buffer_byte_length,
        op_node_buffer_is_utf8,
        op_node_buffer_is_ascii,
        op_node_url_file_to_path,
        op_node_url_file_to_path_buffer,
        op_node_url_path_to_file,
        op_node_url_domain_to_ascii,
        op_node_url_domain_to_unicode,
        op_node_fs_read_file_sync,
        op_node_fs_permission_gate,
        op_node_fs_permission_gate_fd,
        op_node_fs_write_file_sync,
        op_node_fs_exists_sync,
        op_node_fs_stat_sync,
        op_node_fs_readdir_sync,
        op_node_fs_readdir_recursive_sync,
        op_node_fs_utimes_sync,
        op_node_fs_mkdir_sync,
        op_node_fs_rm_sync,
        op_node_fs_unlink_sync,
        op_node_fs_rename_sync,
        op_node_fs_copy_file_sync,
        op_node_fs_realpath_sync,
        op_node_fs_mkdtemp_sync,
        op_node_fs_mkstemp_sync,
        op_node_fs_open_constants,
        op_node_fs_open_sync,
        op_node_fs_read_sync,
        op_node_fs_write_sync,
        op_node_fs_close_sync,
        op_node_fs_fstat_sync,
        op_node_fs_fsync_sync,
        op_node_fs_ftruncate_sync,
        op_node_fs_truncate_sync,
        op_node_fs_access_sync,
        op_node_fs_symlink_sync,
        op_node_fs_readlink_sync,
        op_node_fs_chmod_sync,
        op_node_fs_cp_sync,
        op_node_fs_link_sync,
        op_node_fs_chown_sync,
        op_node_fs_lchown_sync,
        op_node_fs_lchmod_sync,
        op_node_fs_lutimes_sync,
        op_node_fs_statfs_sync,
        op_node_fs_fdatasync_sync,
        op_node_fs_fchmod_sync,
        op_node_fs_fchown_sync,
        op_node_fs_futimes_sync,
        op_node_fs_read_file_async,
        op_node_fs_write_file_async,
        op_node_fs_stat_async,
        op_node_fs_readdir_async,
        op_node_fs_readdir_recursive_async,
        op_node_fs_utimes_async,
        op_node_fs_mkdir_async,
        op_node_fs_rm_async,
        op_node_fs_unlink_async,
        op_node_fs_rename_async,
        op_node_fs_copy_file_async,
        op_node_fs_realpath_async,
        op_node_fs_mkdtemp_async,
        op_node_fs_mkstemp_async,
        op_node_fs_open_async,
        op_node_fs_read_async,
        op_node_fs_read_target_len,
        op_node_fs_read_store,
        op_node_fs_write_async,
        op_node_fs_close_async,
        op_node_fs_fstat_async,
        op_node_fs_fsync_async,
        op_node_fs_fdatasync_async,
        op_node_fs_ftruncate_async,
        op_node_fs_fchmod_async,
        op_node_fs_truncate_async,
        op_node_fs_access_async,
        op_node_fs_symlink_async,
        op_node_fs_readlink_async,
        op_node_fs_chmod_async,
        op_node_fs_cp_async,
        op_node_fs_link_async,
        op_node_fs_chown_async,
        op_node_fs_lchown_async,
        op_node_fs_lchmod_async,
        op_node_fs_lutimes_async,
        op_node_fs_statfs_async,
        op_node_fs_fchown_async,
        op_node_fs_futimes_async,
        op_node_fs_watch_create,
        op_node_fs_watch_poll,
        op_node_fs_watch_close,
        op_node_child_spawn_sync,
        op_node_child_exec_file_async,
        op_node_child_spawn,
        op_node_child_read,
        op_node_child_stdin_write,
        op_node_child_stdin_close,
        op_node_child_wait,
        op_node_child_kill,
        op_node_child_release,
        op_node_child_set_unref,
        op_node_crypto_random_bytes,
        op_node_crypto_random_bytes_async,
        op_node_crypto_asymmetric,
        op_node_crypto_asymmetric_async,
        op_node_crypto_random_uuid,
        op_node_crypto_random_int,
        op_node_crypto_hash_create,
        op_node_crypto_hmac_create,
        op_node_crypto_hash_update,
        op_node_crypto_hash_digest,
        op_node_crypto_hash_close,
        op_node_crypto_hash_clone,
        op_node_crypto_pbkdf2_sync,
        op_node_crypto_pbkdf2_async,
        op_node_crypto_timing_safe_equal,
        op_node_crypto_scrypt_sync,
        op_node_crypto_scrypt_async,
        op_node_crypto_hkdf_sync,
        op_node_crypto_hkdf_async,
        op_node_crypto_cipher_create,
        op_node_crypto_cipher_update,
        op_node_crypto_cipher_final,
        op_node_crypto_cipher_set_padding,
        op_node_crypto_cipher_set_aad,
        op_node_crypto_cipher_set_plaintext_length,
        op_node_crypto_cipher_set_tag,
        op_node_crypto_cipher_auth_tag,
        op_node_crypto_cipher_close,
        op_node_zlib_gzip_sync,
        op_node_zlib_gunzip_sync,
        op_node_zlib_deflate_sync,
        op_node_zlib_inflate_sync,
        op_node_zlib_deflate_raw_sync,
        op_node_zlib_inflate_raw_sync,
        op_node_zlib_unzip_sync,
        op_node_zlib_crc32,
        op_node_zlib_gzip_async,
        op_node_zlib_gunzip_async,
        op_node_zlib_deflate_async,
        op_node_zlib_inflate_async,
        op_node_zlib_deflate_raw_async,
        op_node_zlib_inflate_raw_async,
        op_node_zlib_unzip_async,
        op_node_zlib_brotli_compress_sync,
        op_node_zlib_brotli_decompress_sync,
        op_node_zlib_brotli_compress_async,
        op_node_zlib_brotli_decompress_async,
        op_node_zlib_zstd_compress_sync,
        op_node_zlib_zstd_decompress_sync,
        op_node_zlib_zstd_compress_async,
        op_node_zlib_zstd_decompress_async,
        op_node_zlib_stream_create,
        op_node_zlib_stream_write,
        op_node_zlib_stream_finish,
        op_node_zlib_stream_flush,
        op_node_zlib_stream_destroy,
        op_node_timer_create,
        op_node_timer_wait,
        op_node_timer_cancel,
        op_node_util_is_proxy,
        op_node_util_is_promise,
        op_node_util_mark_promise_as_handled,
        op_node_util_attach_promise_reaction,
        op_node_util_attach_promise_reaction_derived,
        op_node_util_set_trace_sigint,
        op_node_util_trace_sigint_pending,
        op_node_util_is_map_iterator,
        op_node_util_is_set_iterator,
        op_node_util_is_module_namespace_object,
        op_node_util_is_async_function,
        op_node_util_is_generator_function,
        op_node_util_is_generator_object,
        op_node_util_is_arguments_object,
        op_node_util_is_native_error,
        op_node_util_proxy_target,
        op_node_util_proxy_handler,
        op_node_util_promise_state,
        op_node_util_promise_result,
        op_node_web_fetch_start,
        op_node_web_fetch_read,
        op_node_web_fetch_cancel,
        op_node_tty_isatty,
        op_node_tty_window_size,
        op_node_tty_set_raw_mode,
        op_node_tty_restore_all_raw_modes,
        op_node_tty_read,
        op_node_tty_write,
        op_node_dgram_create,
        op_node_dgram_close,
        op_node_dgram_ip_family,
        op_node_dgram_lookup,
        op_node_dgram_bind,
        op_node_dgram_address,
        op_node_dgram_connect,
        op_node_dgram_disconnect,
        op_node_dgram_option,
        op_node_dgram_membership,
        op_node_dgram_source_specific_membership,
        op_node_dgram_send,
        op_node_dgram_try_send,
        op_node_dgram_recv,
        op_node_net_is_ip,
        op_node_net_ip_in_subnet,
        op_node_net_ip_in_range,
        op_node_net_tcp_connect,
        op_node_net_unix_connect,
        op_node_net_socket_read,
        op_node_net_socket_write,
        op_node_net_socket_end,
        op_node_net_socket_destroy,
        op_node_net_socket_reset,
        op_node_net_socket_set_nodelay,
        op_node_net_socket_set_keepalive,
        op_node_net_socket_address,
        op_node_net_tcp_listen,
        op_node_net_unix_listen,
        op_node_net_server_accept,
        op_node_net_server_close,
        op_node_net_server_address,
        op_node_tls_root_certificates,
        op_node_tls_connect,
        op_node_tls_upgrade,
        op_node_tls_listen,
        op_node_tls_accept,
        op_node_tls_read,
        op_node_tls_write,
        op_node_tls_end,
        op_node_tls_close,
        op_node_tls_server_close,
        op_node_tls_get_alpn_protocol,
        op_node_tls_get_authorized,
        op_node_tls_get_protocol,
        op_node_tls_socket_address,
        op_node_tls_server_address,
        op_node_tls_get_peer_certificate,
        op_node_tls_get_peer_certificate_chain,
        op_node_tls_get_cipher,
        op_node_tls_get_session,
        op_node_tls_is_session_reused,
        op_node_tls_get_servername,
        op_node_tls_get_ephemeral_key_info,
        op_node_tls_get_own_certificate,
        op_node_tls_parse_certificate,
        op_node_tls_validate_secure_context,
        op_node_dns_lookup,
        op_node_dns_lookup_service,
        op_node_dns_get_servers,
        op_node_dns_udp_query,
        op_node_dns_cancel_query,
        crate::npm_cjs::op_npm_cjs_resolve,
        crate::npm_cjs::op_npm_cjs_load,
        crate::npm_cjs::op_npm_cjs_can_create_require,
        crate::npm_cjs::op_npm_cjs_allow_facade,
        crate::npm_cjs::op_npm_cjs_prepare_require_esm,
        crate::npm_cjs::op_npm_cjs_finish_require_esm,
        crate::npm_cjs::op_npm_cjs_eval_function,
        crate::npm_cjs::op_npm_cjs_evict_authorized,
        crate::npm_cjs::op_npm_cjs_is_trusted_local_caller,
        op_node_module_strip_types,
    ],
    options = { allow_native: bool },
    state = |state, options| {
        state.put(NativeAddonsAllowed(options.allow_native));
        state.put(NodeFdTable::default());
        state.put(PendingFsOpens::default());
        state.put(PendingFsReads::default());
        state.put(NodeCipherTable::default());
        state.put(AsymmetricBudget::default());
        state.put(Arc::new(CryptoAsyncBudget::default()));
        state.put(Arc::new(ZlibAsyncBudget::default()));
        state.put(DigestHandleCount(0));
        state.put(NodeTimerTable::default());
        state.put(UtilTraceSigIntState::default());
        state.put(WebFetchTable::default());
        state.put(NodeWatcherTable::default());
        state.put(NodeNetState::default());
        state.put(NodeDgramState::default());
        state.put(crate::node_child_spawn::NodeChildTable::default());
        state.put(ZlibStreamTable::default());
    },
    docs = "Private host ops for Node.js compatibility modules (`node:*`)."
);

#[cfg(feature = "npm")]
deno_core::extension!(
    vaeljs_node_npm_fs,
    ops = [
        op_node_fs_is_npm_path,
        op_node_fs_npm_read,
        op_node_fs_npm_read_async,
        op_node_fs_npm_stat,
        op_node_fs_npm_readdir,
    ],
    state = |state| state.put(NpmReadBudget::default()),
    docs = "Private host ops for the read-only npm mount in node:fs."
);

// Native `node:ffi` host ops.
//
// This is a separate extension so `--no-default-features --features
// node-compat` (without `node-ffi`) keeps a stable op set: the
// `deno_core::extension!` macro cannot mix feature-gated ops with the main
// `vaeljs_node_compat` list without an `E0308` signature mismatch.
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
deno_core::extension!(
    vaeljs_node_ffi,
    ops = [
        op_node_ffi_suffix,
        op_node_ffi_check_access,
        op_node_ffi_open,
        op_node_ffi_close,
        op_node_ffi_symbol,
        op_node_ffi_call,
        op_node_ffi_read,
        op_node_ffi_write,
        op_node_ffi_export_bytes,
        op_node_ffi_to_string,
        op_node_ffi_to_array_buffer,
        op_node_ffi_get_raw_pointer,
        op_node_ffi_register_callback,
        op_node_ffi_unregister_callback,
        op_node_ffi_callback_check,
        op_node_ffi_callback_ref,
        op_node_ffi_callback_unref,
    ],
    docs = "Private host ops for native FFI behind node:ffi."
);

const PATH_EXPORTS: &[FastStaticString] = &[
    ascii_str!("sep"),
    ascii_str!("delimiter"),
    ascii_str!("join"),
    ascii_str!("resolve"),
    ascii_str!("normalize"),
    ascii_str!("relative"),
    ascii_str!("dirname"),
    ascii_str!("basename"),
    ascii_str!("extname"),
    ascii_str!("parse"),
    ascii_str!("format"),
    ascii_str!("isAbsolute"),
    ascii_str!("matchesGlob"),
    ascii_str!("toNamespacedPath"),
    ascii_str!("_makeLong"),
    ascii_str!("posix"),
    ascii_str!("win32"),
];

const OS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("platform"),
    ascii_str!("arch"),
    ascii_str!("EOL"),
    ascii_str!("homedir"),
    ascii_str!("tmpdir"),
    ascii_str!("hostname"),
    ascii_str!("cpus"),
    ascii_str!("endianness"),
    ascii_str!("type"),
    ascii_str!("machine"),
    ascii_str!("availableParallelism"),
    ascii_str!("release"),
    ascii_str!("devNull"),
    ascii_str!("constants"),
    ascii_str!("userInfo"),
    ascii_str!("networkInterfaces"),
    ascii_str!("totalmem"),
    ascii_str!("freemem"),
    ascii_str!("uptime"),
    ascii_str!("loadavg"),
    ascii_str!("version"),
    ascii_str!("getPriority"),
    ascii_str!("setPriority"),
];

const PROCESS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("argv"),
    ascii_str!("cwd"),
    ascii_str!("dlopen"),
    ascii_str!("chdir"),
    ascii_str!("env"),
    ascii_str!("exit"),
    ascii_str!("exitCode"),
    ascii_str!("platform"),
    ascii_str!("arch"),
    ascii_str!("pid"),
    ascii_str!("getuid"),
    ascii_str!("geteuid"),
    ascii_str!("getgid"),
    ascii_str!("getegid"),
    ascii_str!("getgroups"),
    ascii_str!("version"),
    ascii_str!("versions"),
    ascii_str!("features"),
    ascii_str!("hrtime"),
    ascii_str!("stdin"),
    ascii_str!("stdout"),
    ascii_str!("stderr"),
    ascii_str!("argv0"),
    ascii_str!("execPath"),
    ascii_str!("execArgv"),
    ascii_str!("nextTick"),
    ascii_str!("uptime"),
    ascii_str!("on"),
    ascii_str!("once"),
    ascii_str!("off"),
    ascii_str!("emit"),
    ascii_str!("addListener"),
    ascii_str!("removeListener"),
    ascii_str!("removeAllListeners"),
    ascii_str!("listeners"),
    ascii_str!("listenerCount"),
    ascii_str!("getBuiltinModule"),
    ascii_str!("sourceMapsEnabled"),
    ascii_str!("setSourceMapsEnabled"),
    ascii_str!("emitWarning"),
    ascii_str!("ppid"),
    ascii_str!("umask"),
    ascii_str!("memoryUsage"),
    ascii_str!("cpuUsage"),
    ascii_str!("resourceUsage"),
    ascii_str!("threadCpuUsage"),
    ascii_str!("availableMemory"),
    ascii_str!("constrainedMemory"),
    ascii_str!("release"),
    ascii_str!("config"),
    ascii_str!("allowedNodeEnvironmentFlags"),
    ascii_str!("title"),
    ascii_str!("kill"),
    ascii_str!("abort"),
    ascii_str!("reallyExit"),
    ascii_str!("openStdin"),
    ascii_str!("loadEnvFile"),
    ascii_str!("hasUncaughtExceptionCaptureCallback"),
    ascii_str!("setUncaughtExceptionCaptureCallback"),
    ascii_str!("addUncaughtExceptionCaptureCallback"),
    ascii_str!("getActiveResourcesInfo"),
    ascii_str!("debugPort"),
    ascii_str!("binding"),
    ascii_str!("execve"),
    ascii_str!("moduleLoadList"),
    ascii_str!("ref"),
    ascii_str!("unref"),
    ascii_str!("channel"),
    ascii_str!("permission"),
    ascii_str!("report"),
    ascii_str!("setuid"),
    ascii_str!("seteuid"),
    ascii_str!("setgid"),
    ascii_str!("setegid"),
    ascii_str!("setgroups"),
    ascii_str!("initgroups"),
    ascii_str!("prependListener"),
    ascii_str!("prependOnceListener"),
    ascii_str!("rawListeners"),
];

const FS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("readFileSync"),
    ascii_str!("writeFileSync"),
    ascii_str!("appendFileSync"),
    ascii_str!("existsSync"),
    ascii_str!("statSync"),
    ascii_str!("lstatSync"),
    ascii_str!("readdirSync"),
    ascii_str!("utimesSync"),
    ascii_str!("mkdirSync"),
    ascii_str!("rmSync"),
    ascii_str!("rmdirSync"),
    ascii_str!("Dirent"),
    ascii_str!("unlinkSync"),
    ascii_str!("renameSync"),
    ascii_str!("copyFileSync"),
    ascii_str!("realpathSync"),
    ascii_str!("mkdtempSync"),
    ascii_str!("openSync"),
    ascii_str!("open"),
    ascii_str!("readSync"),
    ascii_str!("read"),
    ascii_str!("writeSync"),
    ascii_str!("write"),
    ascii_str!("closeSync"),
    ascii_str!("close"),
    ascii_str!("fstatSync"),
    ascii_str!("fstat"),
    ascii_str!("fsyncSync"),
    ascii_str!("fsync"),
    ascii_str!("ftruncateSync"),
    ascii_str!("ftruncate"),
    ascii_str!("truncateSync"),
    ascii_str!("truncate"),
    ascii_str!("accessSync"),
    ascii_str!("symlinkSync"),
    ascii_str!("symlink"),
    ascii_str!("readlinkSync"),
    ascii_str!("readlink"),
    ascii_str!("chmodSync"),
    ascii_str!("chmod"),
    ascii_str!("cpSync"),
    ascii_str!("cp"),
    ascii_str!("createReadStream"),
    ascii_str!("createWriteStream"),
    ascii_str!("watch"),
    ascii_str!("constants"),
    ascii_str!("promises"),
    ascii_str!("readFile"),
    ascii_str!("writeFile"),
    ascii_str!("appendFile"),
    ascii_str!("stat"),
    ascii_str!("lstat"),
    ascii_str!("mkdir"),
    ascii_str!("readdir"),
    ascii_str!("access"),
    ascii_str!("mkdtemp"),
    ascii_str!("rm"),
    ascii_str!("rmdir"),
    ascii_str!("unlink"),
    ascii_str!("rename"),
    ascii_str!("copyFile"),
    ascii_str!("realpath"),
    ascii_str!("utimes"),
    ascii_str!("chownSync"),
    ascii_str!("lchownSync"),
    ascii_str!("fchownSync"),
    ascii_str!("lchmodSync"),
    ascii_str!("lutimesSync"),
    ascii_str!("futimesSync"),
    ascii_str!("fdatasyncSync"),
    ascii_str!("fchmodSync"),
    ascii_str!("linkSync"),
    ascii_str!("statfsSync"),
    ascii_str!("opendirSync"),
    ascii_str!("Dir"),
    ascii_str!("globSync"),
    ascii_str!("openAsBlobSync"),
    ascii_str!("mkstempSync"),
    ascii_str!("mkdtempDisposableSync"),
    ascii_str!("watchFile"),
    ascii_str!("unwatchFile"),
    ascii_str!("StatWatcher"),
    ascii_str!("Stats"),
    ascii_str!("StatFs"),
    ascii_str!("readvSync"),
    ascii_str!("writevSync"),
    ascii_str!("chown"),
    ascii_str!("lchown"),
    ascii_str!("fchown"),
    ascii_str!("lchmod"),
    ascii_str!("lutimes"),
    ascii_str!("futimes"),
    ascii_str!("fdatasync"),
    ascii_str!("fchmod"),
    ascii_str!("link"),
    ascii_str!("statfs"),
    ascii_str!("opendir"),
    ascii_str!("glob"),
    ascii_str!("openAsBlob"),
    ascii_str!("mkstemp"),
    ascii_str!("readv"),
    ascii_str!("writev"),
    ascii_str!("exists"),
    ascii_str!("ReadStream"),
    ascii_str!("WriteStream"),
    ascii_str!("FileReadStream"),
    ascii_str!("FileWriteStream"),
    ascii_str!("FSWatcher"),
];

const FS_PROMISES_EXPORTS: &[FastStaticString] = &[
    ascii_str!("readFile"),
    ascii_str!("writeFile"),
    ascii_str!("appendFile"),
    ascii_str!("stat"),
    ascii_str!("lstat"),
    ascii_str!("readdir"),
    ascii_str!("mkdir"),
    ascii_str!("rm"),
    ascii_str!("rmdir"),
    ascii_str!("unlink"),
    ascii_str!("rename"),
    ascii_str!("copyFile"),
    ascii_str!("realpath"),
    ascii_str!("mkdtemp"),
    ascii_str!("open"),
    ascii_str!("access"),
    ascii_str!("symlink"),
    ascii_str!("readlink"),
    ascii_str!("chmod"),
    ascii_str!("cp"),
    ascii_str!("truncate"),
    ascii_str!("watch"),
    ascii_str!("constants"),
    ascii_str!("utimes"),
    ascii_str!("chown"),
    ascii_str!("lchown"),
    ascii_str!("lchmod"),
    ascii_str!("lutimes"),
    ascii_str!("link"),
    ascii_str!("statfs"),
    ascii_str!("opendir"),
    ascii_str!("glob"),
    ascii_str!("mkdtempDisposable"),
    ascii_str!("mkstemp"),
];

const CHILD_PROCESS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("spawnSync"),
    ascii_str!("execFileSync"),
    ascii_str!("execSync"),
    ascii_str!("exec"),
    ascii_str!("execFile"),
    ascii_str!("spawn"),
    ascii_str!("ChildProcess"),
    ascii_str!("fork"),
];

const BUFFER_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Buffer"),
    ascii_str!("SlowBuffer"),
    ascii_str!("Blob"),
    ascii_str!("File"),
    ascii_str!("atob"),
    ascii_str!("btoa"),
    ascii_str!("isUtf8"),
    ascii_str!("isAscii"),
    ascii_str!("isLatin1"),
    ascii_str!("constants"),
    ascii_str!("kMaxLength"),
    ascii_str!("kStringMaxLength"),
    ascii_str!("INSPECT_MAX_BYTES"),
    ascii_str!("transcode"),
    ascii_str!("resolveObjectURL"),
];

const URL_EXPORTS: &[FastStaticString] = &[
    ascii_str!("fileURLToPath"),
    ascii_str!("pathToFileURL"),
    ascii_str!("URL"),
    ascii_str!("URLSearchParams"),
    ascii_str!("URLPattern"),
    ascii_str!("parse"),
    ascii_str!("format"),
    ascii_str!("resolve"),
    ascii_str!("Url"),
    ascii_str!("domainToASCII"),
    ascii_str!("domainToUnicode"),
    ascii_str!("urlToHttpOptions"),
    ascii_str!("resolveObject"),
    ascii_str!("fileURLToPathBuffer"),
];

const CRYPTO_EXPORTS: &[FastStaticString] = &[
    ascii_str!("randomBytes"),
    ascii_str!("randomUUID"),
    ascii_str!("createHash"),
    ascii_str!("createHmac"),
    ascii_str!("pbkdf2Sync"),
    ascii_str!("timingSafeEqual"),
    ascii_str!("createCipheriv"),
    ascii_str!("createDecipheriv"),
    ascii_str!("scryptSync"),
    ascii_str!("scrypt"),
    ascii_str!("hkdfSync"),
    ascii_str!("hkdf"),
    ascii_str!("pbkdf2"),
    ascii_str!("hash"),
    ascii_str!("randomInt"),
    ascii_str!("randomFillSync"),
    ascii_str!("randomFill"),
    ascii_str!("getHashes"),
    ascii_str!("webcrypto"),
    ascii_str!("constants"),
    ascii_str!("KeyObject"),
    ascii_str!("createSecretKey"),
    ascii_str!("createPrivateKey"),
    ascii_str!("createPublicKey"),
    ascii_str!("createSign"),
    ascii_str!("createVerify"),
    ascii_str!("generateKeyPairSync"),
    ascii_str!("generateKeyPair"),
    ascii_str!("diffieHellman"),
    ascii_str!("sign"),
    ascii_str!("verify"),
    ascii_str!("publicEncrypt"),
    ascii_str!("privateDecrypt"),
    ascii_str!("subtle"),
    ascii_str!("getRandomValues"),
    ascii_str!("randomUUIDv7"),
    ascii_str!("Hash"),
    ascii_str!("Hmac"),
    ascii_str!("Sign"),
    ascii_str!("Verify"),
    ascii_str!("Cipheriv"),
    ascii_str!("Decipheriv"),
    ascii_str!("X509Certificate"),
    ascii_str!("Certificate"),
    ascii_str!("ECDH"),
    ascii_str!("createECDH"),
    ascii_str!("DiffieHellman"),
    ascii_str!("createDiffieHellman"),
    ascii_str!("DiffieHellmanGroup"),
    ascii_str!("createDiffieHellmanGroup"),
    ascii_str!("getDiffieHellman"),
    ascii_str!("checkPrime"),
    ascii_str!("checkPrimeSync"),
    ascii_str!("generatePrime"),
    ascii_str!("generatePrimeSync"),
    ascii_str!("generateKey"),
    ascii_str!("generateKeySync"),
    ascii_str!("getCiphers"),
    ascii_str!("getCurves"),
    ascii_str!("getCipherInfo"),
    ascii_str!("getFips"),
    ascii_str!("setFips"),
    ascii_str!("secureHeapUsed"),
    ascii_str!("privateEncrypt"),
    ascii_str!("publicDecrypt"),
    ascii_str!("argon2"),
    ascii_str!("argon2Sync"),
    ascii_str!("encapsulate"),
    ascii_str!("decapsulate"),
];

const EVENTS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("defaultMaxListeners"),
    ascii_str!("errorMonitor"),
    ascii_str!("captureRejectionSymbol"),
    ascii_str!("captureRejections"),
    ascii_str!("EventEmitter"),
    ascii_str!("once"),
    ascii_str!("on"),
    ascii_str!("getEventListeners"),
    ascii_str!("setMaxListeners"),
    ascii_str!("addAbortListener"),
    ascii_str!("listenerCount"),
    ascii_str!("getMaxListeners"),
    ascii_str!("EventEmitterAsyncResource"),
];

const UTIL_EXPORTS: &[FastStaticString] = &[
    ascii_str!("format"),
    ascii_str!("formatWithOptions"),
    ascii_str!("inspect"),
    ascii_str!("promisify"),
    ascii_str!("callbackify"),
    ascii_str!("deprecate"),
    ascii_str!("inherits"),
    ascii_str!("parseArgs"),
    ascii_str!("parseEnv"),
    ascii_str!("styleText"),
    ascii_str!("stripVTControlCharacters"),
    ascii_str!("TextEncoder"),
    ascii_str!("TextDecoder"),
    ascii_str!("isDeepStrictEqual"),
    ascii_str!("aborted"),
    ascii_str!("debuglog"),
    ascii_str!("debug"),
    ascii_str!("types"),
    ascii_str!("_errnoException"),
    ascii_str!("_exceptionWithHostPort"),
    ascii_str!("_extend"),
    ascii_str!("MIMEParams"),
    ascii_str!("MIMEType"),
    ascii_str!("convertProcessSignalToExitCode"),
    ascii_str!("debounce"),
    ascii_str!("diff"),
    ascii_str!("getCallSites"),
    ascii_str!("getSystemErrorMap"),
    ascii_str!("getSystemErrorMessage"),
    ascii_str!("getSystemErrorName"),
    ascii_str!("isArray"),
    ascii_str!("isPartialDeepStrictEqual"),
    ascii_str!("markPromiseAsHandled"),
    ascii_str!("setTraceSigInt"),
    ascii_str!("throttle"),
    ascii_str!("toUSVString"),
    ascii_str!("transferableAbortController"),
    ascii_str!("transferableAbortSignal"),
];

const UTIL_TYPES_EXPORTS: &[FastStaticString] = &[
    ascii_str!("isAnyArrayBuffer"),
    ascii_str!("isArgumentsObject"),
    ascii_str!("isArrayBuffer"),
    ascii_str!("isArrayBufferView"),
    ascii_str!("isAsyncFunction"),
    ascii_str!("isBigInt64Array"),
    ascii_str!("isBigIntObject"),
    ascii_str!("isBigUint64Array"),
    ascii_str!("isBooleanObject"),
    ascii_str!("isBoxedPrimitive"),
    ascii_str!("isCryptoKey"),
    ascii_str!("isDataView"),
    ascii_str!("isDate"),
    ascii_str!("isExternal"),
    ascii_str!("isFloat16Array"),
    ascii_str!("isFloat32Array"),
    ascii_str!("isFloat64Array"),
    ascii_str!("isGeneratorFunction"),
    ascii_str!("isGeneratorObject"),
    ascii_str!("isInt8Array"),
    ascii_str!("isInt16Array"),
    ascii_str!("isInt32Array"),
    ascii_str!("isKeyObject"),
    ascii_str!("isMap"),
    ascii_str!("isMapIterator"),
    ascii_str!("isModuleNamespaceObject"),
    ascii_str!("isNativeError"),
    ascii_str!("isNumberObject"),
    ascii_str!("isPromise"),
    ascii_str!("isProxy"),
    ascii_str!("isRegExp"),
    ascii_str!("isSet"),
    ascii_str!("isSetIterator"),
    ascii_str!("isSharedArrayBuffer"),
    ascii_str!("isStringObject"),
    ascii_str!("isSymbolObject"),
    ascii_str!("isTypedArray"),
    ascii_str!("isUint8Array"),
    ascii_str!("isUint8ClampedArray"),
    ascii_str!("isUint16Array"),
    ascii_str!("isUint32Array"),
    ascii_str!("isWeakMap"),
    ascii_str!("isWeakSet"),
];

const ASSERT_EXPORTS: &[FastStaticString] = &[
    ascii_str!("AssertionError"),
    ascii_str!("ok"),
    ascii_str!("equal"),
    ascii_str!("notEqual"),
    ascii_str!("strictEqual"),
    ascii_str!("notStrictEqual"),
    ascii_str!("deepEqual"),
    ascii_str!("notDeepEqual"),
    ascii_str!("deepStrictEqual"),
    ascii_str!("notDeepStrictEqual"),
    ascii_str!("throws"),
    ascii_str!("doesNotThrow"),
    ascii_str!("rejects"),
    ascii_str!("doesNotReject"),
    ascii_str!("match"),
    ascii_str!("doesNotMatch"),
    ascii_str!("ifError"),
    ascii_str!("fail"),
    ascii_str!("strict"),
    ascii_str!("partialDeepStrictEqual"),
    ascii_str!("Assert"),
];

const TIMERS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("setTimeout"),
    ascii_str!("clearTimeout"),
    ascii_str!("setInterval"),
    ascii_str!("clearInterval"),
    ascii_str!("setImmediate"),
    ascii_str!("clearImmediate"),
    ascii_str!("promises"),
];

const TIMERS_PROMISES_EXPORTS: &[FastStaticString] = &[
    ascii_str!("setTimeout"),
    ascii_str!("setInterval"),
    ascii_str!("setImmediate"),
    ascii_str!("scheduler"),
];

const STREAM_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Stream"),
    ascii_str!("Readable"),
    ascii_str!("Writable"),
    ascii_str!("Duplex"),
    ascii_str!("Transform"),
    ascii_str!("PassThrough"),
    ascii_str!("pipeline"),
    ascii_str!("finished"),
    ascii_str!("compose"),
    ascii_str!("addAbortSignal"),
    ascii_str!("isErrored"),
    ascii_str!("isReadable"),
    ascii_str!("isWritable"),
    ascii_str!("getDefaultHighWaterMark"),
    ascii_str!("setDefaultHighWaterMark"),
    ascii_str!("promises"),
    ascii_str!("consumers"),
];

const STREAM_PROMISES_EXPORTS: &[FastStaticString] =
    &[ascii_str!("pipeline"), ascii_str!("finished")];

const STREAM_WEB_EXPORTS: &[FastStaticString] = &[
    ascii_str!("ReadableStreamDefaultController"),
    ascii_str!("ReadableStreamDefaultReader"),
    ascii_str!("ReadableStream"),
    ascii_str!("WritableStreamDefaultController"),
    ascii_str!("WritableStreamDefaultWriter"),
    ascii_str!("WritableStream"),
    ascii_str!("TransformStreamDefaultController"),
    ascii_str!("TransformStream"),
    ascii_str!("ByteLengthQueuingStrategy"),
    ascii_str!("CountQueuingStrategy"),
    ascii_str!("ReadableByteStreamController"),
    ascii_str!("ReadableStreamBYOBReader"),
    ascii_str!("ReadableStreamBYOBRequest"),
    ascii_str!("TextEncoderStream"),
    ascii_str!("TextDecoderStream"),
    ascii_str!("CompressionStream"),
    ascii_str!("DecompressionStream"),
];

const STREAM_CONSUMERS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("arrayBuffer"),
    ascii_str!("blob"),
    ascii_str!("buffer"),
    ascii_str!("bytes"),
    ascii_str!("json"),
    ascii_str!("text"),
];

const STRING_DECODER_EXPORTS: &[FastStaticString] = &[ascii_str!("StringDecoder")];

const QUERYSTRING_EXPORTS: &[FastStaticString] = &[
    ascii_str!("parse"),
    ascii_str!("stringify"),
    ascii_str!("escape"),
    ascii_str!("unescape"),
    ascii_str!("unescapeBuffer"),
    ascii_str!("decode"),
    ascii_str!("encode"),
];

const ZLIB_EXPORTS: &[FastStaticString] = &[
    ascii_str!("gzipSync"),
    ascii_str!("gunzipSync"),
    ascii_str!("deflateSync"),
    ascii_str!("inflateSync"),
    ascii_str!("deflateRawSync"),
    ascii_str!("inflateRawSync"),
    ascii_str!("unzipSync"),
    ascii_str!("crc32"),
    ascii_str!("gzip"),
    ascii_str!("gunzip"),
    ascii_str!("deflate"),
    ascii_str!("inflate"),
    ascii_str!("deflateRaw"),
    ascii_str!("inflateRaw"),
    ascii_str!("unzip"),
    ascii_str!("createGzip"),
    ascii_str!("createGunzip"),
    ascii_str!("createDeflate"),
    ascii_str!("createInflate"),
    ascii_str!("createDeflateRaw"),
    ascii_str!("createInflateRaw"),
    ascii_str!("createUnzip"),
    ascii_str!("brotliCompressSync"),
    ascii_str!("brotliDecompressSync"),
    ascii_str!("brotliCompress"),
    ascii_str!("brotliDecompress"),
    ascii_str!("createBrotliCompress"),
    ascii_str!("createBrotliDecompress"),
    ascii_str!("Deflate"),
    ascii_str!("Inflate"),
    ascii_str!("Gzip"),
    ascii_str!("Gunzip"),
    ascii_str!("DeflateRaw"),
    ascii_str!("InflateRaw"),
    ascii_str!("Unzip"),
    ascii_str!("BrotliCompress"),
    ascii_str!("BrotliDecompress"),
    ascii_str!("ZstdCompress"),
    ascii_str!("ZstdDecompress"),
    ascii_str!("zstdCompressSync"),
    ascii_str!("zstdDecompressSync"),
    ascii_str!("zstdCompress"),
    ascii_str!("zstdDecompress"),
    ascii_str!("createZstdCompress"),
    ascii_str!("createZstdDecompress"),
    ascii_str!("Z_MIN_CHUNK"),
    ascii_str!("constants"),
    ascii_str!("codes"),
];

const ASYNC_HOOKS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("AsyncLocalStorage"),
    ascii_str!("AsyncResource"),
    ascii_str!("executionAsyncId"),
    ascii_str!("triggerAsyncId"),
    ascii_str!("executionAsyncResource"),
    ascii_str!("asyncWrapProviders"),
    ascii_str!("createHook"),
];

const CONSOLE_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Console"),
    ascii_str!("assert"),
    ascii_str!("clear"),
    ascii_str!("context"),
    ascii_str!("count"),
    ascii_str!("countReset"),
    ascii_str!("createTask"),
    ascii_str!("debug"),
    ascii_str!("dir"),
    ascii_str!("dirxml"),
    ascii_str!("error"),
    ascii_str!("group"),
    ascii_str!("groupCollapsed"),
    ascii_str!("groupEnd"),
    ascii_str!("info"),
    ascii_str!("log"),
    ascii_str!("profile"),
    ascii_str!("profileEnd"),
    ascii_str!("table"),
    ascii_str!("time"),
    ascii_str!("timeEnd"),
    ascii_str!("timeLog"),
    ascii_str!("timeStamp"),
    ascii_str!("trace"),
    ascii_str!("warn"),
];

const DIAGNOSTICS_CHANNEL_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Channel"),
    ascii_str!("TracingChannel"),
    ascii_str!("channel"),
    ascii_str!("hasSubscribers"),
    ascii_str!("subscribe"),
    ascii_str!("unsubscribe"),
    ascii_str!("tracingChannel"),
    ascii_str!("boundedChannel"),
    ascii_str!("BoundedChannel"),
];

const DNS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Resolver"),
    ascii_str!("ADDRCONFIG"),
    ascii_str!("ALL"),
    ascii_str!("V4MAPPED"),
    ascii_str!("BADFAMILY"),
    ascii_str!("BADFLAGS"),
    ascii_str!("BADHINTS"),
    ascii_str!("BADNAME"),
    ascii_str!("BADQUERY"),
    ascii_str!("BADRESP"),
    ascii_str!("BADSTR"),
    ascii_str!("CANCELLED"),
    ascii_str!("CONNREFUSED"),
    ascii_str!("DESTRUCTION"),
    ascii_str!("EOF"),
    ascii_str!("FILE"),
    ascii_str!("FORMERR"),
    ascii_str!("LOADIPHLPAPI"),
    ascii_str!("NODATA"),
    ascii_str!("NOMEM"),
    ascii_str!("NONAME"),
    ascii_str!("NOTFOUND"),
    ascii_str!("NOTIMP"),
    ascii_str!("NOTINITIALIZED"),
    ascii_str!("REFUSED"),
    ascii_str!("SERVFAIL"),
    ascii_str!("TIMEOUT"),
    ascii_str!("ADDRGETNETWORKPARAMS"),
    ascii_str!("getDefaultResultOrder"),
    ascii_str!("setDefaultResultOrder"),
    ascii_str!("getServers"),
    ascii_str!("setServers"),
    ascii_str!("lookup"),
    ascii_str!("lookupService"),
    ascii_str!("resolve"),
    ascii_str!("resolve4"),
    ascii_str!("resolve6"),
    ascii_str!("resolveAny"),
    ascii_str!("resolveCaa"),
    ascii_str!("resolveCname"),
    ascii_str!("resolveMx"),
    ascii_str!("resolveNaptr"),
    ascii_str!("resolveNs"),
    ascii_str!("resolvePtr"),
    ascii_str!("resolveSoa"),
    ascii_str!("resolveSrv"),
    ascii_str!("resolveTlsa"),
    ascii_str!("resolveTxt"),
    ascii_str!("reverse"),
    ascii_str!("promises"),
];

/// NDNS-18: the promises surface has no hint-flag constants and no
/// `promises` self-reference (matching Node).
const DNS_PROMISES_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Resolver"),
    ascii_str!("BADFAMILY"),
    ascii_str!("BADFLAGS"),
    ascii_str!("BADHINTS"),
    ascii_str!("BADNAME"),
    ascii_str!("BADQUERY"),
    ascii_str!("BADRESP"),
    ascii_str!("BADSTR"),
    ascii_str!("CANCELLED"),
    ascii_str!("CONNREFUSED"),
    ascii_str!("DESTRUCTION"),
    ascii_str!("EOF"),
    ascii_str!("FILE"),
    ascii_str!("FORMERR"),
    ascii_str!("LOADIPHLPAPI"),
    ascii_str!("NODATA"),
    ascii_str!("NOMEM"),
    ascii_str!("NONAME"),
    ascii_str!("NOTFOUND"),
    ascii_str!("NOTIMP"),
    ascii_str!("NOTINITIALIZED"),
    ascii_str!("REFUSED"),
    ascii_str!("SERVFAIL"),
    ascii_str!("TIMEOUT"),
    ascii_str!("ADDRGETNETWORKPARAMS"),
    ascii_str!("getDefaultResultOrder"),
    ascii_str!("setDefaultResultOrder"),
    ascii_str!("getServers"),
    ascii_str!("setServers"),
    ascii_str!("lookup"),
    ascii_str!("lookupService"),
    ascii_str!("resolve"),
    ascii_str!("resolve4"),
    ascii_str!("resolve6"),
    ascii_str!("resolveAny"),
    ascii_str!("resolveCaa"),
    ascii_str!("resolveCname"),
    ascii_str!("resolveMx"),
    ascii_str!("resolveNaptr"),
    ascii_str!("resolveNs"),
    ascii_str!("resolvePtr"),
    ascii_str!("resolveSoa"),
    ascii_str!("resolveSrv"),
    ascii_str!("resolveTlsa"),
    ascii_str!("resolveTxt"),
    ascii_str!("reverse"),
];

const HTTP_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Agent"),
    ascii_str!("IncomingMessage"),
    ascii_str!("OutgoingMessage"),
    ascii_str!("ServerResponse"),
    ascii_str!("ClientRequest"),
    ascii_str!("Server"),
    ascii_str!("METHODS"),
    ascii_str!("STATUS_CODES"),
    ascii_str!("globalAgent"),
    ascii_str!("maxHeaderSize"),
    ascii_str!("createServer"),
    ascii_str!("request"),
    ascii_str!("get"),
    ascii_str!("validateHeaderName"),
    ascii_str!("validateHeaderValue"),
];

const HTTPS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Agent"),
    ascii_str!("Server"),
    ascii_str!("globalAgent"),
    ascii_str!("createServer"),
    ascii_str!("request"),
    ascii_str!("get"),
];

#[cfg(feature = "node-http2")]
const HTTP2_EXPORTS: &[FastStaticString] = &[
    ascii_str!("connect"),
    ascii_str!("constants"),
    ascii_str!("createServer"),
    ascii_str!("createSecureServer"),
    ascii_str!("getDefaultSettings"),
    ascii_str!("getPackedSettings"),
    ascii_str!("getUnpackedSettings"),
    ascii_str!("performServerHandshake"),
    ascii_str!("sensitiveHeaders"),
    ascii_str!("Http2Session"),
    ascii_str!("ClientHttp2Session"),
    ascii_str!("ServerHttp2Session"),
    ascii_str!("Http2Stream"),
    ascii_str!("ClientHttp2Stream"),
    ascii_str!("ServerHttp2Stream"),
    ascii_str!("Http2Server"),
    ascii_str!("Http2SecureServer"),
    ascii_str!("Http2ServerRequest"),
    ascii_str!("Http2ServerResponse"),
];

const MODULE_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Module"),
    ascii_str!("SourceMap"),
    ascii_str!("_cache"),
    ascii_str!("_extensions"),
    ascii_str!("_findPath"),
    ascii_str!("_initPaths"),
    ascii_str!("_load"),
    ascii_str!("_nodeModulePaths"),
    ascii_str!("_pathCache"),
    ascii_str!("_preloadModules"),
    ascii_str!("_resolveFilename"),
    ascii_str!("_resolveLookupPaths"),
    ascii_str!("builtinModules"),
    ascii_str!("constants"),
    ascii_str!("createRequire"),
    ascii_str!("enableCompileCache"),
    ascii_str!("findPackageJSON"),
    ascii_str!("findSourceMap"),
    ascii_str!("flushCompileCache"),
    ascii_str!("getCompileCacheDir"),
    ascii_str!("getSourceMapsSupport"),
    ascii_str!("globalPaths"),
    ascii_str!("isBuiltin"),
    ascii_str!("register"),
    ascii_str!("registerHooks"),
    ascii_str!("runMain"),
    ascii_str!("setSourceMapsSupport"),
    ascii_str!("stripTypeScriptTypes"),
    ascii_str!("syncBuiltinESMExports"),
    ascii_str!("wrap"),
    ascii_str!("wrapper"),
];

const DGRAM_EXPORTS: &[FastStaticString] = &[ascii_str!("createSocket"), ascii_str!("Socket")];

#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
const QUIC_EXPORTS: &[FastStaticString] = &[
    ascii_str!("connect"),
    ascii_str!("listen"),
    ascii_str!("listEndpoints"),
    ascii_str!("QuicEndpoint"),
    ascii_str!("QuicSession"),
    ascii_str!("QuicStream"),
    ascii_str!("QuicError"),
    ascii_str!("constants"),
];

const NET_EXPORTS: &[FastStaticString] = &[
    ascii_str!("SocketAddress"),
    ascii_str!("BlockList"),
    ascii_str!("Socket"),
    ascii_str!("Server"),
    ascii_str!("createServer"),
    ascii_str!("createConnection"),
    ascii_str!("connect"),
    ascii_str!("isIP"),
    ascii_str!("isIPv4"),
    ascii_str!("isIPv6"),
    ascii_str!("getDefaultAutoSelectFamily"),
    ascii_str!("setDefaultAutoSelectFamily"),
    ascii_str!("getDefaultAutoSelectFamilyAttemptTimeout"),
    ascii_str!("setDefaultAutoSelectFamilyAttemptTimeout"),
];

const PERF_HOOKS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Performance"),
    ascii_str!("PerformanceEntry"),
    ascii_str!("PerformanceMark"),
    ascii_str!("PerformanceMeasure"),
    ascii_str!("PerformanceObserver"),
    ascii_str!("PerformanceObserverEntryList"),
    ascii_str!("PerformanceResourceTiming"),
    ascii_str!("constants"),
    ascii_str!("createHistogram"),
    ascii_str!("createSlidingWindowHistogram"),
    ascii_str!("eventLoopUtilization"),
    ascii_str!("importHistogram"),
    ascii_str!("monitorEventLoopDelay"),
    ascii_str!("performance"),
    ascii_str!("timerify"),
];

const READLINE_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Interface"),
    ascii_str!("clearLine"),
    ascii_str!("clearScreenDown"),
    ascii_str!("createInterface"),
    ascii_str!("cursorTo"),
    ascii_str!("emitKeypressEvents"),
    ascii_str!("moveCursor"),
    ascii_str!("promises"),
];

const READLINE_PROMISES_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Interface"),
    ascii_str!("Readline"),
    ascii_str!("createInterface"),
];

const TLS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("TLSSocket"),
    ascii_str!("Server"),
    ascii_str!("DEFAULT_CIPHERS"),
    ascii_str!("DEFAULT_ECDH_CURVE"),
    ascii_str!("DEFAULT_MAX_VERSION"),
    ascii_str!("DEFAULT_MIN_VERSION"),
    ascii_str!("rootCertificates"),
    ascii_str!("checkServerIdentity"),
    ascii_str!("connect"),
    ascii_str!("createSecureContext"),
    ascii_str!("createServer"),
    ascii_str!("getCiphers"),
];

const TTY_EXPORTS: &[FastStaticString] = &[
    ascii_str!("ReadStream"),
    ascii_str!("WriteStream"),
    ascii_str!("isatty"),
];

const CONSTANTS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("RTLD_LAZY"),
    ascii_str!("RTLD_NOW"),
    ascii_str!("RTLD_GLOBAL"),
    ascii_str!("RTLD_LOCAL"),
    ascii_str!("RTLD_DEEPBIND"),
    ascii_str!("E2BIG"),
    ascii_str!("EACCES"),
    ascii_str!("EADDRINUSE"),
    ascii_str!("EADDRNOTAVAIL"),
    ascii_str!("EAFNOSUPPORT"),
    ascii_str!("EAGAIN"),
    ascii_str!("EALREADY"),
    ascii_str!("EBADF"),
    ascii_str!("EBADMSG"),
    ascii_str!("EBUSY"),
    ascii_str!("ECANCELED"),
    ascii_str!("ECHILD"),
    ascii_str!("ECONNABORTED"),
    ascii_str!("ECONNREFUSED"),
    ascii_str!("ECONNRESET"),
    ascii_str!("EDEADLK"),
    ascii_str!("EDESTADDRREQ"),
    ascii_str!("EDOM"),
    ascii_str!("EDQUOT"),
    ascii_str!("EEXIST"),
    ascii_str!("EFAULT"),
    ascii_str!("EFBIG"),
    ascii_str!("EHOSTUNREACH"),
    ascii_str!("EIDRM"),
    ascii_str!("EILSEQ"),
    ascii_str!("EINPROGRESS"),
    ascii_str!("EINTR"),
    ascii_str!("EINVAL"),
    ascii_str!("EIO"),
    ascii_str!("EISCONN"),
    ascii_str!("EISDIR"),
    ascii_str!("ELOOP"),
    ascii_str!("EMFILE"),
    ascii_str!("EMLINK"),
    ascii_str!("EMSGSIZE"),
    ascii_str!("EMULTIHOP"),
    ascii_str!("ENAMETOOLONG"),
    ascii_str!("ENETDOWN"),
    ascii_str!("ENETRESET"),
    ascii_str!("ENETUNREACH"),
    ascii_str!("ENFILE"),
    ascii_str!("ENOBUFS"),
    ascii_str!("ENODATA"),
    ascii_str!("ENODEV"),
    ascii_str!("ENOENT"),
    ascii_str!("ENOEXEC"),
    ascii_str!("ENOLCK"),
    ascii_str!("ENOLINK"),
    ascii_str!("ENOMEM"),
    ascii_str!("ENOMSG"),
    ascii_str!("ENOPROTOOPT"),
    ascii_str!("ENOSPC"),
    ascii_str!("ENOSR"),
    ascii_str!("ENOSTR"),
    ascii_str!("ENOSYS"),
    ascii_str!("ENOTCONN"),
    ascii_str!("ENOTDIR"),
    ascii_str!("ENOTEMPTY"),
    ascii_str!("ENOTSOCK"),
    ascii_str!("ENOTSUP"),
    ascii_str!("ENOTTY"),
    ascii_str!("ENXIO"),
    ascii_str!("EOPNOTSUPP"),
    ascii_str!("EOVERFLOW"),
    ascii_str!("EPERM"),
    ascii_str!("EPIPE"),
    ascii_str!("EPROTO"),
    ascii_str!("EPROTONOSUPPORT"),
    ascii_str!("EPROTOTYPE"),
    ascii_str!("ERANGE"),
    ascii_str!("EROFS"),
    ascii_str!("ESPIPE"),
    ascii_str!("ESRCH"),
    ascii_str!("ESTALE"),
    ascii_str!("ETIME"),
    ascii_str!("ETIMEDOUT"),
    ascii_str!("ETXTBSY"),
    ascii_str!("EWOULDBLOCK"),
    ascii_str!("EXDEV"),
    ascii_str!("PRIORITY_LOW"),
    ascii_str!("PRIORITY_BELOW_NORMAL"),
    ascii_str!("PRIORITY_NORMAL"),
    ascii_str!("PRIORITY_ABOVE_NORMAL"),
    ascii_str!("PRIORITY_HIGH"),
    ascii_str!("PRIORITY_HIGHEST"),
    ascii_str!("SIGHUP"),
    ascii_str!("SIGINT"),
    ascii_str!("SIGQUIT"),
    ascii_str!("SIGILL"),
    ascii_str!("SIGTRAP"),
    ascii_str!("SIGABRT"),
    ascii_str!("SIGIOT"),
    ascii_str!("SIGBUS"),
    ascii_str!("SIGFPE"),
    ascii_str!("SIGKILL"),
    ascii_str!("SIGUSR1"),
    ascii_str!("SIGSEGV"),
    ascii_str!("SIGUSR2"),
    ascii_str!("SIGPIPE"),
    ascii_str!("SIGALRM"),
    ascii_str!("SIGTERM"),
    ascii_str!("SIGCHLD"),
    ascii_str!("SIGSTKFLT"),
    ascii_str!("SIGCONT"),
    ascii_str!("SIGSTOP"),
    ascii_str!("SIGTSTP"),
    ascii_str!("SIGTTIN"),
    ascii_str!("SIGTTOU"),
    ascii_str!("SIGURG"),
    ascii_str!("SIGXCPU"),
    ascii_str!("SIGXFSZ"),
    ascii_str!("SIGVTALRM"),
    ascii_str!("SIGPROF"),
    ascii_str!("SIGWINCH"),
    ascii_str!("SIGIO"),
    ascii_str!("SIGPOLL"),
    ascii_str!("SIGPWR"),
    ascii_str!("SIGSYS"),
    ascii_str!("UV_FS_SYMLINK_DIR"),
    ascii_str!("UV_FS_SYMLINK_JUNCTION"),
    ascii_str!("O_RDONLY"),
    ascii_str!("O_WRONLY"),
    ascii_str!("O_RDWR"),
    ascii_str!("UV_DIRENT_UNKNOWN"),
    ascii_str!("UV_DIRENT_FILE"),
    ascii_str!("UV_DIRENT_DIR"),
    ascii_str!("UV_DIRENT_LINK"),
    ascii_str!("UV_DIRENT_FIFO"),
    ascii_str!("UV_DIRENT_SOCKET"),
    ascii_str!("UV_DIRENT_CHAR"),
    ascii_str!("UV_DIRENT_BLOCK"),
    ascii_str!("S_IFMT"),
    ascii_str!("S_IFREG"),
    ascii_str!("S_IFDIR"),
    ascii_str!("S_IFCHR"),
    ascii_str!("S_IFBLK"),
    ascii_str!("S_IFIFO"),
    ascii_str!("S_IFLNK"),
    ascii_str!("S_IFSOCK"),
    ascii_str!("O_CREAT"),
    ascii_str!("O_EXCL"),
    ascii_str!("UV_FS_O_FILEMAP"),
    ascii_str!("UV_FS_O_TEMPORARY"),
    ascii_str!("UV_FS_O_SHORT_LIVED"),
    ascii_str!("UV_FS_O_SEQUENTIAL"),
    ascii_str!("UV_FS_O_RANDOM"),
    ascii_str!("O_NOCTTY"),
    ascii_str!("O_TRUNC"),
    ascii_str!("O_APPEND"),
    ascii_str!("O_DIRECTORY"),
    ascii_str!("O_NOATIME"),
    ascii_str!("O_NOFOLLOW"),
    ascii_str!("O_SYNC"),
    ascii_str!("O_DSYNC"),
    ascii_str!("O_DIRECT"),
    ascii_str!("O_NONBLOCK"),
    ascii_str!("S_IRWXU"),
    ascii_str!("S_IRUSR"),
    ascii_str!("S_IWUSR"),
    ascii_str!("S_IXUSR"),
    ascii_str!("S_IRWXG"),
    ascii_str!("S_IRGRP"),
    ascii_str!("S_IWGRP"),
    ascii_str!("S_IXGRP"),
    ascii_str!("S_IRWXO"),
    ascii_str!("S_IROTH"),
    ascii_str!("S_IWOTH"),
    ascii_str!("S_IXOTH"),
    ascii_str!("F_OK"),
    ascii_str!("R_OK"),
    ascii_str!("W_OK"),
    ascii_str!("X_OK"),
    ascii_str!("UV_FS_COPYFILE_EXCL"),
    ascii_str!("COPYFILE_EXCL"),
    ascii_str!("UV_FS_COPYFILE_FICLONE"),
    ascii_str!("COPYFILE_FICLONE"),
    ascii_str!("UV_FS_COPYFILE_FICLONE_FORCE"),
    ascii_str!("COPYFILE_FICLONE_FORCE"),
    ascii_str!("OPENSSL_VERSION_NUMBER"),
    ascii_str!("SSL_OP_ALL"),
    ascii_str!("SSL_OP_ALLOW_NO_DHE_KEX"),
    ascii_str!("SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION"),
    ascii_str!("SSL_OP_CIPHER_SERVER_PREFERENCE"),
    ascii_str!("SSL_OP_CISCO_ANYCONNECT"),
    ascii_str!("SSL_OP_COOKIE_EXCHANGE"),
    ascii_str!("SSL_OP_CRYPTOPRO_TLSEXT_BUG"),
    ascii_str!("SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS"),
    ascii_str!("SSL_OP_LEGACY_SERVER_CONNECT"),
    ascii_str!("SSL_OP_NO_COMPRESSION"),
    ascii_str!("SSL_OP_NO_ENCRYPT_THEN_MAC"),
    ascii_str!("SSL_OP_NO_QUERY_MTU"),
    ascii_str!("SSL_OP_NO_RENEGOTIATION"),
    ascii_str!("SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION"),
    ascii_str!("SSL_OP_NO_SSLv2"),
    ascii_str!("SSL_OP_NO_SSLv3"),
    ascii_str!("SSL_OP_NO_TICKET"),
    ascii_str!("SSL_OP_NO_TLSv1"),
    ascii_str!("SSL_OP_NO_TLSv1_1"),
    ascii_str!("SSL_OP_NO_TLSv1_2"),
    ascii_str!("SSL_OP_NO_TLSv1_3"),
    ascii_str!("SSL_OP_PRIORITIZE_CHACHA"),
    ascii_str!("SSL_OP_TLS_ROLLBACK_BUG"),
    ascii_str!("ENGINE_METHOD_RSA"),
    ascii_str!("ENGINE_METHOD_DSA"),
    ascii_str!("ENGINE_METHOD_DH"),
    ascii_str!("ENGINE_METHOD_RAND"),
    ascii_str!("ENGINE_METHOD_EC"),
    ascii_str!("ENGINE_METHOD_CIPHERS"),
    ascii_str!("ENGINE_METHOD_DIGESTS"),
    ascii_str!("ENGINE_METHOD_PKEY_METHS"),
    ascii_str!("ENGINE_METHOD_PKEY_ASN1_METHS"),
    ascii_str!("ENGINE_METHOD_ALL"),
    ascii_str!("ENGINE_METHOD_NONE"),
    ascii_str!("DH_CHECK_P_NOT_SAFE_PRIME"),
    ascii_str!("DH_CHECK_P_NOT_PRIME"),
    ascii_str!("DH_UNABLE_TO_CHECK_GENERATOR"),
    ascii_str!("DH_NOT_SUITABLE_GENERATOR"),
    ascii_str!("RSA_PKCS1_PADDING"),
    ascii_str!("RSA_SSLV23_PADDING"),
    ascii_str!("RSA_NO_PADDING"),
    ascii_str!("RSA_PKCS1_OAEP_PADDING"),
    ascii_str!("RSA_X931_PADDING"),
    ascii_str!("RSA_PKCS1_PSS_PADDING"),
    ascii_str!("RSA_PSS_SALTLEN_DIGEST"),
    ascii_str!("RSA_PSS_SALTLEN_MAX_SIGN"),
    ascii_str!("RSA_PSS_SALTLEN_AUTO"),
    ascii_str!("defaultCoreCipherList"),
    ascii_str!("TLS1_VERSION"),
    ascii_str!("TLS1_1_VERSION"),
    ascii_str!("TLS1_2_VERSION"),
    ascii_str!("TLS1_3_VERSION"),
    ascii_str!("POINT_CONVERSION_COMPRESSED"),
    ascii_str!("POINT_CONVERSION_UNCOMPRESSED"),
    ascii_str!("POINT_CONVERSION_HYBRID"),
    ascii_str!("defaultCipherList"),
];

const V8_EXPORTS: &[FastStaticString] = &[
    ascii_str!("startupSnapshot"),
    ascii_str!("Serializer"),
    ascii_str!("Deserializer"),
    ascii_str!("DefaultSerializer"),
    ascii_str!("DefaultDeserializer"),
    ascii_str!("cachedDataVersionTag"),
    ascii_str!("getHeapStatistics"),
    ascii_str!("getHeapSpaceStatistics"),
    ascii_str!("getHeapCodeStatistics"),
    ascii_str!("getHeapSnapshot"),
    ascii_str!("getCppHeapStatistics"),
    ascii_str!("GCProfiler"),
    ascii_str!("promiseHooks"),
    ascii_str!("writeHeapSnapshot"),
    ascii_str!("queryObjects"),
    ascii_str!("setHeapSnapshotNearHeapLimit"),
    ascii_str!("setHeapProfileNearHeapLimit"),
    ascii_str!("startCpuProfile"),
    ascii_str!("startHeapProfile"),
    ascii_str!("isStringOneByteRepresentation"),
    ascii_str!("setFlagsFromString"),
    ascii_str!("takeCoverage"),
    ascii_str!("stopCoverage"),
    ascii_str!("serialize"),
    ascii_str!("deserialize"),
];
const VM_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Script"),
    ascii_str!("createScript"),
    ascii_str!("createContext"),
    ascii_str!("isContext"),
    ascii_str!("runInContext"),
    ascii_str!("runInNewContext"),
    ascii_str!("runInThisContext"),
    ascii_str!("compileFunction"),
    ascii_str!("measureMemory"),
    ascii_str!("constants"),
];

const PUNYCODE_EXPORTS: &[FastStaticString] = &[
    ascii_str!("version"),
    ascii_str!("ucs2"),
    ascii_str!("encode"),
    ascii_str!("decode"),
    ascii_str!("toASCII"),
    ascii_str!("toUnicode"),
];
const TEST_EXPORTS: &[FastStaticString] = &[
    ascii_str!("test"),
    ascii_str!("it"),
    ascii_str!("describe"),
    ascii_str!("suite"),
    ascii_str!("before"),
    ascii_str!("after"),
    ascii_str!("beforeEach"),
    ascii_str!("afterEach"),
    ascii_str!("mock"),
    ascii_str!("run"),
    ascii_str!("snapshot"),
    ascii_str!("getTestContext"),
    ascii_str!("skip"),
    ascii_str!("todo"),
    ascii_str!("only"),
    ascii_str!("expectFailure"),
    ascii_str!("assert"),
];
const TEST_REPORTERS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("tap"),
    ascii_str!("spec"),
    ascii_str!("dot"),
    ascii_str!("junit"),
    ascii_str!("lcov"),
];
#[cfg(feature = "node-sqlite")]
const SQLITE_EXPORTS: &[FastStaticString] = &[
    ascii_str!("Database"),
    ascii_str!("DatabaseSync"),
    ascii_str!("Session"),
    ascii_str!("SQLTagStore"),
    ascii_str!("Statement"),
    ascii_str!("StatementSync"),
    ascii_str!("backup"),
    ascii_str!("constants"),
];

const SEA_EXPORTS: &[FastStaticString] = &[
    ascii_str!("isSea"),
    ascii_str!("getAsset"),
    ascii_str!("getAssetAsBlob"),
    ascii_str!("getRawAsset"),
    ascii_str!("getAssetKeys"),
];

const REPL_EXPORTS: &[FastStaticString] = &[
    ascii_str!("start"),
    ascii_str!("writer"),
    ascii_str!("REPLServer"),
    ascii_str!("REPL_MODE_SLOPPY"),
    ascii_str!("REPL_MODE_STRICT"),
    ascii_str!("Recoverable"),
    ascii_str!("isValidSyntax"),
];

#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
const FFI_EXPORTS: &[FastStaticString] = &[
    ascii_str!("DynamicLibrary"),
    ascii_str!("dlopen"),
    ascii_str!("dlclose"),
    ascii_str!("dlsym"),
    ascii_str!("exportArrayBuffer"),
    ascii_str!("exportArrayBufferView"),
    ascii_str!("exportString"),
    ascii_str!("exportBuffer"),
    ascii_str!("getInt8"),
    ascii_str!("getUint8"),
    ascii_str!("getInt16"),
    ascii_str!("getUint16"),
    ascii_str!("getInt32"),
    ascii_str!("getUint32"),
    ascii_str!("getInt64"),
    ascii_str!("getUint64"),
    ascii_str!("getFloat32"),
    ascii_str!("getFloat64"),
    ascii_str!("getCurrentEventLoop"),
    ascii_str!("getRawPointer"),
    ascii_str!("setInt8"),
    ascii_str!("setUint8"),
    ascii_str!("setInt16"),
    ascii_str!("setUint16"),
    ascii_str!("setInt32"),
    ascii_str!("setUint32"),
    ascii_str!("setInt64"),
    ascii_str!("setUint64"),
    ascii_str!("setFloat32"),
    ascii_str!("setFloat64"),
    ascii_str!("suffix"),
    ascii_str!("toString"),
    ascii_str!("toArrayBuffer"),
    ascii_str!("toBuffer"),
    ascii_str!("types"),
];

const WORKER_THREADS_EXPORTS: &[FastStaticString] = &[
    ascii_str!("BroadcastChannel"),
    ascii_str!("MessageChannel"),
    ascii_str!("MessagePort"),
    ascii_str!("SHARE_ENV"),
    ascii_str!("Worker"),
    ascii_str!("getEnvironmentData"),
    ascii_str!("isInternalThread"),
    ascii_str!("isMainThread"),
    ascii_str!("isMarkedAsUntransferable"),
    ascii_str!("locks"),
    ascii_str!("markAsUncloneable"),
    ascii_str!("markAsUntransferable"),
    ascii_str!("moveMessagePortToContext"),
    ascii_str!("parentPort"),
    ascii_str!("postMessageToThread"),
    ascii_str!("receiveMessageOnPort"),
    ascii_str!("resourceLimits"),
    ascii_str!("setEnvironmentData"),
    ascii_str!("threadId"),
    ascii_str!("threadName"),
    ascii_str!("workerData"),
];

const MODULE_SPECS: &[(&str, &[FastStaticString])] = &[
    ("node:path", PATH_EXPORTS),
    ("node:path/posix", PATH_EXPORTS),
    ("node:path/win32", PATH_EXPORTS),
    ("node:os", OS_EXPORTS),
    ("node:process", PROCESS_EXPORTS),
    ("node:fs", FS_EXPORTS),
    ("node:fs/promises", FS_PROMISES_EXPORTS),
    ("node:child_process", CHILD_PROCESS_EXPORTS),
    ("node:buffer", BUFFER_EXPORTS),
    ("node:url", URL_EXPORTS),
    ("node:crypto", CRYPTO_EXPORTS),
    ("node:events", EVENTS_EXPORTS),
    ("node:util", UTIL_EXPORTS),
    ("node:sys", UTIL_EXPORTS),
    ("node:util/types", UTIL_TYPES_EXPORTS),
    ("node:assert", ASSERT_EXPORTS),
    ("node:assert/strict", ASSERT_EXPORTS),
    ("node:timers", TIMERS_EXPORTS),
    ("node:timers/promises", TIMERS_PROMISES_EXPORTS),
    ("node:stream", STREAM_EXPORTS),
    ("node:stream/promises", STREAM_PROMISES_EXPORTS),
    ("node:stream/web", STREAM_WEB_EXPORTS),
    ("node:stream/consumers", STREAM_CONSUMERS_EXPORTS),
    ("node:string_decoder", STRING_DECODER_EXPORTS),
    ("node:querystring", QUERYSTRING_EXPORTS),
    ("node:zlib", ZLIB_EXPORTS),
    ("node:dgram", DGRAM_EXPORTS),
    ("node:net", NET_EXPORTS),
    ("node:tls", TLS_EXPORTS),
    ("node:http", HTTP_EXPORTS),
    ("node:https", HTTPS_EXPORTS),
    #[cfg(feature = "node-http2")]
    ("node:http2", HTTP2_EXPORTS),
    ("node:dns", DNS_EXPORTS),
    ("node:dns/promises", DNS_PROMISES_EXPORTS),
    ("node:tty", TTY_EXPORTS),
    ("node:readline", READLINE_EXPORTS),
    ("node:readline/promises", READLINE_PROMISES_EXPORTS),
    ("node:repl", REPL_EXPORTS),
    ("node:async_hooks", ASYNC_HOOKS_EXPORTS),
    ("node:diagnostics_channel", DIAGNOSTICS_CHANNEL_EXPORTS),
    ("node:perf_hooks", PERF_HOOKS_EXPORTS),
    ("node:module", MODULE_EXPORTS),
    ("node:console", CONSOLE_EXPORTS),
    ("node:constants", CONSTANTS_EXPORTS),
    ("node:v8", V8_EXPORTS),
    ("node:vm", VM_EXPORTS),
    ("node:punycode", PUNYCODE_EXPORTS),
    ("node:test", TEST_EXPORTS),
    ("node:test/reporters", TEST_REPORTERS_EXPORTS),
    #[cfg(feature = "node-sqlite")]
    ("node:sqlite", SQLITE_EXPORTS),
    ("node:sea", SEA_EXPORTS),
    #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
    ("node:quic", QUIC_EXPORTS),
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    ("node:ffi", FFI_EXPORTS),
    ("node:worker_threads", WORKER_THREADS_EXPORTS),
];

fn build_v8_node_bootstrap(allow_web_crypto: bool) -> &'static str {
    static BOOTSTRAP: OnceLock<&'static str> = OnceLock::new();
    static WITHOUT_WEB_CRYPTO: OnceLock<&'static str> = OnceLock::new();
    (if allow_web_crypto { &BOOTSTRAP } else { &WITHOUT_WEB_CRYPTO }).get_or_init(|| {
        let web_fetch_available = cfg!(all(feature = "vael-fetch", not(target_arch = "wasm32")));
        Box::leak(
            format!(
                r#"((promiseHooks) => {{
    const ops = Deno.core.ops;
    const blockedBuiltins = globalThis.__vaelBlockedBuiltins || [];
    const ffiEnabled = globalThis.__vaelFfiEnabled === true;
    delete globalThis.__vaelBlockedBuiltins;
    delete globalThis.__vaelFfiEnabled;
    const refOpPromise = Deno.core.refOpPromise;
    const unrefOpPromise = Deno.core.unrefOpPromise;
    const isSab = Deno.core.isSharedArrayBuffer;
    const fnCallBind = Function.prototype.call.bind(Function.prototype.bind);
    // Captured before user code can replace `Promise` or `Promise.reject`.
    // Timer callback failures must reject through this primitive, not the live binding.
    const __vaelBootPromise = Promise;
    const __vaelBootReject = Function.prototype.call.bind(Promise.reject);
    // No boot-captured `Promise.prototype.then` here (R4): every host
    // reaction attach goes through the species-free
    // `ops.op_node_util_attach_promise_reaction[_derived]` ops, which
    // never consult `promise.constructor[Symbol.species]`.
    // Boot-captured intrinsics for TLS option normalization (M3): the
    // helpers below must not consult tamperable live globals/prototypes.
    const __vaelHasOwn = fnCallBind(Function.prototype.call, Object.prototype.hasOwnProperty);
    const __vaelArrayIsArray = Array.isArray;
    const __vaelObjectKeys = Object.keys;
    const __vaelBootPromiseCtor = Promise;
    const __vaelBootSymbolSpecies = Symbol.species;
    const __vaelGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const __vaelBootPromiseSpeciesDescRaw = __vaelGetOwnPropertyDescriptor(__vaelBootPromiseCtor, __vaelBootSymbolSpecies);
    const __vaelBootPromiseSpeciesDesc = __vaelBootPromiseSpeciesDescRaw ? {{ __proto__: null, get: __vaelBootPromiseSpeciesDescRaw.get, set: undefined, enumerable: __vaelBootPromiseSpeciesDescRaw.enumerable, configurable: true }} : undefined;
    const __vaelBootPromiseProtoCtorDesc = {{ __proto__: null, value: __vaelBootPromiseCtor, writable: true, enumerable: false, configurable: true }};
    const __vaelReflectDeleteProperty = Reflect.deleteProperty;
    const __vaelBootTypeError = TypeError;
    // Normalize a live descriptor into a null-prototype copy carrying
    // only its OWN fields (boot hasOwn), so polluted Object.prototype
    // fields (value/writable/get/...) cannot break defineProperty.
    function __vaelNormalizePropertyDesc(desc) {{
        if (!desc) return desc;
        const out = {{ __proto__: null }};
        if (__vaelHasOwn(desc, "value")) __vaelBootDefineProperty(out, "value", {{ __proto__: null, value: desc.value, writable: true, enumerable: true, configurable: true }});
        if (__vaelHasOwn(desc, "writable")) __vaelBootDefineProperty(out, "writable", {{ __proto__: null, value: desc.writable, writable: true, enumerable: true, configurable: true }});
        if (__vaelHasOwn(desc, "get")) __vaelBootDefineProperty(out, "get", {{ __proto__: null, value: desc.get, writable: true, enumerable: true, configurable: true }});
        if (__vaelHasOwn(desc, "set")) __vaelBootDefineProperty(out, "set", {{ __proto__: null, value: desc.set, writable: true, enumerable: true, configurable: true }});
        if (__vaelHasOwn(desc, "enumerable")) __vaelBootDefineProperty(out, "enumerable", {{ __proto__: null, value: desc.enumerable, writable: true, enumerable: true, configurable: true }});
        if (__vaelHasOwn(desc, "configurable")) __vaelBootDefineProperty(out, "configurable", {{ __proto__: null, value: desc.configurable, writable: true, enumerable: true, configurable: true }});
        return out;
    }}
    // The core op wrapper attaches its internal reaction synchronously
    // inside each async op call, consulting Promise[Symbol.species]
    // and Promise.prototype.constructor. Restore both boot descriptors
    // for that synchronous window (and the caller's immediately after)
    // so a poisoned species getter/subclass cannot hijack or abort
    // internal wire operations. Fail closed before thunk() when a
    // tampered descriptor is non-configurable (cannot be restored).
    function callWithBootPromiseSpecies(thunk) {{
        const savedSpeciesDesc = __vaelNormalizePropertyDesc(__vaelGetOwnPropertyDescriptor(__vaelBootPromiseCtor, __vaelBootSymbolSpecies));
        const savedProtoCtorDesc = __vaelNormalizePropertyDesc(__vaelGetOwnPropertyDescriptor(__vaelBootPromiseCtor.prototype, "constructor"));
        if ((savedSpeciesDesc && savedSpeciesDesc.configurable === false) || (savedProtoCtorDesc && savedProtoCtorDesc.configurable === false)) {{
            throw new __vaelBootTypeError("Promise species/constructor descriptor is not configurable");
        }}
        let speciesInstalled = false;
        let ctorInstalled = false;
        try {{
            if (__vaelBootPromiseSpeciesDesc) {{
                __vaelBootDefineProperty(__vaelBootPromiseCtor, __vaelBootSymbolSpecies, __vaelBootPromiseSpeciesDesc);
                speciesInstalled = true;
            }}
            __vaelBootDefineProperty(__vaelBootPromiseCtor.prototype, "constructor", __vaelBootPromiseProtoCtorDesc);
            ctorInstalled = true;
            return thunk();
        }} finally {{
            if (speciesInstalled) {{
                try {{
                    if (savedSpeciesDesc) __vaelBootDefineProperty(__vaelBootPromiseCtor, __vaelBootSymbolSpecies, savedSpeciesDesc);
                    else __vaelReflectDeleteProperty(__vaelBootPromiseCtor, __vaelBootSymbolSpecies);
                }} catch {{}}
            }}
            if (ctorInstalled) {{
                try {{
                    if (savedProtoCtorDesc) __vaelBootDefineProperty(__vaelBootPromiseCtor.prototype, "constructor", savedProtoCtorDesc);
                    else __vaelReflectDeleteProperty(__vaelBootPromiseCtor.prototype, "constructor");
                }} catch {{}}
            }}
        }}
    }}
    const __vaelIsView = fnCallBind(Function.prototype.call, ArrayBuffer.isView);
    const __vaelUint8Array = Uint8Array;
    const __vaelBootDefineProperty = Object.defineProperty;
    const taProto = Object.getPrototypeOf(Uint8Array.prototype);
    const getTaBuffer = fnCallBind(
        Function.prototype.call,
        Object.getOwnPropertyDescriptor(taProto, "buffer").get,
    );
    const getDvBuffer = fnCallBind(
        Function.prototype.call,
        Object.getOwnPropertyDescriptor(DataView.prototype, "buffer").get,
    );
    const __vaelTaByteOffset = fnCallBind(Function.prototype.call, Object.getOwnPropertyDescriptor(taProto, "byteOffset").get);
    const __vaelTaByteLength = fnCallBind(Function.prototype.call, Object.getOwnPropertyDescriptor(taProto, "byteLength").get);
    const __vaelDvByteOffset = fnCallBind(Function.prototype.call, Object.getOwnPropertyDescriptor(DataView.prototype, "byteOffset").get);
    const __vaelDvByteLength = fnCallBind(Function.prototype.call, Object.getOwnPropertyDescriptor(DataView.prototype, "byteLength").get);
    const weakMapGet = fnCallBind(Function.prototype.call, WeakMap.prototype.get);
    const weakMapSet = fnCallBind(Function.prototype.call, WeakMap.prototype.set);
    // R3-M1: boot-captured Map/Set/Number primordials. Timer, watcher,
    // and child-ref tracking must NEVER invoke live `.get`/`.set`/
    // `.delete`/`.add`/Number.isInteger on user-mutable prototypes.
    const mapGet = fnCallBind(Function.prototype.call, Map.prototype.get);
    const mapSet = fnCallBind(Function.prototype.call, Map.prototype.set);
    const mapDelete = fnCallBind(Function.prototype.call, Map.prototype.delete);
    const setAdd = fnCallBind(Function.prototype.call, Set.prototype.add);
    const setDelete = fnCallBind(Function.prototype.call, Set.prototype.delete);
    const setHas = fnCallBind(Function.prototype.call, Set.prototype.has);
    const setClear = fnCallBind(Function.prototype.call, Set.prototype.clear);
    // R3-M2: boot-captured constructors + `Set.prototype.forEach` so
    // child-ref tracking and `childExecFileAsync` never invoke live
    // `Set`/`Number`/`Uint8Array` bindings or iterate a live Set.
    const NativeSet = Set;
    const setForEach = fnCallBind(Function.prototype.call, Set.prototype.forEach);
    const NativeUint8Array = Uint8Array;
    const NativeNumber = Number;
    const numberIsInteger = Number.isInteger;
    const getBackingBuffer = (v) => {{
        try {{ return getTaBuffer(v); }} catch {{}}
        try {{ return getDvBuffer(v); }} catch {{}}
        return undefined;
    }};

    const rejectSab = (v) => {{
        if (v !== null && v !== undefined && typeof v === "object") {{
            if (isSab(v)) {{
                throw new TypeError("SharedArrayBuffer-backed inputs are not supported");
            }}
            const buf = getBackingBuffer(v);
            if (buf !== undefined && isSab(buf)) {{
                throw new TypeError("SharedArrayBuffer-backed inputs are not supported");
            }}
            ops.op_node_reject_sab(v);
        }}
        return v;
    }};

    const activeTimers = new Map();
    async function reportTimerCallbackFailure(err) {{
        let holdId = 0;
        let reported = false;
        try {{
            holdId = ops.op_node_timer_create();
            const hold = ops.op_node_timer_wait(holdId, 0);
            __vaelBootReject(__vaelBootPromise, err);
            reported = true;
            await hold;
        }} catch (_holdErr) {{
            if (!reported) __vaelBootReject(__vaelBootPromise, err);
        }} finally {{
            if (holdId) ops.op_node_timer_cancel(holdId);
        }}
    }}
    function startTimer(delayMs, isRepeat, cb) {{
        const id = ops.op_node_timer_create();
        const entry = {{ cancelled: false, hasRef: true, promise: null }};
        try {{
            mapSet(activeTimers, id, entry);
        }} catch (err) {{
            // R3-M1: never leak the native slot if registration fails.
            ops.op_node_timer_cancel(id);
            throw err;
        }}
        (async () => {{
            try {{
                let waitPromise = ops.op_node_timer_wait(id, delayMs);
                entry.promise = waitPromise;
                if (!entry.hasRef) {{
                    unrefOpPromise(waitPromise);
                }}
                while (!entry.cancelled) {{
                    const fired = await waitPromise;
                    if (!fired || entry.cancelled) {{
                        break;
                    }}
                    if (!isRepeat) {{
                        entry.cancelled = true;
                        mapDelete(activeTimers, id);
                        ops.op_node_timer_cancel(id);
                    }} else {{
                        // NTIM-18: pre-schedule the next tick BEFORE invoking
                        // the callback so the period is `delayMs` (like Node
                        // and Lite), not `delayMs + callback duration`.
                        waitPromise = ops.op_node_timer_wait(id, delayMs);
                        entry.promise = waitPromise;
                        if (!entry.hasRef) {{
                            unrefOpPromise(waitPromise);
                        }}
                    }}
                    try {{
                        cb();
                    }} catch (err) {{
                        // The wait op has already resolved, so eventLoopHasMoreWork()
                        // can report idle before V8 queues this rejection. Hold a
                        // ref'd 0ms op across the bootstrap-captured reject so
                        // vael:test settle cannot return before the rejection is dispatched.
                        await reportTimerCallbackFailure(err);
                        // SEC-L1: reaching this bootstrap catch means the
                        // throw was UNHANDLED (timers.js handled throws go
                        // to `uncaughtException` and keep ticking per
                        // NTIM-15; a throwing listener also lands here).
                        // Stop the repeating interval cleanly instead of
                        // looping (and rejecting) forever.
                        if (isRepeat) {{
                            entry.cancelled = true;
                            mapDelete(activeTimers, id);
                            ops.op_node_timer_cancel(id);
                            break;
                        }}
                        if (entry.cancelled) {{
                            break;
                        }}
                    }}
                    if (!isRepeat) {{
                        break;
                    }}
                }}
            }} finally {{
                entry.cancelled = true;
                mapDelete(activeTimers, id);
                ops.op_node_timer_cancel(id);
            }}
        }})();
        return id;
    }}
    // NTIM-05: immediates share one 0ms host wait per batch instead of a
    // Tokio timer + promise per immediate. Each immediate still owns a
    // host-table id (allocation only) for cancel/ref/unref targeting.
    const immediateQueue = [];
    let immediateDrainPromise = null;
    // SEC-H5: O(1) counters replace the per-call `immediateQueue.some(...)`
    // O(N) scans (tombstone O(N^2) DoS); the queue is compacted whenever
    // tombstones dominate so create/cancel churn stays O(1) memory.
    let refedImmediateCount = 0;
    let activeImmediateCount = 0;
    let immediateDraining = false;
    function compactImmediateQueue() {{
        if (immediateQueue.length <= activeImmediateCount * 2) return;
        let write = 0;
        for (let read = 0; read < immediateQueue.length; read++) {{
            const item = immediateQueue[read];
            if (!item.entry.cancelled) {{
                // R3-M2: define the slot directly so a polluted
                // `Array.prototype[0]` setter cannot intercept the write.
                __vaelBootDefineProperty(immediateQueue, write, {{ __proto__: null, value: item, writable: true, enumerable: true, configurable: true }});
                write++;
            }}
        }}
        immediateQueue.length = write;
    }}
    function updateImmediateDrainRef() {{
        if (immediateDrainPromise === null) return;
        if (refedImmediateCount > 0) {{
            refOpPromise(immediateDrainPromise);
        }} else {{
            unrefOpPromise(immediateDrainPromise);
        }}
    }}
    async function drainImmediateBatch() {{
        // SEC-L2: re-entry guard — a concurrent drain must never reorder
        // FIFO callbacks; the running drain picks up the remainder at
        // its tail check below.
        if (immediateDraining) return;
        immediateDraining = true;
        try {{
            // R5-L1: copy into a fresh array explicitly instead of
            // `Array.prototype.splice`, which would consult
            // `Array[Symbol.species]` (guest-poisonable: a throwing
            // getter must not steal internal records or wedge the queue).
            const batch = [];
            for (let i = 0; i < immediateQueue.length; i++) {{
                __vaelBootDefineProperty(batch, i, {{ __proto__: null, value: immediateQueue[i], writable: true, enumerable: true, configurable: true }});
            }}
            immediateQueue.length = 0;
            for (let i = 0; i < batch.length; i++) {{
                const item = batch[i];
                if (item.entry.cancelled) {{
                    continue;
                }}
                item.entry.cancelled = true;
                activeImmediateCount--;
                if (item.entry.hasRef) refedImmediateCount--;
                mapDelete(activeTimers, item.id);
                ops.op_node_timer_cancel(item.id);
                try {{
                    item.cb();
                }} catch (err) {{
                    await reportTimerCallbackFailure(err);
                }}
            }}
        }} finally {{
            immediateDraining = false;
        }}
        if (immediateQueue.length > 0) {{
            scheduleImmediateDrain();
        }}
    }}
    function scheduleImmediateDrain() {{
        if (immediateDrainPromise !== null) {{
            updateImmediateDrainRef();
            return;
        }}
        const holdId = ops.op_node_timer_create();
        const p = ops.op_node_timer_wait(holdId, 0);
        immediateDrainPromise = p;
        // SEC-M3: shield the hold promise so a poisoned
        // `Object.prototype.then`/`constructor` cannot hijack settlement.
        __vaelBootDefineProperty(p, "constructor", {{ __proto__: null, value: undefined, writable: true, configurable: true }});
        if (refedImmediateCount <= 0) {{
            unrefOpPromise(p);
        }}
        // Species-free reaction attach: `op_node_timer_wait` resolves a
        // bool and never rejects in practice; the rejection handler
        // only clears the drain hold without draining.
        ops.op_node_util_attach_promise_reaction(p, (fired) => {{
            ops.op_node_timer_cancel(holdId);
            immediateDrainPromise = null;
            if (fired) {{
                drainImmediateBatch();
            }}
        }}, () => {{
            ops.op_node_timer_cancel(holdId);
            immediateDrainPromise = null;
        }});
    }}
    function startImmediate(cb) {{
        const id = ops.op_node_timer_create();
        // R3-M2: the rollback `try` opens IMMEDIATELY after the native
        // slot allocation, so even `compactImmediateQueue()` (or the
        // drain-hold allocation at the 4096-slot cap) throwing cannot
        // leak the just-created timer slot.
        let entry = null;
        let counted = false;
        try {{
            entry = {{ cancelled: false, hasRef: true, promise: null, queued: true }};
            mapSet(activeTimers, id, entry);
            activeImmediateCount++;
            refedImmediateCount++;
            counted = true;
            __vaelBootDefineProperty(immediateQueue, immediateQueue.length, {{ __proto__: null, value: {{ id, cb, entry }}, writable: true, enumerable: true, configurable: true }});
            compactImmediateQueue();
            scheduleImmediateDrain();
        }} catch (err) {{
            if (entry !== null) {{
                entry.cancelled = true;
                if (counted) {{
                    activeImmediateCount--;
                    refedImmediateCount--;
                }}
                mapDelete(activeTimers, id);
            }}
            ops.op_node_timer_cancel(id);
            if (entry !== null) {{
                try {{ compactImmediateQueue(); }} catch {{}}
            }}
            throw err;
        }}
        return id;
    }}

    function timerCancel(id) {{
        const numId = typeof id === "string" ? NativeNumber(id) : id;
        if (!numberIsInteger(numId) || numId <= 0 || numId > 0x7fffffff) return;
        const entry = mapGet(activeTimers, numId);
        if (entry) {{
            if (entry.queued && !entry.cancelled) {{
                activeImmediateCount--;
                if (entry.hasRef) refedImmediateCount--;
            }}
            entry.cancelled = true;
            mapDelete(activeTimers, numId);
        }}
        ops.op_node_timer_cancel(numId);
        if (entry && entry.queued) {{
            compactImmediateQueue();
        }}
        updateImmediateDrainRef();
    }}

    function timerRef(id) {{
        const entry = mapGet(activeTimers, id);
        if (entry && !entry.cancelled) {{
            if (entry.queued) {{
                if (!entry.hasRef) refedImmediateCount++;
                entry.hasRef = true;
                updateImmediateDrainRef();
            }} else {{
                entry.hasRef = true;
                if (entry.promise !== null) {{
                    refOpPromise(entry.promise);
                }}
            }}
        }}
    }}

    function timerUnref(id) {{
        const entry = mapGet(activeTimers, id);
        if (entry && !entry.cancelled) {{
            if (entry.queued) {{
                if (entry.hasRef) refedImmediateCount--;
                entry.hasRef = false;
                updateImmediateDrainRef();
            }} else {{
                entry.hasRef = false;
                if (entry.promise !== null) {{
                    unrefOpPromise(entry.promise);
                }}
            }}
        }}
    }}

    const activeWatchers = new Map();
    function fsWatch(targetPath, opts, onEvent) {{
        const persistent = opts?.persistent !== false;
        const recursive = Boolean(opts?.recursive);
        const id = ops.op_node_fs_watch_create(targetPath, recursive);
        const entry = {{ closed: false, hasRef: persistent, promise: null }};
        mapSet(activeWatchers, id, entry);
        (async () => {{
            try {{
                while (!entry.closed) {{
                    const p = ops.op_node_fs_watch_poll(id);
                    entry.promise = p;
                    if (!entry.hasRef) {{
                        unrefOpPromise(p);
                    }}
                    let events;
                    try {{
                        events = await p;
                    }} catch (err) {{
                        if (!entry.closed) {{
                            entry.closed = true;
                            mapDelete(activeWatchers, id);
                            ops.op_node_fs_watch_close(id);
                            onEvent(undefined, undefined, err);
                        }}
                        return;
                    }}
                    if (events === null || events === undefined || entry.closed) {{
                        return;
                    }}
                    for (let i = 0; i < events.length; i++) {{
                        if (entry.closed) return;
                        const ev = events[i];
                        onEvent(ev.eventType, ev.filename, undefined);
                    }}
                }}
            }} finally {{
                if (!entry.closed) {{
                    entry.closed = true;
                    mapDelete(activeWatchers, id);
                    ops.op_node_fs_watch_close(id);
                }}
            }}
        }})();
        return id;
    }}

    function fsWatchClose(id) {{
        const entry = mapGet(activeWatchers, id);
        if (entry) {{
            entry.closed = true;
            mapDelete(activeWatchers, id);
        }}
        ops.op_node_fs_watch_close(id);
    }}

    function fsWatchRef(id) {{
        const entry = mapGet(activeWatchers, id);
        if (entry && !entry.closed) {{
            entry.hasRef = true;
            if (entry.promise !== null) refOpPromise(entry.promise);
        }}
    }}

    function fsWatchUnref(id) {{
        const entry = mapGet(activeWatchers, id);
        if (entry && !entry.closed) {{
            entry.hasRef = false;
            if (entry.promise !== null) unrefOpPromise(entry.promise);
        }}
    }}

    const toPemString = (val) => {{
        if (typeof val === "string") return val;
        if (val !== null && typeof val === "object" && __vaelIsView(undefined, val)) {{
            const bytes = rejectSab(val);
            let buffer;
            let offset;
            let length;
            try {{
                buffer = getTaBuffer(bytes);
                offset = __vaelTaByteOffset(bytes);
                length = __vaelTaByteLength(bytes);
            }} catch {{
                buffer = getDvBuffer(bytes);
                offset = __vaelDvByteOffset(bytes);
                length = __vaelDvByteLength(bytes);
            }}
            const slice = new __vaelUint8Array(buffer, offset, length);
            return ops.op_node_buffer_encode(slice, "utf8");
        }}
        return val;
    }};
    const toPemOrArray = (val) => {{
        if (val === undefined || val === null) return undefined;
        if (__vaelArrayIsArray(val)) {{
            const out = [];
            for (let i = 0; i < val.length; i++) {{
                __vaelBootDefineProperty(out, i, {{ __proto__: null, value: toPemString(val[i]), writable: true, enumerable: true, configurable: true }});
            }}
            return out;
        }}
        return toPemString(val);
    }};
    const normalizeTlsOpts = (opts) => {{
        if (!opts || typeof opts !== "object") return {{ __proto__: null }};
        const out = {{ __proto__: null, ...opts }};
        // Own-property lookups only, via the boot-captured hasOwn (M3): a
        // polluted Object.prototype must not inject TLS material into an
        // options bag that never carried it. Each value is read once.
        const ca = __vaelHasOwn(out, "ca") ? out.ca : undefined;
        if (ca !== undefined) out.ca = toPemOrArray(ca);
        const cert = __vaelHasOwn(out, "cert") ? out.cert : undefined;
        if (cert !== undefined) out.cert = toPemOrArray(cert);
        const key = __vaelHasOwn(out, "key") ? out.key : undefined;
        if (key !== undefined && key !== null) out.key = toPemString(key);
        // M6: Buffer certs/keys inside per-SNI contexts get the same
        // normalization (fresh copies, so scrubbing below is complete).
        const sniContexts = __vaelHasOwn(out, "sniContexts") ? out.sniContexts : undefined;
        if (__vaelArrayIsArray(sniContexts)) {{
            const mappedContexts = [];
            for (let ctxIndex = 0; ctxIndex < sniContexts.length; ctxIndex++) {{
                const ctx = sniContexts[ctxIndex];
                let mappedCtx = ctx;
                if (ctx && typeof ctx === "object") {{
                    mappedCtx = {{ __proto__: null, ...ctx }};
                    const ctxCert = __vaelHasOwn(mappedCtx, "cert") ? mappedCtx.cert : undefined;
                    if (ctxCert !== undefined) mappedCtx.cert = toPemOrArray(ctxCert);
                    const ctxKey = __vaelHasOwn(mappedCtx, "key") ? mappedCtx.key : undefined;
                    if (ctxKey !== undefined && ctxKey !== null) mappedCtx.key = toPemString(ctxKey);
                }}
                __vaelBootDefineProperty(mappedContexts, ctxIndex, {{ __proto__: null, value: mappedCtx, writable: true, enumerable: true, configurable: true }});
            }}
            out.sniContexts = mappedContexts;
        }}
        return out;
    }};
    const callWithScrubbedTlsOpts = (opts, invoke) => {{
        const normalized = normalizeTlsOpts(opts);
        try {{ return invoke(normalized); }} finally {{
            normalized.key = undefined;
            normalized.passphrase = undefined;
            normalized.ca = undefined;
            normalized.cert = undefined;
            normalized.sniContexts = undefined;
        }}
    }};
    const childRefStates = new Map();
    function childRefState(id) {{
        let entry = mapGet(childRefStates, id);
        if (!entry) {{
            entry = {{ hasRef: true, pending: new NativeSet() }};
            mapSet(childRefStates, id, entry);
        }}
        return entry;
    }}
    function trackChildPromise(id, promise) {{
        const entry = childRefState(id);
        setAdd(entry.pending, promise);
        if (!entry.hasRef) unrefOpPromise(promise);
        const drop = () => setDelete(entry.pending, promise);
        // Species-free reaction attach (R4): the caller ignores the
        // derived promise and receives the original, so the
        // fire-and-forget op is correct here - `Promise.prototype.then`
        // would consult `promise.constructor[Symbol.species]`.
        ops.op_node_util_attach_promise_reaction(promise, drop, drop);
        return promise;
    }}
    function refTrackedRead(op) {{
        const states = new Map();
        const get = (id) => {{
            let entry = mapGet(states, id);
            if (!entry) {{
                entry = {{ hasRef: true, pending: new NativeSet() }};
                mapSet(states, id, entry);
            }}
            return entry;
        }};
        return {{
            read(id) {{
                const entry = get(id);
                const promise = op(id);
                if (!entry.hasRef) unrefOpPromise(promise);
                setAdd(entry.pending, promise);
                const drop = () => setDelete(entry.pending, promise);
                // Species-free reaction attach (R4): the caller ignores
                // the derived promise and receives the original tracked
                // read promise, so the fire-and-forget op preserves the
                // cleanup semantics without consulting
                // `Promise[Symbol.species]`.
                ops.op_node_util_attach_promise_reaction(promise, drop, drop);
                return promise;
            }},
            setRef(id, refed) {{
                const entry = get(id);
                entry.hasRef = refed;
                setForEach(entry.pending, (promise) => {{
                    if (refed) refOpPromise(promise);
                    else unrefOpPromise(promise);
                }});
            }},
            clear(id) {{ mapDelete(states, id); }},
        }};
    }}
    const tcpReads = refTrackedRead(ops.op_node_net_socket_read);
    const tcpAccepts = refTrackedRead(ops.op_node_net_server_accept);
    const tlsReads = refTrackedRead(ops.op_node_tls_read);
    const tlsAccepts = refTrackedRead(ops.op_node_tls_accept);

    const host = {{
        isV8: true,
        promiseHooks,
        blockedBuiltins: blockedBuiltins,
        nodeTestManaged: ops.op_node_test_managed,
        nodeTestOnEntryDone: ops.op_node_test_on_entry_done,
        nodeTestRegister: ((vael, options) => (name, fn) =>
            vael.getBuiltInModule("vael:test").test(name, fn, options))(
                globalThis.Vael, {{ __proto__: null, [Symbol.for("vael.internal.nodeTestResult")]: true }}),
        v8Heap: ops.op_node_v8_heap,
        vmCheck: ops.op_node_vm_check,
        stripTypeScriptTypes: (code, sourceUrl) => ops.op_node_module_strip_types(code, sourceUrl),
        vmRun: ops.op_node_vm_run,
        vmCompileFunction: ops.op_node_vm_compile_function,
        vmCall: ops.op_node_vm_call,
        seaIsSea: ops.op_node_sea_is_sea,
        seaGetAssetKeys: ops.op_node_sea_get_asset_keys,
        seaAssetLength: ops.op_node_sea_asset_length,
        seaGetRawAsset: (key) => {{
            const asset = ops.op_node_sea_get_raw_asset(key);
            return asset.found ? asset.bytes : null;
        }},
        hasQuic: {quic_enabled},
        quicListen: {quic_enabled} ? (options) => ops.op_node_quic_listen(options) : undefined,
        quicListenOn: {quic_enabled} ? (id, options) => ops.op_node_quic_listen_on(id, options) : undefined,
        quicConnect: {quic_enabled} ? (address, options) => ops.op_node_quic_connect(address, options) : undefined,
        quicConnectOn: {quic_enabled} ? (id, address, options) => ops.op_node_quic_connect_on(id, address, options) : undefined,
        quicEvent: {quic_enabled} ? (id) => ops.op_node_quic_event(id) : undefined,
        quicOpenStream: {quic_enabled} ? (id, bidi) => ops.op_node_quic_open_stream(id, bidi) : undefined,
        quicWrite: {quic_enabled} ? (id, stream, data) => ops.op_node_quic_write(id, stream, data) : undefined,
        quicEnd: {quic_enabled} ? (id, stream) => ops.op_node_quic_end(id, stream) : undefined,
        quicRead: {quic_enabled} ? (id, stream, max) => ops.op_node_quic_read(id, stream, max) : undefined,
        quicReset: {quic_enabled} ? (id, stream, code) => ops.op_node_quic_reset(id, stream, code) : undefined,
        quicStopSending: {quic_enabled} ? (id, stream, code) => ops.op_node_quic_stop_sending(id, stream, code) : undefined,
        quicSendDatagram: {quic_enabled} ? (id, data) => ops.op_node_quic_send_datagram(id, data) : undefined,
        quicSessionClose: {quic_enabled} ? (id, code, reason) => ops.op_node_quic_session_close(id, code, reason) : undefined,
        quicSessionDestroy: {quic_enabled} ? (id) => ops.op_node_quic_session_destroy(id) : undefined,
        quicEndpointClose: {quic_enabled} ? (id) => ops.op_node_quic_endpoint_close(id) : undefined,
        quicEndpointDestroy: {quic_enabled} ? (id) => ops.op_node_quic_endpoint_destroy(id) : undefined,
        quicStats: {quic_enabled} ? (id, session) => ops.op_node_quic_stats(id, session) : undefined,
        v8Spaces: ops.op_node_v8_spaces,
        v8Code: ops.op_node_v8_code,
        v8Writer: ops.op_node_v8_writer,
        v8Reader: (bytes, prototype) => ops.op_node_v8_reader(bytes, prototype),
        workerBroadcastMode: "value",
        workerBroadcastSubscribe: (name) => ops.op_vael_broadcast_subscribe(name),
        workerBroadcastHasRemote: (name) => ops.op_vael_broadcast_has_remote(name),
        workerBroadcastPost: (name, id, value) => ops.op_vael_broadcast_post(name, id, value),
        workerBroadcastNext: (id) => ops.op_vael_broadcast_next(id),
        workerBroadcastReceive: (id) => ops.op_vael_broadcast_receive(id),
        workerBroadcastClose: (name, id) => ops.op_vael_broadcast_close(id),
        v8Clone: ops.op_node_v8_clone,
        sqlite: ops.op_node_sqlite,
        sqliteOpen: ops.op_node_sqlite_open,
        sqliteFunction: ops.op_node_sqlite_function,
        sqliteAggregate: ops.op_node_sqlite_aggregate,
        sqliteAuthorizer: ops.op_node_sqlite_authorizer,
        sqliteBackup: ops.op_node_sqlite_backup,
        hasTimers: true,
        hasFsPromises: true,
        hasAsyncZlib: true,
        hasAsyncCrypto: true,
        refOpPromise,
        unrefOpPromise,
        pathInfo: ops.op_node_path_info,
        pathJoin: ops.op_node_path_join,
        pathResolve: ops.op_node_path_resolve,
        pathNormalize: ops.op_node_path_normalize,
        pathRelative: ops.op_node_path_relative,
        pathDirname: ops.op_node_path_dirname,
        pathBasename: ops.op_node_path_basename,
        pathExtname: ops.op_node_path_extname,
        pathParse: ops.op_node_path_parse,
        pathFormat: ops.op_node_path_format,
        pathIsAbsolute: ops.op_node_path_is_absolute,
        pathMatchesGlob: ops.op_node_path_matches_glob,
        pathToNamespacedPath: ops.op_node_path_to_namespaced_path,
        osInfo: ops.op_node_os_info,
        osHomedir: ops.op_node_os_homedir,
        osTmpdir: ops.op_node_os_tmpdir,
        osHostname: ops.op_node_os_hostname,
        osAvailableParallelism: ops.op_node_os_available_parallelism,
        navigatorUserAgent: {navigator_user_agent:?},
        osRelease: ops.op_node_os_release,
        osDevNull: ops.op_node_os_dev_null,
        osUserInfo: ops.op_node_os_user_info,
        osNetworkInterfaces: ops.op_node_os_network_interfaces,
        osCpus: ops.op_node_os_cpus,
        osTotalmem: ops.op_node_os_totalmem,
        osFreemem: ops.op_node_os_freemem,
        osAvailableMemory: ops.op_node_os_available_memory,
        osUptime: ops.op_node_os_uptime,
        osLoadavg: ops.op_node_os_loadavg,
        osVersion: ops.op_node_os_version,
        osGetPriority: ops.op_node_os_get_priority,
        osSetPriority: ops.op_node_os_set_priority,
        processInfo: ops.op_node_process_info,
        nativeOpen: ops.op_vael_native_open,
        processExecPath: ops.op_node_process_exec_path,
        processWriteStdout: ops.op_node_process_write_stdout,
        processWriteStderr: ops.op_node_process_write_stderr,
        processCwd: ops.op_node_process_cwd,
        processChdir: ops.op_node_process_chdir,
        processEnvGet: ops.op_node_process_env_get,
        processEnvGetOne: ops.op_node_process_env_get_one,
        processEnvGate: ops.op_node_process_env_gate,
        processEnvListGate: ops.op_node_process_env_list_gate,
        processEnvSet: ops.op_node_process_env_set,
        processEnvDelete: ops.op_node_process_env_delete,
        processEnvEntries: ops.op_node_process_env_entries,
        processHrtimeNanos: ops.op_node_process_hrtime_nanos,
        processHrtimeMs: ops.op_node_process_hrtime_millis,
        processEventLoopIdleMs: ops.op_node_process_event_loop_idle_millis,
        processEpochMs: ops.op_node_process_epoch_millis,
        processGetuid: ops.op_node_process_getuid,
        processGeteuid: ops.op_node_process_geteuid,
        processGetgid: ops.op_node_process_getgid,
        processGetegid: ops.op_node_process_getegid,
        processGetgroups: ops.op_node_process_getgroups,
        processGetExitCode: ops.op_node_process_get_exit_code,
        processSetExitCode: ops.op_node_process_set_exit_code,
        processExit: ops.op_node_process_exit,
        processHrtimeParts: ops.op_node_process_hrtime_parts,
        processEnvVersion: ops.op_node_process_env_version,
        processPpid: ops.op_node_process_ppid,
        processUmask: ops.op_node_process_umask,
        processKill: ops.op_node_process_kill,
        processSetuid: ops.op_node_process_setuid,
        processSetuidByName: ops.op_node_process_setuid_by_name,
        processSeteuid: ops.op_node_process_seteuid,
        processSetgid: ops.op_node_process_setgid,
        processSetgidByName: ops.op_node_process_setgid_by_name,
        processSetegid: ops.op_node_process_setegid,
        processSetgroups: ops.op_node_process_setgroups,
        processInitgroups: ops.op_node_process_initgroups,
        processResourceUsage: ops.op_node_process_resource_usage,
        processRss: ops.op_node_process_rss,
        processAbort: ops.op_node_process_abort,
        processThreadCpuUsage: ops.op_node_process_thread_cpu_usage,
        processConstrainedMemory: ops.op_node_process_constrained_memory,
        processReadStdin: ops.op_node_process_read_stdin,
        processWriteStdoutString: ops.op_node_process_write_stdout_string,
        processWriteStderrString: ops.op_node_process_write_stderr_string,
        processRegisterLifecycle: ops.op_node_process_register_lifecycle,
        processSignalSubscribe: ops.op_node_process_signal_subscribe,
        processSignalUnsubscribe: ops.op_node_process_signal_unsubscribe,
        bufferEncode: ops.op_node_buffer_encode,
        bufferEncodeUtf16: ops.op_node_buffer_encode_utf16,
        bufferCompare: ops.op_node_buffer_compare,
        bufferDecode: ops.op_node_buffer_decode,
        bufferDecodeBase64Bounded: ops.op_node_buffer_decode_base64_bounded,
        bufferByteLength: ops.op_node_buffer_byte_length,
        bufferIsUtf8: ops.op_node_buffer_is_utf8,
        bufferIsAscii: ops.op_node_buffer_is_ascii,
        urlFileToPath: ops.op_node_url_file_to_path,
        urlFileToPathBuffer: ops.op_node_url_file_to_path_buffer,
        urlPathToFile: ops.op_node_url_path_to_file,
        urlDomainToAscii: ops.op_node_url_domain_to_ascii,
        urlDomainToUnicode: ops.op_node_url_domain_to_unicode,
        fsIsNpmPath: ops.op_node_fs_is_npm_path,
        fsPermissionGate: ops.op_node_fs_permission_gate,
        fsPermissionGateFd: ops.op_node_fs_permission_gate_fd,
        fsNpmRead: ops.op_node_fs_npm_read,
        fsNpmReadAsync: ops.op_node_fs_npm_read_async,
        fsNpmStat: ops.op_node_fs_npm_stat,
        fsNpmReaddir: ops.op_node_fs_npm_readdir,
        fsReadFileSync: ops.op_node_fs_read_file_sync,
        fsWriteFileSync: ops.op_node_fs_write_file_sync,
        fsExistsSync: ops.op_node_fs_exists_sync,
        fsStatSync: ops.op_node_fs_stat_sync,
        fsReaddirSync: ops.op_node_fs_readdir_sync,
        fsReaddirRecursiveSync: ops.op_node_fs_readdir_recursive_sync,
        fsUtimesSync: ops.op_node_fs_utimes_sync,
        fsMkdirSync: ops.op_node_fs_mkdir_sync,
        fsRmSync: ops.op_node_fs_rm_sync,
        fsUnlinkSync: ops.op_node_fs_unlink_sync,
        fsRenameSync: ops.op_node_fs_rename_sync,
        fsCopyFileSync: ops.op_node_fs_copy_file_sync,
        fsRealpathSync: ops.op_node_fs_realpath_sync,
        fsMkdtempSync: ops.op_node_fs_mkdtemp_sync,
        fsMkstempSync: ops.op_node_fs_mkstemp_sync,
        fsOpenConstants: ops.op_node_fs_open_constants,
        fsOpenSync: ops.op_node_fs_open_sync,
        fsReadSync: ops.op_node_fs_read_sync,
        fsWriteSync: ops.op_node_fs_write_sync,
        fsCloseSync: ops.op_node_fs_close_sync,
        fsFstatSync: ops.op_node_fs_fstat_sync,
        fsFsyncSync: ops.op_node_fs_fsync_sync,
        fsFtruncateSync: ops.op_node_fs_ftruncate_sync,
        fsTruncateSync: ops.op_node_fs_truncate_sync,
        fsAccessSync: ops.op_node_fs_access_sync,
        fsSymlinkSync: ops.op_node_fs_symlink_sync,
        fsReadlinkSync: ops.op_node_fs_readlink_sync,
        fsChmodSync: ops.op_node_fs_chmod_sync,
        fsCpSync: ops.op_node_fs_cp_sync,
        fsReadFileAsync: ops.op_node_fs_read_file_async,
        fsWriteFileAsync: (path, data, append, mode, opts) => ops.op_node_fs_write_file_async(path, rejectSab(data), append, mode, opts),
        fsStatAsync: ops.op_node_fs_stat_async,
        fsReaddirAsync: ops.op_node_fs_readdir_async,
        fsReaddirRecursiveAsync: ops.op_node_fs_readdir_recursive_async,
        fsUtimesAsync: ops.op_node_fs_utimes_async,
        fsMkdirAsync: ops.op_node_fs_mkdir_async,
        fsRmAsync: ops.op_node_fs_rm_async,
        fsUnlinkAsync: ops.op_node_fs_unlink_async,
        fsRenameAsync: ops.op_node_fs_rename_async,
        fsCopyFileAsync: ops.op_node_fs_copy_file_async,
        fsRealpathAsync: ops.op_node_fs_realpath_async,
        fsMkdtempAsync: ops.op_node_fs_mkdtemp_async,
        fsMkstempAsync: ops.op_node_fs_mkstemp_async,
        fsOpenAsync: (path, flags, mode) => {{
            if (typeof flags === "string") {{
                return ops.op_node_fs_open_async(path, flags, null, mode);
            }}
            if (typeof flags === "number") {{
                return ops.op_node_fs_open_async(path, null, flags, mode);
            }}
            throw new TypeError("flags must be a string or non-negative integer");
        }},
        fsReadAsync: (fd, targetView, pos, bigPos) => {{
            const len = ops.op_node_fs_read_target_len(rejectSab(targetView));
            const dataPromise = ops.op_node_fs_read_async(fd, len, pos, bigPos);
            // Shield BEFORE chaining (SEC-M1): a throwing
            // `Promise[Symbol.species]` / `Promise.prototype.constructor`
            // getter must not abort synchronously and leak the parked
            // read bytes.
            try {{ __vaelBootDefineProperty(dataPromise, "constructor", {{ __proto__: null, value: undefined, writable: true, configurable: true }}); }} catch {{}}
            // Species-free derived chaining (never `await`): thenable
            // assimilation would consult a polluted
            // `Object.prototype.then`, and `Promise.prototype.then`
            // would consult `Promise[Symbol.species]`. The derived op
            // returns the caller-owned promise; rethrowing in the
            // rejection handler propagates the original rejection to
            // it exactly as a bare `.then(onFulfilled)` would.
            return ops.op_node_util_attach_promise_reaction_derived(
                dataPromise,
                (resultId) => ops.op_node_fs_read_store(targetView, resultId),
                (__vaelErr) => {{ throw __vaelErr; }},
            );
        }},
        fsWriteAsync: (fd, dataView, pos, bigPos) => ops.op_node_fs_write_async(fd, rejectSab(dataView), pos, bigPos),
        fsCloseAsync: ops.op_node_fs_close_async,
        fsFstatAsync: ops.op_node_fs_fstat_async,
        fsFsyncAsync: ops.op_node_fs_fsync_async,
        fsFdatasyncAsync: ops.op_node_fs_fdatasync_async,
        fsFtruncateAsync: ops.op_node_fs_ftruncate_async,
        fsFchmodAsync: ops.op_node_fs_fchmod_async,
        fsTruncateAsync: ops.op_node_fs_truncate_async,
        fsAccessAsync: ops.op_node_fs_access_async,
        fsSymlinkAsync: ops.op_node_fs_symlink_async,
        fsReadlinkAsync: ops.op_node_fs_readlink_async,
        fsChmodAsync: ops.op_node_fs_chmod_async,
        fsCpAsync: ops.op_node_fs_cp_async,
        fsLinkSync: ops.op_node_fs_link_sync,
        fsLinkAsync: ops.op_node_fs_link_async,
        fsChownSync: ops.op_node_fs_chown_sync,
        fsChownAsync: ops.op_node_fs_chown_async,
        fsLchownSync: ops.op_node_fs_lchown_sync,
        fsLchownAsync: ops.op_node_fs_lchown_async,
        fsLchmodSync: ops.op_node_fs_lchmod_sync,
        fsLchmodAsync: ops.op_node_fs_lchmod_async,
        fsLutimesSync: ops.op_node_fs_lutimes_sync,
        fsLutimesAsync: ops.op_node_fs_lutimes_async,
        fsStatfsSync: ops.op_node_fs_statfs_sync,
        fsStatfsAsync: ops.op_node_fs_statfs_async,
        fsFdatasyncSync: ops.op_node_fs_fdatasync_sync,
        fsFchmodSync: ops.op_node_fs_fchmod_sync,
        fsFchownSync: ops.op_node_fs_fchown_sync,
        fsFchownAsync: ops.op_node_fs_fchown_async,
        fsFutimesSync: ops.op_node_fs_futimes_sync,
        fsFutimesAsync: ops.op_node_fs_futimes_async,
        fsWatch,
        fsWatchClose,
        fsWatchRef,
        fsWatchUnref,
        childSpawnSync: (cmd, args, opts) => ops.op_node_child_spawn_sync(cmd, args, opts, opts?.input),
        childSpawn: (cmd, args, opts) => ops.op_node_child_spawn(cmd, args, opts),
        childRead: (id, which) => {{
            const p = ops.op_node_child_read(id, which);
            trackChildPromise(id, p);
            return p;
        }},
        childStdinWrite: (id, bytes) => ops.op_node_child_stdin_write(id, rejectSab(bytes)),
        childStdinClose: (id) => ops.op_node_child_stdin_close(id),
        childWait: (id) => {{
            const p = ops.op_node_child_wait(id);
            trackChildPromise(id, p);
            return p;
        }},
        childKill: (id, signal) => ops.op_node_child_kill(id, signal),
        childRelease: (id) => {{
            mapDelete(childRefStates, id);
            ops.op_node_child_release(id);
        }},
        childRef: (id) => {{
            ops.op_node_child_set_unref(id, false);
            const entry = childRefState(id);
            entry.hasRef = true;
            setForEach(entry.pending, (p) => refOpPromise(p));
        }},
        childUnref: (id) => {{
            // NCP-19: also detach natively so shutdown does not kill it.
            ops.op_node_child_set_unref(id, true);
            const entry = childRefState(id);
            entry.hasRef = false;
            setForEach(entry.pending, (p) => unrefOpPromise(p));
        }},
        childExecFileAsync: (cmd, args, opts) => {{
            const input = opts?.input;
            return (input !== undefined && input !== null)
                ? ops.op_node_child_exec_file_async(cmd, args, opts, true, rejectSab(input))
                : ops.op_node_child_exec_file_async(cmd, args, opts, false, new NativeUint8Array(0));
        }},
        cryptoRandomBytes: ops.op_node_crypto_random_bytes,
        cryptoAsymmetric: ops.op_node_crypto_asymmetric,
        cryptoAsymmetricAsync: (op, opts, key, data, extra) =>
            ops.op_node_crypto_asymmetric_async(op, opts, rejectSab(key), rejectSab(data), rejectSab(extra)),
        cryptoRandomBytesAsync: ops.op_node_crypto_random_bytes_async,
        cryptoRandomUUID: ops.op_node_crypto_random_uuid,
        cryptoRandomInt: ops.op_node_crypto_random_int,
        cryptoHashCreate: ops.op_node_crypto_hash_create,
        cryptoHmacCreate: ops.op_node_crypto_hmac_create,
        cryptoHashUpdate: ops.op_node_crypto_hash_update,
        cryptoHashDigest: ops.op_node_crypto_hash_digest,
        cryptoHashClose: ops.op_node_crypto_hash_close,
        cryptoHashClone: ops.op_node_crypto_hash_clone,
        cryptoPbkdf2Sync: ops.op_node_crypto_pbkdf2_sync,
        cryptoPbkdf2Async: (pw, salt, iter, keylen, dig) =>
            ops.op_node_crypto_pbkdf2_async(dig, rejectSab(pw), rejectSab(salt), iter, keylen),
        cryptoTimingSafeEqual: ops.op_node_crypto_timing_safe_equal,
        cryptoScryptSync: ops.op_node_crypto_scrypt_sync,
        cryptoScryptAsync: (pw, salt, keylen, logN, r, p, maxmem) =>
            ops.op_node_crypto_scrypt_async(rejectSab(pw), rejectSab(salt), keylen, logN, r, p, maxmem),
        cryptoHkdfSync: ops.op_node_crypto_hkdf_sync,
        cryptoHkdfAsync: (dig, ikm, salt, info, keylen) =>
            ops.op_node_crypto_hkdf_async(dig, rejectSab(ikm), rejectSab(salt), rejectSab(info), keylen),
        cryptoCipherCreate: ops.op_node_crypto_cipher_create,
        cryptoCipherUpdate: ops.op_node_crypto_cipher_update,
        cryptoCipherFinal: ops.op_node_crypto_cipher_final,
        cryptoCipherSetPadding: ops.op_node_crypto_cipher_set_padding,
        cryptoCipherSetAad: ops.op_node_crypto_cipher_set_aad,
        cryptoCipherSetPlaintextLength: ops.op_node_crypto_cipher_set_plaintext_length,
        cryptoCipherSetTag: ops.op_node_crypto_cipher_set_tag,
        cryptoCipherAuthTag: ops.op_node_crypto_cipher_auth_tag,
        cryptoCipherClose: ops.op_node_crypto_cipher_close,
        zlibGzipSync: ops.op_node_zlib_gzip_sync,
        zlibGunzipSync: ops.op_node_zlib_gunzip_sync,
        zlibDeflateSync: ops.op_node_zlib_deflate_sync,
        zlibInflateSync: ops.op_node_zlib_inflate_sync,
        zlibDeflateRawSync: ops.op_node_zlib_deflate_raw_sync,
        zlibInflateRawSync: ops.op_node_zlib_inflate_raw_sync,
        zlibUnzipSync: ops.op_node_zlib_unzip_sync,
        zlibCrc32: ops.op_node_zlib_crc32,
        zlibGzipAsync: (b, arg, maxOut, winBits) => ops.op_node_zlib_gzip_async(rejectSab(b), arg, maxOut, winBits),
        zlibGunzipAsync: (b, arg) => ops.op_node_zlib_gunzip_async(rejectSab(b), arg),
        zlibDeflateAsync: (b, arg, maxOut, winBits, dict) => ops.op_node_zlib_deflate_async(rejectSab(b), arg, maxOut, winBits, rejectSab(dict)),
        zlibInflateAsync: (b, arg, winBits, dict) => ops.op_node_zlib_inflate_async(rejectSab(b), arg, winBits, rejectSab(dict)),
        zlibDeflateRawAsync: (b, arg, maxOut, winBits, dict) => ops.op_node_zlib_deflate_raw_async(rejectSab(b), arg, maxOut, winBits, rejectSab(dict)),
        zlibInflateRawAsync: (b, arg, winBits, dict) => ops.op_node_zlib_inflate_raw_async(rejectSab(b), arg, winBits, rejectSab(dict)),
        zlibUnzipAsync: (b, arg, winBits, dict) => ops.op_node_zlib_unzip_async(rejectSab(b), arg, winBits, rejectSab(dict)),
        zlibBrotliCompressSync: (b, quality, lgwin, maxOut) => ops.op_node_zlib_brotli_compress_sync(b, quality, lgwin, maxOut),
        zlibBrotliDecompressSync: (b, maxOut) => ops.op_node_zlib_brotli_decompress_sync(b, maxOut),
        zlibBrotliCompressAsync: (b, quality, lgwin, maxOut) => ops.op_node_zlib_brotli_compress_async(rejectSab(b), quality, lgwin, maxOut),
        zlibBrotliDecompressAsync: (b, maxOut) => ops.op_node_zlib_brotli_decompress_async(rejectSab(b), maxOut),
        zlibZstdCompressSync: (b, level, maxOut) => ops.op_node_zlib_zstd_compress_sync(b, level, maxOut),
        zlibZstdDecompressSync: (b, maxOut, windowLogMax) => ops.op_node_zlib_zstd_decompress_sync(b, maxOut, windowLogMax),
        zlibZstdCompressAsync: (b, level, maxOut) => ops.op_node_zlib_zstd_compress_async(rejectSab(b), level, maxOut),
        zlibZstdDecompressAsync: (b, maxOut, windowLogMax) => ops.op_node_zlib_zstd_decompress_async(rejectSab(b), maxOut, windowLogMax),
        zlibStreamCreate: (kind, level, quality, lgwin, maxOut, winBits, dict, strict) => ops.op_node_zlib_stream_create(kind, level, quality, lgwin, maxOut, winBits, dict, strict),
        zlibStreamWrite: (id, chunk) => ops.op_node_zlib_stream_write(id, chunk),
        zlibStreamFinish: (id) => ops.op_node_zlib_stream_finish(id),
        zlibStreamFlush: (id, kind) => ops.op_node_zlib_stream_flush(id, kind),
        zlibStreamDestroy: (id) => ops.op_node_zlib_stream_destroy(id),
        timerSchedule: (delayMs, isRepeat, cb) => startTimer(delayMs, Boolean(isRepeat), cb),
        timerImmediate: (cb) => startImmediate(cb),
        timerCancel,
        timerRef,
        timerUnref,
        utilIsProxy: ops.op_node_util_is_proxy,
        utilIsPromise: ops.op_node_util_is_promise,
        utilMarkPromiseAsHandled: ops.op_node_util_mark_promise_as_handled,
        utilAttachPromiseReaction: ops.op_node_util_attach_promise_reaction,
        utilAttachPromiseReactionDerived: ops.op_node_util_attach_promise_reaction_derived,
        utilSetTraceSigInt: ops.op_node_util_set_trace_sigint,
        utilTraceSigIntPending: ops.op_node_util_trace_sigint_pending,
        utilIsAsyncFunction: ops.op_node_util_is_async_function,
        utilIsGeneratorFunction: ops.op_node_util_is_generator_function,
        utilIsGeneratorObject: ops.op_node_util_is_generator_object,
        utilIsArgumentsObject: ops.op_node_util_is_arguments_object,
        utilIsNativeError: ops.op_node_util_is_native_error,
        utilProxyTarget: ops.op_node_util_proxy_target,
        utilProxyHandler: ops.op_node_util_proxy_handler,
        utilPromiseState: ops.op_node_util_promise_state,
        utilPromiseResult: ops.op_node_util_promise_result,
        utilIsMapIterator: ops.op_node_util_is_map_iterator,
        utilIsSetIterator: ops.op_node_util_is_set_iterator,
        utilIsModuleNamespaceObject: ops.op_node_util_is_module_namespace_object,
        ttyIsatty: ops.op_node_tty_isatty,
        ttyWindowSize: ops.op_node_tty_window_size,
        ttySetRawMode: ops.op_node_tty_set_raw_mode,
        ttyRestoreAllRawModes: ops.op_node_tty_restore_all_raw_modes,
        ttyRead: ops.op_node_tty_read,
        ttyWrite: ops.op_node_tty_write,
        coreSetUnhandledPromiseRejectionHandler: (typeof Deno !== "undefined" && Deno.core && typeof Deno.core.setUnhandledPromiseRejectionHandler === "function")
            ? Deno.core.setUnhandledPromiseRejectionHandler.bind(Deno.core)
            : null,
        coreSetReportExceptionCallback: (typeof Deno !== "undefined" && Deno.core && typeof Deno.core.setReportExceptionCallback === "function")
            ? Deno.core.setReportExceptionCallback.bind(Deno.core)
            : null,
        coreReportUnhandledException: (typeof Deno !== "undefined" && Deno.core && typeof Deno.core.reportUnhandledException === "function")
            ? Deno.core.reportUnhandledException.bind(Deno.core)
            : null,
        dgramCreate: ops.op_node_dgram_create,
        dgramClose: ops.op_node_dgram_close,
        dgramIpFamily: ops.op_node_dgram_ip_family,
        dgramLookup: (id, name, ipv6) => {{
            const p = callWithBootPromiseSpecies(() => ops.op_node_dgram_lookup(id, name, ipv6));
            return [p, p];
        }},
        dgramBind: ops.op_node_dgram_bind,
        dgramAddress: ops.op_node_dgram_address,
        dgramConnect: ops.op_node_dgram_connect,
        dgramDisconnect: ops.op_node_dgram_disconnect,
        dgramOption: ops.op_node_dgram_option,
        dgramMembership: ops.op_node_dgram_membership,
        dgramSourceSpecificMembership: ops.op_node_dgram_source_specific_membership,
        dgramRecv: (id) => {{
            const p = callWithBootPromiseSpecies(() => ops.op_node_dgram_recv(id));
            return [p, p];
        }},
        // NDGRAM-04: the JS facade already snapshots payloads into a
        // fresh non-shared Uint8Array (and rejects shared buffers
        // there), so no extra `rejectSab` native round-trip is needed.
        dgramSend: (id, data, name, port) => {{
            const size = ops.op_node_dgram_try_send(id, data, name, port);
            if (size >= 0) return size;
            const p = callWithBootPromiseSpecies(() => ops.op_node_dgram_send(id, data, name, port));
            return [p, p];
        }},
        dgramSetRef: (p, refed) => {{
            if (refed) refOpPromise(p);
            else unrefOpPromise(p);
        }},
        netIsIP: ops.op_node_net_is_ip,
        netIpInSubnet: ops.op_node_net_ip_in_subnet,
        netIpInRange: ops.op_node_net_ip_in_range,
        netTcpConnect: ops.op_node_net_tcp_connect,
        netUnixConnect: ops.op_node_net_unix_connect,
        netSocketRead: tcpReads.read,
        netSocketWrite: (id, data) => ops.op_node_net_socket_write(id, rejectSab(data)),
        netSocketEnd: ops.op_node_net_socket_end,
        netSocketDestroy: (id) => {{
            tcpReads.clear(id);
            ops.op_node_net_socket_destroy(id);
        }},
        netSocketReset: (id) => {{
            tcpReads.clear(id);
            ops.op_node_net_socket_reset(id);
        }},
        netSocketSetNoDelay: ops.op_node_net_socket_set_nodelay,
        netSocketSetKeepAlive: ops.op_node_net_socket_set_keepalive,
        netSocketAddress: ops.op_node_net_socket_address,
        netSocketRef: (id) => tcpReads.setRef(id, true),
        netSocketUnref: (id) => tcpReads.setRef(id, false),
        netTcpListen: ops.op_node_net_tcp_listen,
        netUnixListen: ops.op_node_net_unix_listen,
        netServerAccept: tcpAccepts.read,
        netServerClose: (id) => {{
            tcpAccepts.clear(id);
            ops.op_node_net_server_close(id);
        }},
        netServerAddress: ops.op_node_net_server_address,
        netServerRef: (id) => tcpAccepts.setRef(id, true),
        netServerUnref: (id) => tcpAccepts.setRef(id, false),
        tlsRootCertificates: ops.op_node_tls_root_certificates,
        tlsConnect: (hostName, port, tlsOpts) => callWithScrubbedTlsOpts(tlsOpts, (normalized) => ops.op_node_tls_connect(hostName, port, normalized)),
        tlsUpgrade: (id, tlsOpts) => {{
            const promise = callWithScrubbedTlsOpts(tlsOpts, (normalized) => ops.op_node_tls_upgrade(id, normalized));
            // Species-free reaction attach (R4): the derived promise is
            // ignored and the original upgrade promise is returned, so
            // the fire-and-forget op preserves the `tcpReads` cleanup
            // on both outcomes without consulting
            // `promise.constructor[Symbol.species]`.
            ops.op_node_util_attach_promise_reaction(promise, () => tcpReads.clear(id), () => {{
                if (!ops.op_node_net_socket_address(id)) tcpReads.clear(id);
            }});
            return promise;
        }},
        tlsListen: (bindHost, port, backlog, tlsOpts) => callWithScrubbedTlsOpts(tlsOpts, (normalized) => ops.op_node_tls_listen(bindHost, port, backlog, normalized)),
        tlsAccept: tlsAccepts.read,
        tlsRead: tlsReads.read,
        tlsSocketSetRef: tlsReads.setRef,
        tlsServerSetRef: tlsAccepts.setRef,
        tlsWrite: (id, data) => ops.op_node_tls_write(id, rejectSab(data)),
        tlsEnd: ops.op_node_tls_end,
        tlsClose: (id) => {{
            tlsReads.clear(id);
            ops.op_node_tls_close(id);
        }},
        tlsServerClose: (id) => {{
            tlsAccepts.clear(id);
            ops.op_node_tls_server_close(id);
        }},
        tlsGetAuthorized: ops.op_node_tls_get_authorized,
        tlsGetAlpnProtocol: ops.op_node_tls_get_alpn_protocol,
        tlsGetProtocol: ops.op_node_tls_get_protocol,
        tlsSocketAddress: ops.op_node_tls_socket_address,
        tlsServerAddress: ops.op_node_tls_server_address,
        tlsGetPeerCertificate: ops.op_node_tls_get_peer_certificate,
        tlsGetPeerCertificateChain: ops.op_node_tls_get_peer_certificate_chain,
        tlsGetCipher: ops.op_node_tls_get_cipher,
        tlsGetSession: ops.op_node_tls_get_session,
        tlsIsSessionReused: ops.op_node_tls_is_session_reused,
        tlsGetServername: ops.op_node_tls_get_servername,
        tlsGetEphemeralKeyInfo: ops.op_node_tls_get_ephemeral_key_info,
        tlsGetOwnCertificate: ops.op_node_tls_get_own_certificate,
        tlsParseCertificate: ops.op_node_tls_parse_certificate,
        tlsValidateSecureContext: ops.op_node_tls_validate_secure_context,
        http2Connect: (authority, opts) => callWithScrubbedTlsOpts(opts, (normalized) => ops.op_node_http2_connect(authority, normalized)),
        http2SessionNext: ops.op_node_http2_session_next,
        http2SessionPing: ops.op_node_http2_session_ping,
        http2SessionClose: ops.op_node_http2_session_close,
        http2SessionDestroy: ops.op_node_http2_session_destroy,
        http2Request: ops.op_node_http2_request,
        http2StreamNext: ops.op_node_http2_stream_next,
        http2ServerStreamTerminal: ops.op_node_http2_server_stream_terminal,
        http2StreamWriteReserve: ops.op_node_http2_stream_write_reserve,
        http2StreamWrite: ops.op_node_http2_stream_write,
        http2StreamWriteCancel: ops.op_node_http2_stream_write_cancel,
        http2StreamEnd: ops.op_node_http2_stream_end,
        http2StreamClose: ops.op_node_http2_stream_close,
        http2StreamConsume: ops.op_node_http2_stream_consume,
        http2StreamRelease: ops.op_node_http2_stream_release,
        http2ServerListen: (hostName, port, settings, tls, allowHTTP1) => tls === null
            ? ops.op_node_http2_server_listen(hostName, port, {{ settings, tls: null, allowHttp1: allowHTTP1 }})
            : callWithScrubbedTlsOpts(tls, (normalized) => ops.op_node_http2_server_listen(hostName, port, {{ settings, tls: normalized, allowHttp1: allowHTTP1 }})),
        http2ServerNext: ops.op_node_http2_server_next,
        http2ServerClose: ops.op_node_http2_server_close,
        http2ServerGoaway: ops.op_node_http2_server_goaway,
        http2ServerWindow: ops.op_node_http2_server_window,
        http2ServerRespond: ops.op_node_http2_server_respond,
        http2ServerInformational: ops.op_node_http2_server_informational,
        http2ServerTrailers: ops.op_node_http2_server_trailers,
        dnsCancelQuery: ops.op_node_dns_cancel_query,
        dnsLookup: (hostname, opts) => callWithBootPromiseSpecies(() => ops.op_node_dns_lookup(hostname, opts)),
        dnsLookupService: (address, port) => callWithBootPromiseSpecies(() => ops.op_node_dns_lookup_service(address, port)),
        dnsGetServers: ops.op_node_dns_get_servers,
        dnsUdpQuery: (hostname, rrtype, servers, localAddrs, queryOpts) => {{
            // Boot-captured intrinsics + indexed copy; never an `async`
            // function returning a bare Array (thenable assimilation
            // would consult a polluted Object.prototype.then). Returns
            // a null-proto {{ rows }} envelope via the species-free
            // reaction op instead.
            const rowsPromise = callWithBootPromiseSpecies(
                () => ops.op_node_dns_udp_query(hostname, rrtype, servers, localAddrs, queryOpts),
            );
            try {{ __vaelBootDefineProperty(rowsPromise, "constructor", {{ __proto__: null, value: undefined, writable: true, configurable: true }}); }} catch {{}}
            return ops.op_node_util_attach_promise_reaction_derived(
                rowsPromise,
                (rows) => {{
                    // The op resolves to a null-proto {{ rows }} envelope
                    // (never a bare Array); unwrap it before copying.
                    if (rows && typeof rows === "object" && !__vaelArrayIsArray(rows) && __vaelHasOwn(rows, "rows")) rows = rows.rows;
                    if (!__vaelArrayIsArray(rows)) return {{ __proto__: null, rows }};
                    const copied = [];
                    const len = rows.length;
                    for (let i = 0; i < len; i++) {{
                        let value = rows[i];
                        if (value && typeof value === "object" && !__vaelArrayIsArray(value)) {{
                            const copy = {{}};
                            const keys = __vaelObjectKeys(value);
                            for (let k = 0; k < keys.length; k++) {{
                                const key = keys[k];
                                __vaelBootDefineProperty(copy, key, {{ __proto__: null, value: value[key], writable: true, enumerable: true, configurable: true }});
                            }}
                            value = copy;
                        }}
                        __vaelBootDefineProperty(copied, i, {{ __proto__: null, value, writable: true, enumerable: true, configurable: true }});
                    }}
                    return {{ __proto__: null, rows: copied }};
                }},
                (__vaelErr) => {{ throw __vaelErr; }},
            );
        }},
        asyncContextHook: (hooks) => {{
            if (!hooks || typeof hooks.capture !== "function" || typeof hooks.restore !== "function") return;
            if (promiseHooks && typeof promiseHooks.enqueue === "function") {{
                promiseHooks.enqueue(hooks.capture, hooks.restore, hooks.isActive, hooks.resolve);
            }}
        }},
        webFetchAvailable: {web_fetch_available},
        webFetchStart: (url, method, headers, body, redirect, requestId) => {{
            if (typeof url === "string" && url.length > 65536) {{
                return Promise.reject(new TypeError("URL exceeds maximum length"));
            }}
            const hasBody = body !== null && body !== undefined;
            const rawBody = hasBody ? rejectSab(body) : new Uint8Array(0);
            return ops.op_node_web_fetch_start(url, method, headers, rawBody, hasBody, redirect, requestId);
        }},
        webFetchRead: (bodyId) => ops.op_node_web_fetch_read(bodyId),
        webFetchCancel: (requestId) => ops.op_node_web_fetch_cancel(requestId),
        {cjs_hook}
    }};
    if (ffiEnabled && typeof ops.op_node_ffi_open === "function") {{
        host.ffiCheckAccess = ops.op_node_ffi_check_access;
        host.ffiSuffix = ops.op_node_ffi_suffix;
        host.ffiOpen = ops.op_node_ffi_open;
        host.ffiClose = ops.op_node_ffi_close;
        host.ffiSymbol = ops.op_node_ffi_symbol;
        host.ffiCall = ops.op_node_ffi_call;
        host.ffiRead = ops.op_node_ffi_read;
        host.ffiWrite = ops.op_node_ffi_write;
        host.ffiExportBytes = ops.op_node_ffi_export_bytes;
        host.ffiToString = ops.op_node_ffi_to_string;
        host.ffiToArrayBuffer = ops.op_node_ffi_to_array_buffer;
        host.ffiGetRawPointer = ops.op_node_ffi_get_raw_pointer;
        host.ffiRegisterCallback = ops.op_node_ffi_register_callback;
        host.ffiUnregisterCallback = ops.op_node_ffi_unregister_callback;
        host.ffiRefCallbackCheck = ops.op_node_ffi_callback_check;
        host.ffiRefCallback = ops.op_node_ffi_callback_ref;
        host.ffiUnrefCallback = ops.op_node_ffi_callback_unref;
        host.ffiCharSigned = {char_signed};
    }}
    Object.setPrototypeOf(host, null);
    // Keep optional extension points own and inert; consumers capture these
    // values during factory initialization rather than probing the record later.
    host.createRequire = undefined;
    // Snapshot the installed console before user code can replace it. The
    // core factory reads this own property and must not touch the global.
    host.bootstrapConsole = globalThis.console;
    Object.freeze(host);
    const setReportExceptionCallback = typeof Deno.core.setReportExceptionCallback === "function"
        ? Deno.core.setReportExceptionCallback.bind(Deno.core)
        : null;
    const wtIntrinsics = Object.freeze({{
        apply: Reflect.apply,
        weakMapGet: WeakMap.prototype.get,
        weakMapSet: WeakMap.prototype.set,
        weakMapHas: WeakMap.prototype.has,
        WeakMapCtor: WeakMap,
        MapCtor: Map,
        mapGet: Map.prototype.get,
        mapSet: Map.prototype.set,
        arrayIsArray: Array.isArray,
        objectKeys: Object.keys,
        objectCreate: Object.create,
        objectFreeze: Object.freeze,
        objectProto: Object.prototype,
        getPrototypeOf: Object.getPrototypeOf,
        setPrototypeOf: Object.setPrototypeOf,
        jsonStringify: JSON.stringify,
        stringOf: String,
        defineProperty: Object.defineProperty,
        hasOwnProperty: Object.prototype.hasOwnProperty,
        ErrorCtor: Error,
        TypeErrorCtor: TypeError,
        RangeErrorCtor: RangeError,
        PromiseCtor: Promise,
        promiseResolve: Promise.resolve,
        promiseReject: Promise.reject,
        promiseThen: Promise.prototype.then,
        mathFloor: Math.floor,
        numberIsFinite: Number.isFinite,
        numberIsSafeInteger: Number.isSafeInteger,
        arraySlice: Array.prototype.slice,
        arrayFilter: Array.prototype.filter,
        arrayPush: Array.prototype.push,
        stringSlice: String.prototype.slice,
    }});
    const root = ({factory})(host, ops.op_node_load_lazy_group, {web_platform});
    const eventsMod = root["node:events"];
    const eventEmitterCtor = eventsMod.EventEmitter;
    const wtEnv = Object.freeze({{
        __proto__: null,
        ops,
        unrefOpPromise,
        setReportExceptionCallback,
        EventEmitterCtor: eventEmitterCtor,
        listenerCountIntrinsic: eventEmitterCtor.prototype.listenerCount,
        onceIntrinsic: eventEmitterCtor.prototype.once,
        queueMicrotaskFn: typeof queueMicrotask === "function" ? queueMicrotask : null,
        intrinsics: wtIntrinsics,
    }});
    Object.defineProperty(root, "__vaelWorkerEnv", {{
        value: wtEnv,
        enumerable: false,
        configurable: true,
        writable: false,
    }});
    Object.defineProperty(root, "__vaelLoadWorkerHost", {{
        value: ops.op_node_load_worker_host,
        enumerable: false,
        configurable: true,
        writable: false,
    }});
    return root;
}})
"#,
                navigator_user_agent = concat!("VaelJS/", env!("CARGO_PKG_VERSION")),
                factory = vaeljs_node_core::NODE_COMPAT_CORE_FACTORY_SOURCE,
                web_platform = crate::web_platform::bootstrap(allow_web_crypto),
                cjs_hook = "",
                quic_enabled = cfg!(all(
                    feature = "node-quic",
                    not(target_arch = "wasm32")
                )),
                char_signed = {
                    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
                    {
                        !vaeljs_ffi::types::CHAR_UNSIGNED
                    }
                    #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
                    {
                        true
                    }
                }
            )
            .into_boxed_str(),
        )
    })
}

/// Internal ESM module providing bootstrap-captured `node:*` lookup only to
/// lazy `node:*` built-in facades.
pub(crate) const NODE_INTERNAL_REGISTRY_SPECIFIER: &str = "vael-node-internal:registry";

/// Temporary global carrying the constructed `node:*` module map during
/// [`install`]. Always deleted before `install` returns.
pub(crate) const NODE_BOOTSTRAP_GLOBAL: &str = "__vaelNativeNodeModules";

/// Returns the cached lazy ESM facade source for `specifier`, or `None`.
pub(crate) fn facade_source(specifier: &str) -> Option<&'static str> {
    static FACADE_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let map = FACADE_MAP.get_or_init(|| {
        let mut out = HashMap::with_capacity(MODULE_SPECS.len());
        for &(spec, export_names) in MODULE_SPECS {
            let names: Vec<&str> = export_names.iter().map(|s| s.as_str()).collect();
            let get_expr = format!("_get({})", crate::builtins::js_string(spec));
            let mut body = crate::runtime::build_esm_facade(&get_expr, &names, true);
            // C4 bypass (R3): `node:module`'s ESM `_cache` binding must
            // stay permanently bound to an inert null-prototype object.
            // Snapshotting `Module._cache` (or re-syncing it through
            // `syncBuiltinESMExports()` from a trusted local caller)
            // would leak the trusted local cache view — records carry
            // each module's bound `require` — to untrusted `npm://` /
            // `node:vm` importers. Only the guarded `Module._cache`
            // getter (see `npm_cjs.js`) may expose that view, and only
            // to trusted local callers. Strip the `_cache` sync
            // assignment so the binding is never re-set.
            if spec == "node:module"
                && let Some(index) = names.iter().position(|name| *name == "_cache")
            {
                let key = crate::builtins::js_string("_cache");
                body = body
                    .replace(
                        &format!("let _e{index} = __vael_get_own(m, {key});"),
                        &format!("let _e{index} = {{ __proto__: null }};"),
                    )
                    .replace(&format!("_e{index} = __vael_get_own(m, {key});"), "");
            }
            let full =
                format!("import {{ _get, _getOwn as __vael_get_own, _registerSync as __vael_register_sync }} from \"{NODE_INTERNAL_REGISTRY_SPECIFIER}\";\n{body}");
            out.insert(spec, Box::leak(full.into_boxed_str()) as &'static str);
        }
        out
    });
    map.get(specifier).copied()
}

/// Replaces this runtime's owned `process.env` snapshot.
///
/// The worker bridge calls this with `options.env` from
/// `new Worker(..., { env })` so the worker observes its own copy instead of
/// the shared process environment. The snapshot stays private: writes through
/// `process.env` in either thread do not cross. Call before user code runs.
///
/// [`install`] supplies the snapshot captured by the parent worker bridge.
pub(crate) fn install_process_env(js: &mut JsRuntime, entries: HashMap<String, String>) {
    let op_state = js.op_state();
    let mut op_state = op_state.borrow_mut();
    if op_state.try_borrow::<NodeProcessState>().is_none() {
        op_state.put(NodeProcessState::default());
    }
    op_state.borrow_mut::<NodeProcessState>().env = Some(entries);
}

/// Removes [`NODE_BOOTSTRAP_GLOBAL`] from `globalThis`.
fn remove_node_bootstrap_global(js: &mut JsRuntime) -> Result<(), String> {
    let context = js.main_context();
    v8::scope!(let scope, js.v8_isolate());
    let context_local = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context_local);
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, NODE_BOOTSTRAP_GLOBAL)
        .ok_or_else(|| "cannot allocate node compat bootstrap key".to_owned())?;
    global
        .delete(scope, key.into())
        .ok_or_else(|| "cannot remove node compat bootstrap global".to_owned())?;
    Ok(())
}

/// Installs [`ProcessExitState`] in `OpState`, constructs core `node:*` module
/// objects inside an isolated closure, registers the internal lazy registry,
/// and marks all supported `node:*` specifiers for on-demand ESM loading.
///
/// When `node_globals` is true, [`install_globals`] runs after registration
/// and before [`NODE_BOOTSTRAP_GLOBAL`] is deleted, so user code and later
/// `npm:` evaluation see the globals and the bootstrap key does not leak.
#[allow(clippy::too_many_arguments)]
pub(crate) fn install(
    js: &mut JsRuntime,
    exit_state: Rc<RefCell<ProcessExitState>>,
    enable_cjs: bool,
    node_globals: bool,
    memory_limit: Option<usize>,
    blocked_builtins: &[String],
    sea_assets: Option<Arc<SeaAssets>>,
    promise_hooks: &v8::Global<v8::Value>,
) -> Result<(), String> {
    js.op_state()
        .borrow_mut()
        .put(crate::runtime::ProcessLifecycleState::default());
    js.op_state()
        .borrow_mut()
        .put(crate::runtime::ProcessSignalState::new());
    js.op_state().borrow_mut().put(exit_state);
    js.op_state().borrow_mut().put(NodeProcessState::default());
    js.op_state()
        .borrow_mut()
        .put(SeaRuntimeState::new(sea_assets));
    // Capture the pristine TypedArray/DataView validators now, before
    // the node bootstrap (and long before any guest code) can replace
    // prototype properties. Host ops call these handles directly and
    // never re-resolve them from a receiver's prototype chain.
    let validators = {
        let context = js.main_context();
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        capture_pristine_view_validators(scope)
    };
    if let Some(validators) = validators {
        js.op_state().borrow_mut().put(validators);
    }
    // R4 H2b: capture `BigInt.prototype.valueOf` at the same pristine
    // moment, before the node bootstrap runs any guest-reachable code.
    let clone_intrinsics = {
        let context = js.main_context();
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        capture_v8_clone_intrinsics(scope)
    };
    js.op_state().borrow_mut().put(clone_intrinsics);
    let allow_web_crypto = !["vael:crypto", "node:crypto"].iter().any(|name| {
        vaeljs_module_policy::is_builtin_blocked(name, blocked_builtins.iter().map(String::as_str))
    });
    let ffi_enabled = !vaeljs_module_policy::is_builtin_blocked(
        "node:ffi",
        blocked_builtins.iter().map(String::as_str),
    );
    let blocked_json =
        serde_json::to_string(blocked_builtins).map_err(|error| error.to_string())?;
    js.execute_script(
        "<vaeljs:node-policy>",
        format!(
            "globalThis.__vaelFfiEnabled = {ffi_enabled}; globalThis.__vaelBlockedBuiltins = {blocked_json};"
        ),
    )
    .map_err(|err| err.to_string())?;
    let factory_val = js
        .execute_script("<vaeljs:node>", build_v8_node_bootstrap(allow_web_crypto))
        .map_err(|err| err.to_string())?;
    let modules_val = {
        let context = js.main_context();
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        let factory_local = v8::Local::new(scope, factory_val);
        let factory = v8::Local::<v8::Function>::try_from(factory_local)
            .map_err(|_| "node bootstrap did not return a function".to_owned())?;
        let carrier = v8::Local::new(scope, promise_hooks);
        let recv = v8::undefined(scope);
        let Some(root) = factory.call(scope, recv.into(), &[carrier]) else {
            return Err("node bootstrap failed".to_owned());
        };
        v8::Global::new(scope, root)
    };
    js.execute_script(
        "<vaeljs:blocked-builtins-cleanup>",
        "delete globalThis.__vaelBlockedBuiltins;",
    )
    .map_err(|error| error.to_string())?;

    {
        let context = js.main_context();
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        let root_val = v8::Local::new(scope, modules_val.clone());
        let global = scope.get_current_context().global(scope);
        let bootstrap_key = v8::String::new(scope, NODE_BOOTSTRAP_GLOBAL)
            .ok_or_else(|| "cannot allocate node compat bootstrap key".to_owned())?;
        global
            .set(scope, bootstrap_key.into(), root_val)
            .ok_or_else(|| "cannot install node compat bootstrap global".to_owned())?;
    }
    if !blocked_builtins.is_empty() {
        let list = serde_json::to_string(blocked_builtins)
            .map_err(|error| format!("cannot encode blocked builtins: {error}"))?;
        js.execute_script(
            "<vaeljs:node-blocked>",
            format!("globalThis.{NODE_BOOTSTRAP_GLOBAL}.__vaelSetBlockedBuiltins({list});"),
        )
        .map_err(|error| error.to_string())?;
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    let is_worker = {
        crate::worker_threads::install(js)?;
        let (worker_mem_limit, tree_budget) =
            crate::worker_threads::web_fetch_limits(&js.op_state().borrow());
        let local_limit = worker_mem_limit
            .or(memory_limit)
            .map_or(MAX_WEB_FETCH_NATIVE_BYTES, |m| {
                m.min(MAX_WEB_FETCH_NATIVE_BYTES)
            });
        js.op_state().borrow_mut().put(WebFetchTable {
            shared: WebFetchShared::new(local_limit, Some(tree_budget)),
        });
        crate::worker_threads::is_worker()
    };
    #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
    let is_worker = {
        let local_limit = memory_limit.map_or(MAX_WEB_FETCH_NATIVE_BYTES, |m| {
            m.min(MAX_WEB_FETCH_NATIVE_BYTES)
        });
        js.op_state().borrow_mut().put(WebFetchTable {
            shared: WebFetchShared::new(local_limit, None),
        });
        false
    };
    {
        let op_state = js.op_state();
        let mut op_state = op_state.borrow_mut();
        let process = op_state.borrow_mut::<NodeProcessState>();
        process.is_worker = is_worker;
        process.env = None;
    }
    if is_worker {
        // WorkerEnvStore was already installed in `Runtime::assemble` BEFORE
        // `<vaeljs:builtins>` evaluated; keep `install_process_env` fallback if
        // invoked without `WorkerEnvStore`.
        let has_worker_store = js
            .op_state()
            .borrow()
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .is_some();
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if !has_worker_store {
            install_process_env(js, crate::worker_threads::current_process_env());
        }
    }

    if enable_cjs {
        crate::npm_cjs::install_runtime(js)?;
    }

    static REGISTRY_CODE: &str = "const _get = globalThis.__vaelNativeNodeModules.__vaelGetBuiltin;\nconst _getOwn = __vael_get_own;\nconst __vaelSyncers = globalThis.__vaelNativeNodeModules.__vaelBuiltinSyncers;\nconst _defineProp = Object.defineProperty;\nconst _registerSync = (fn) => { if (__vaelSyncers) _defineProp(__vaelSyncers, __vaelSyncers.length, { __proto__: null, value: fn, writable: true, enumerable: true, configurable: true }); };\nexport { _get, _getOwn, _registerSync };\n";
    let mut register_result = crate::runtime::register_native_esm_module(
        js,
        NODE_INTERNAL_REGISTRY_SPECIFIER,
        deno_core::ModuleCodeString::from_static(REGISTRY_CODE),
    );
    if register_result.is_ok() {
        for &(specifier, _) in MODULE_SPECS {
            if let Err(err) = crate::runtime::register_native_esm_alias(js, specifier) {
                register_result = Err(err);
                break;
            }
        }
    }
    let web_globals_result = if register_result.is_ok() {
        register_vael_node_builtins(js, blocked_builtins).and_then(|()| install_web_globals(js))
    } else {
        Ok(())
    };
    #[cfg(not(target_arch = "wasm32"))]
    let globals_result = if node_globals && register_result.is_ok() && web_globals_result.is_ok() {
        install_globals(js)
    } else {
        Ok(())
    };
    #[cfg(target_arch = "wasm32")]
    let globals_result = {
        let _ = node_globals;
        Ok(())
    };
    let cleanup_result = if js.v8_isolate().is_execution_terminating() {
        Ok(())
    } else {
        remove_node_bootstrap_global(js)
    };
    register_result?;
    web_globals_result?;
    globals_result?;
    cleanup_result?;
    Ok(())
}

/// Registers the enabled specifiers without constructing their lazy modules.
fn register_vael_node_builtins(js: &mut JsRuntime, blocked: &[String]) -> Result<(), String> {
    let specifiers = vaeljs_node_core::canonical::SUPPORTED_NODE_MODULES
        .iter()
        .copied()
        .filter(|spec| {
            resolve_specifier(spec).is_some_and(|canonical| {
                !vaeljs_module_policy::is_builtin_blocked(
                    canonical,
                    blocked.iter().map(String::as_str),
                )
            })
        })
        .map(crate::builtins::js_string)
        .collect::<Vec<_>>()
        .join(",");
    js.execute_script(
        "<vaeljs:node-registry>",
        format!(
            "__vaelRegisterNodeBuiltIns([{specifiers}], {NODE_BOOTSTRAP_GLOBAL}.__vaelGetBuiltin);"
        ),
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

/// Copies default Web / WinterCG globals from [`NODE_BOOTSTRAP_GLOBAL`] onto `globalThis`.
fn install_web_globals(js: &mut JsRuntime) -> Result<(), String> {
    static SCRIPT: OnceLock<&'static str> = OnceLock::new();
    let source: &'static str = SCRIPT.get_or_init(|| {
        // The shared AbortSignal accessors intentionally tolerate unbranded
        // receivers. Filesystem validation needs its private WeakMap brand,
        // not instanceof or public getters. Capture abort algorithms directly
        // so overwritten event methods cannot intercept cancellation.
        let factory = vaeljs_node_core::WEB_GLOBALS_INSTALL_SOURCE.replace(
            "class AbortSignal extends EventTarget {",
            r#"globalThis.__vaelFsSignalHooks(
                value => {
                    const state = weakMapGet(signalState, value);
                    return state === undefined ? null :
                        { __proto__: null, aborted: state.aborted, reason: state.reason };
                },
                (signal, callback) => {
                    addAbortAlgorithm(signal, callback);
                    let active = true;
                    return () => {
                        if (active) {
                            active = false;
                            removeAbortAlgorithm(signal, callback);
                        }
                    };
                },
            );
            class AbortSignal extends EventTarget {"#,
        );
        Box::leak(format!("({factory})(globalThis.{NODE_BOOTSTRAP_GLOBAL})",).into_boxed_str())
    });
    js.execute_script("<vaeljs:web-globals>", source)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Copies opt-in Node.js globals from [`NODE_BOOTSTRAP_GLOBAL`] onto `globalThis`.
///
/// Must run while the bootstrap global is still installed. The installer is a
/// named function declaration invoked as `({factory})(root)` so the expression
/// is used.
#[cfg(not(target_arch = "wasm32"))]
fn install_globals(js: &mut JsRuntime) -> Result<(), String> {
    static SCRIPT: OnceLock<&'static str> = OnceLock::new();
    let source: &'static str = SCRIPT.get_or_init(|| {
        Box::leak(
            format!(
                "({factory})(globalThis.{NODE_BOOTSTRAP_GLOBAL})",
                factory = vaeljs_node_core::NODE_GLOBALS_INSTALL_SOURCE,
            )
            .into_boxed_str(),
        )
    });
    js.execute_script("<vaeljs:node-globals>", source)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Cancels all active WHATWG `fetch()` requests and open body streams immediately.
pub(crate) fn cancel_web_fetches(js: &mut JsRuntime) {
    if let Some(table) = js.op_state().borrow().try_borrow::<WebFetchTable>() {
        table.shared.cancel_all();
    }
}

/// Returns a thread-safe cancellation hook closing all active WHATWG `fetch()`
/// requests and body streams for this runtime (used on worker termination).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn web_fetch_cancel_hook(js: &mut JsRuntime) -> Option<Arc<dyn Fn() + Send + Sync>> {
    let shared = js
        .op_state()
        .borrow()
        .try_borrow::<WebFetchTable>()
        .map(|table| Arc::clone(&table.shared))?;
    Some(Arc::new(move || shared.cancel_all()))
}

#[cfg(all(test, feature = "vael-fetch", not(target_arch = "wasm32")))]
pub(crate) fn web_fetch_shared(js: &mut JsRuntime) -> Option<Arc<WebFetchShared>> {
    js.op_state()
        .borrow()
        .try_borrow::<WebFetchTable>()
        .map(|table| Arc::clone(&table.shared))
}

/// Resolves an exact canonical `node:*` specifier (lowercase `node:` prefix only).
pub(crate) fn resolve_specifier(specifier: &str) -> Option<&'static str> {
    // `node:sys` resolves to itself (it is a listed canonical specifier
    // with its own ESM facade, NSYS-06); the JS module table still maps
    // it to the shared `utilMod` object so CJS identity matches Node.
    #[cfg(not(feature = "node-sqlite"))]
    if specifier == "node:sqlite" {
        return None;
    }
    #[cfg(not(feature = "node-http2"))]
    if specifier == "node:http2" {
        return None;
    }
    #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
    if specifier == "node:ffi" {
        return None;
    }
    #[cfg(not(all(feature = "node-quic", not(target_arch = "wasm32"))))]
    if specifier == "node:quic" {
        return None;
    }
    vaeljs_node_core::canonical::SUPPORTED_NODE_MODULES
        .iter()
        .copied()
        .find(|&canonical| canonical == specifier)
}

/// `node:module` `stripTypeScriptTypes` backend (NMOD-09): erases types
/// with the shared stripper, mapping failures onto Node's error codes.
#[op2]
#[string]
pub(crate) fn op_node_module_strip_types(
    #[string] code: String,
    #[string] source_url: String,
) -> Result<String, NodeOpError> {
    let url = deno_core::url::Url::parse(&source_url)
        .unwrap_or_else(|_| deno_core::url::Url::parse("file:///strip.ts").expect("static URL"));
    crate::typescript::strip(&url, code.clone()).map_err(|message| {
        if message.contains("Unsupported syntax") {
            NodeOpError::new(
                "SyntaxError",
                Some("ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX"),
                message,
            )
        } else {
            NodeOpError::new(
                "SyntaxError",
                Some("ERR_INVALID_TYPESCRIPT_SYNTAX"),
                message,
            )
        }
    })
}

#[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
pub(crate) fn configure_sqlite(js: &mut JsRuntime, memory_only: bool) {
    let mut sqlite = sqlite::SqliteState::default();
    sqlite.memory_only = memory_only;
    let isolate: &mut deno_core::v8::Isolate = js.v8_isolate();
    sqlite.isolate_handle = Some(isolate.thread_safe_handle());
    sqlite.context = Some(js.main_context());
    js.op_state().borrow_mut().put(sqlite);
}
