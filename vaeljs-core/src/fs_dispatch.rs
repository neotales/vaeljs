//! Owned, engine-free filesystem work. Locks protect bookkeeping only; leases
//! and directory cursors leave their maps before potentially blocking I/O.
#![forbid(unsafe_code)]

use deno_core::serde::Deserialize;
use deno_core::serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use vaeljs_std::fs::*;

const STAGING_LIMIT: usize = 32 * 1024 * 1024;
const SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn too_large() -> FsError {
    FsError::TooLarge {
        limit: STAGING_LIMIT as u64,
        actual: None,
    }
}
fn native_io(error: std::io::Error) -> FsError {
    // Directory streaming is the only std I/O seam missing from the shared API.
    match error.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound { source: error },
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied { source: error },
        std::io::ErrorKind::NotADirectory => FsError::NotADirectory { source: error },
        _ => FsError::Io {
            reason: "filesystem operation failed".into(),
            source: Some(error),
        },
    }
}

#[derive(Default, Deserialize)]
#[serde(default, crate = "deno_core::serde")]
pub(super) struct Request {
    pub path: String,
    pub to: String,
    pub options: Value,
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub len: u64,
    pub length: usize,
    pub atime: f64,
    pub mtime: f64,
    pub mask: Option<u32>,
    pub cursor: u32,
    pub limit: usize,
    pub exclusive: Option<bool>,
    #[serde(rename = "streamWrite")]
    pub stream_write: bool,
    #[serde(skip)]
    pub data: Vec<u8>,
}
impl Request {
    fn boolean(&self, key: &str, default: bool) -> bool {
        self.options[key].as_bool().unwrap_or(default)
    }
    fn mode(&self) -> Option<u32> {
        self.options["mode"].as_u64().map(|value| value as u32)
    }
    fn max_bytes(&self) -> Option<u64> {
        self.options["maxBytes"].as_u64()
    }
    pub fn staged_bytes(&self, op: &str, token: u32, input_len: usize) -> usize {
        match (token, op) {
            (0, "readFile" | "readTextFile") => {
                // Charge the entire budget for a read that could grow beyond
                // it, excluding every other admitted nonempty buffer job.
                let limit = STAGING_LIMIT as u64;
                self.max_bytes().unwrap_or(limit).min(limit) as usize
            }
            (_, "read") => self.length,
            _ => input_len,
        }
    }
    fn open_options(&self) -> OpenHandleOptions {
        OpenHandleOptions {
            read: self.boolean("read", true),
            write: self.boolean("write", false),
            append: self.boolean("append", false),
            truncate: self.boolean("truncate", false),
            create: self.boolean("create", false),
            create_new: self.boolean("createNew", false),
            mode: self.mode(),
        }
    }
    fn temp_options(&self) -> MakeTempOptions {
        MakeTempOptions {
            dir: self.options["dir"].as_str().map(PathBuf::from),
            prefix: self.options["prefix"].as_str().unwrap_or("").into(),
            suffix: self.options["suffix"].as_str().unwrap_or("").into(),
        }
    }
}

pub(super) enum Output {
    Unit,
    Json(Value),
    Bytes(Vec<u8>),
}

struct Cursor {
    entries: std::fs::ReadDir,
    remaining: usize,
    _reservation: FileReservation,
}
#[derive(Default)]
struct State {
    next_token: u32,
    ids: HashMap<u32, FileHandleId>,
    cursors: HashMap<u32, Cursor>,
    dispatches: usize,
    staged: usize,
    cancellations: HashMap<u32, Arc<AtomicBool>>,
    shutdown: bool,
}
pub(super) struct Backend {
    pub table: Arc<FileResourceTable>,
    state: Mutex<State>,
    pub context: ProcessFsContext,
}
impl Backend {
    pub fn new() -> Self {
        Self {
            table: Arc::new(FileResourceTable::new()),
            state: Mutex::new(State::default()),
            context: ProcessFsContext::new(super::is_worker()),
        }
    }
    pub fn shutdown(&self) {
        let mut state = lock(&self.state);
        state.shutdown = true;
        for flag in state.cancellations.values() {
            flag.store(true, Ordering::Release);
        }
        state.cursors.clear();
        self.table.close_all();
    }
    pub fn register_cancel(&self, id: u32, flag: Arc<AtomicBool>) {
        let mut state = lock(&self.state);
        if state.shutdown {
            flag.store(true, Ordering::Release);
        }
        state.cancellations.insert(id, flag);
    }
    pub fn unregister_cancel(&self, id: u32) {
        lock(&self.state).cancellations.remove(&id);
    }
    pub fn cancel(&self, id: u32) {
        if let Some(flag) = lock(&self.state).cancellations.get(&id) {
            flag.store(true, Ordering::Release);
        }
    }
    pub fn budget(self: &Arc<Self>, bytes: usize, queued: bool) -> Result<Permit, FsError> {
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        if (queued && state.dispatches >= 256) || bytes > STAGING_LIMIT - state.staged {
            return Err(too_large());
        }
        state.dispatches += usize::from(queued);
        state.staged += bytes;
        Ok(Permit {
            backend: Arc::clone(self),
            bytes,
            queued,
        })
    }
    fn token(&self) -> Result<u32, FsError> {
        let mut state = lock(&self.state);
        if state.shutdown {
            return Err(FsError::BadResource);
        }
        state.next_token = state.next_token.checked_add(1).ok_or_else(too_large)?;
        Ok(state.next_token)
    }
    pub fn id(&self, token: u32) -> Result<FileHandleId, FsError> {
        lock(&self.state)
            .ids
            .get(&token)
            .copied()
            .ok_or(FsError::BadResource)
    }
    pub fn forget(&self, token: u32) {
        lock(&self.state).ids.remove(&token);
    }
    pub fn acquire(&self, token: u32) -> Result<FileLease, FsError> {
        self.table.acquire(self.id(token)?)
    }
    pub fn resource_sync(&self, token: u32, op: &str, request: Request) -> Result<Output, FsError> {
        if op == "close" {
            self.table.close(self.id(token)?)?;
            self.forget(token);
            return Ok(Output::Unit);
        }
        resource(
            self.acquire(token)?,
            op,
            request,
            &AtomicBool::new(false),
            false,
        )
    }
    pub fn dispatch(&self, op: &str, r: Request, cancel: &AtomicBool) -> Result<Output, FsError> {
        if cancel.load(Ordering::Acquire) {
            return Err(FsError::Aborted);
        }
        if lock(&self.state).shutdown {
            return Err(FsError::BadResource);
        }
        let path = &r.path;
        let to = &r.to;
        // The table itself reserves open/create and cursors. Other path I/O
        // reserves before touching disk, including atomic/stream temporaries.
        let _reservation = if matches!(
            op,
            "readFile"
                | "readTextFile"
                | "writeFile"
                | "writeTextFile"
                | "writeFileAtomic"
                | "mktemp"
                | "mkdtemp"
                | "copy"
                | "copyFile"
                | "move"
        ) {
            Some(self.table.reserve()?)
        } else {
            None
        };
        match op {
            "cwd" => return Ok(Output::Json(cwd()?.into())),
            "uid" => return Ok(Output::Json(json!(uid()))),
            "gid" => return Ok(Output::Json(json!(gid()))),
            "umask" => return Ok(Output::Json(self.context.umask(r.mask)?.into())),
            "readFile" | "readTextFile" => {
                return Ok(Output::Bytes(read_file_cancellable(
                    path,
                    ReadOptions {
                        max_bytes: r.max_bytes(),
                    },
                    Some(cancel),
                )?));
            }
            "writeFile" | "writeTextFile" => {
                write_file_cancellable(
                    path,
                    &r.data,
                    WriteFileOptions {
                        create: r.boolean("create", true),
                        create_new: r.boolean("createNew", false),
                        append: r.boolean("append", false),
                        mode: r.mode(),
                        max_bytes: r.max_bytes(),
                    },
                    Some(cancel),
                )?;
            }
            "writeFileAtomic" => write_file_atomic_cancellable(
                path,
                &r.data,
                AtomicFileOptions {
                    sync: r.boolean("sync", true),
                    overwrite: r.boolean("overwrite", true),
                    mode: r.mode(),
                },
                Some(cancel),
            )?,
            "stat" => return metadata(stat_rich(path)?),
            "lstat" => return metadata(lstat_rich(path)?),
            "isdir" => return Ok(Output::Json(isdir(path)?.into())),
            "isfile" => return Ok(Output::Json(isfile(path)?.into())),
            "realpath" => return path_output(realpath(path)?),
            "readlink" => return Ok(Output::Json(readlink(path)?.into())),
            "open" | "create" => {
                let token = self.token()?;
                let id = self.table.open(path, r.open_options())?;
                if r.stream_write
                    && let Some(mode) = r.mode()
                    && let Err(error) = self.table.set_mode(id, mode)
                {
                    let _ = self.table.close(id);
                    return Err(error);
                }
                let mut state = lock(&self.state);
                if state.shutdown {
                    self.table.finalize(id)?;
                    return Err(FsError::BadResource);
                }
                state.ids.insert(token, id);
                return Ok(Output::Json(token.into()));
            }
            "chmod" => chmod(path, r.mode)?,
            "chown" => chown(path, r.uid, r.gid)?,
            "utime" => utime(path, r.atime, r.mtime)?,
            "truncate" => truncate(path, r.len)?,
            "mkdir" => mkdir_with_mode(path, r.boolean("recursive", false), r.mode())?,
            "rm" => rm(
                path,
                RemoveOptions {
                    recursive: r.boolean("recursive", false),
                },
            )?,
            "rename" => rename(path, to)?,
            "link" => link(path, to)?,
            "symlink" => {
                let kind = match r.options["type"].as_str() {
                    Some("file") => Some(SymlinkKind::File),
                    Some("dir") => Some(SymlinkKind::Dir),
                    Some("junction") => Some(SymlinkKind::Junction),
                    _ => None,
                };
                symlink_with_options(path, to, kind)?;
            }
            "ensureDir" => ensure_dir(path)?,
            "ensureFile" => ensure_file(path)?,
            "ensureLink" => ensure_link(path, to)?,
            "ensureSymlink" => ensure_symlink(path, to)?,
            "emptyDir" => empty_dir(path)?,
            "mktemp" => return path_output(mktemp(r.temp_options())?),
            "mkdtemp" => return path_output(mkdtemp(r.temp_options())?),
            "copyFile" => copy_file_with_options(
                path,
                to,
                CopyOptions {
                    overwrite: r.boolean("overwrite", false),
                },
            )?,
            "copy" => copy_entry(
                path,
                to,
                CopyTreeOptions {
                    overwrite: r.boolean("overwrite", false),
                    preserve_timestamps: r.boolean("preserveTimestamps", false),
                },
            )?,
            "move" => move_entry(
                path,
                to,
                MoveOptions {
                    overwrite: r.boolean("overwrite", false),
                },
            )?,
            "directoryOpen" => {
                let reservation = self.table.reserve()?;
                let token = self.token()?;
                // Reuse native namespace validation before the std streaming
                // seam; unlike readdir_sorted this never materializes a whole
                // directory on the worker.
                stat_rich(path)?;
                let cursor = Cursor {
                    entries: std::fs::read_dir(path).map_err(native_io)?,
                    remaining: r.limit,
                    _reservation: reservation,
                };
                let mut state = lock(&self.state);
                if state.shutdown {
                    return Err(FsError::BadResource);
                }
                state.cursors.insert(token, cursor);
                return Ok(Output::Json(token.into()));
            }
            "directoryRead" => {
                let mut cursor = lock(&self.state)
                    .cursors
                    .remove(&r.cursor)
                    .ok_or(FsError::BadResource)?;
                let result = directory_batch(&mut cursor, r.limit);
                let mut state = lock(&self.state);
                if !state.shutdown {
                    state.cursors.insert(r.cursor, cursor);
                }
                return result;
            }
            "directoryClose" => {
                lock(&self.state).cursors.remove(&r.cursor);
            }
            _ => {
                return Err(FsError::InvalidArgument {
                    reason: "unknown operation",
                });
            }
        }
        Ok(Output::Unit)
    }
}

pub(super) struct Permit {
    backend: Arc<Backend>,
    bytes: usize,
    queued: bool,
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = lock(&self.backend.state);
        state.dispatches -= usize::from(self.queued);
        state.staged -= self.bytes;
    }
}

fn path_output(path: PathBuf) -> Result<Output, FsError> {
    Ok(Output::Json(
        path.into_os_string()
            .into_string()
            .map_err(|_| FsError::InvalidUtf8 {
                reason: "invalid output path encoding",
            })?
            .into(),
    ))
}

fn directory_batch(cursor: &mut Cursor, limit: usize) -> Result<Output, FsError> {
    let count = limit.min(256).min(cursor.remaining);
    let mut result = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(entry) = cursor.entries.next() else {
            return Ok(Output::Json(result.into()));
        };
        let entry = entry.map_err(native_io)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| FsError::InvalidUtf8 {
                reason: "invalid directory name encoding",
            })?;
        let kind = entry.file_type().map_err(native_io)?;
        result.push(json!({
            "name": name, "isFile": kind.is_file(), "isDirectory": kind.is_dir(),
            "isSymlink": kind.is_symlink(),
        }));
    }
    cursor.remaining -= result.len();
    if (cursor.remaining == 0 || limit == 0)
        && cursor
            .entries
            .next()
            .transpose()
            .map_err(native_io)?
            .is_some()
    {
        return Err(too_large());
    }
    Ok(Output::Json(result.into()))
}

fn nullable(value: Option<u64>) -> Value {
    json!(value.filter(|value| *value <= SAFE_INTEGER))
}
fn metadata(info: FsFileInfo) -> Result<Output, FsError> {
    if info.size > SAFE_INTEGER || info.dev > SAFE_INTEGER {
        return Err(too_large());
    }
    let identity = info.ino.map(|ino| format!("{}:{ino}", info.dev));
    Ok(Output::Json(json!({
        "isFile": info.is_file, "isDirectory": info.is_directory, "isSymlink": info.is_symlink,
        "size": info.size, "dev": info.dev, "ino": nullable(info.ino), "mode": info.mode,
        "nlink": nullable(info.nlink), "uid": info.uid, "gid": info.gid, "rdev": nullable(info.rdev),
        "blksize": nullable(info.blksize), "blocks": nullable(info.blocks),
        "isBlockDevice": info.is_block_device, "isCharDevice": info.is_char_device,
        "isFifo": info.is_fifo, "isSocket": info.is_socket, "readonly": info.readonly,
        "modifiedMs": info.modified_ms, "accessedMs": info.atime_ms, "createdMs": info.birthtime_ms,
        "identity": identity,
    })))
}

pub(super) fn resource(
    mut lease: FileLease,
    op: &str,
    request: Request,
    cancel: &AtomicBool,
    asynchronous: bool,
) -> Result<Output, FsError> {
    if cancel.load(Ordering::Acquire) {
        return Err(FsError::Aborted);
    }
    match op {
        "read" => {
            return Ok(match lease.read(request.length)? {
                Some(bytes) => Output::Bytes(bytes),
                None => Output::Json(Value::Null),
            });
        }
        "write" => return Ok(Output::Json(lease.write(&request.data)?.into())),
        "stat" => return metadata(lease.stat()?),
        "sync" => lease.sync()?,
        "syncData" => lease.sync_data()?,
        "truncate" => lease.truncate(request.len)?,
        "utime" => lease.utime(request.atime, request.mtime)?,
        "lock" if asynchronous => {
            lease.lock_cancellable(request.exclusive.unwrap_or(true), cancel)?
        }
        "lock" => lease.lock(request.exclusive.unwrap_or(true))?,
        "unlock" => lease.unlock()?,
        "isTerminal" => return Ok(Output::Json(lease.is_terminal()?.into())),
        "setRaw" => lease.set_raw()?,
        _ => return Err(FsError::BadResource),
    }
    Ok(Output::Unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Critical admission boundary; public fast-I/O pressure cannot force native
    // completions to remain pending on every scheduler.
    #[test]
    fn fs_dispatch_admission_caps_held_jobs_and_releases_on_drop() {
        let backend = Arc::new(Backend::new());
        let permits: Vec<_> = (0..256).map(|_| backend.budget(0, true).unwrap()).collect();
        assert!(matches!(
            backend.budget(0, true),
            Err(FsError::TooLarge { .. })
        ));
        assert!(backend.budget(0, false).is_ok(), "sync cleanup can run");
        drop(permits);
        let permit = backend.budget(STAGING_LIMIT, true).unwrap();
        assert!(matches!(
            backend.budget(1, false),
            Err(FsError::TooLarge { .. })
        ));
        drop(permit);
        assert!(backend.budget(1, false).is_ok());
        backend.shutdown();
        assert!(matches!(
            backend.budget(0, false),
            Err(FsError::BadResource)
        ));
    }

    // Private binding budget: reaching tiny cursor limits through the public
    // facade would require a 65,537-entry fixture or a depth-65 traversal.
    #[test]
    fn fs_directory_cursor_probes_overflow_and_releases_reservation() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("a"), []).unwrap();
        std::fs::write(directory.path().join("b"), []).unwrap();
        let backend = Backend::new();
        let cancel = AtomicBool::new(false);
        let Output::Json(token) = backend
            .dispatch(
                "directoryOpen",
                Request {
                    path: directory.path().to_str().unwrap().into(),
                    limit: 1,
                    ..Request::default()
                },
                &cancel,
            )
            .unwrap()
        else {
            panic!("cursor token");
        };
        let token = token.as_u64().unwrap() as u32;
        assert_eq!(backend.table.len(), 1);
        let error = match backend.dispatch(
            "directoryRead",
            Request {
                cursor: token,
                limit: 1,
                ..Request::default()
            },
            &cancel,
        ) {
            Err(error) => error,
            Ok(_) => panic!("overflow must not return a truncated snapshot"),
        };
        assert_eq!(error.code(), FsErrorCode::TooLarge);
        backend
            .dispatch(
                "directoryClose",
                Request {
                    cursor: token,
                    ..Request::default()
                },
                &cancel,
            )
            .unwrap();
        assert!(backend.table.is_empty());

        let Output::Json(token) = backend
            .dispatch(
                "directoryOpen",
                Request {
                    path: directory.path().to_str().unwrap().into(),
                    limit: 0,
                    ..Request::default()
                },
                &cancel,
            )
            .unwrap()
        else {
            panic!("cursor token");
        };
        assert!(matches!(
            backend.dispatch(
                "directoryRead",
                Request {
                    cursor: token.as_u64().unwrap() as u32,
                    limit: 0,
                    ..Request::default()
                },
                &cancel
            ),
            Err(FsError::TooLarge { .. })
        ));
        backend.shutdown();
        assert!(backend.table.is_empty());
    }

    // Critical numeric conversion cannot be exercised with a portable real
    // inode whose size/device/inode identity exceeds the JS safe-integer range.
    #[test]
    fn fs_metadata_rejects_required_overflow_and_nulls_nullable_overflow() {
        let directory = tempfile::tempdir().unwrap();
        let mut info = stat_rich(directory.path()).unwrap();
        info.size = SAFE_INTEGER + 1;
        assert!(matches!(
            metadata(info.clone()),
            Err(FsError::TooLarge { .. })
        ));
        info.size = 0;
        info.dev = SAFE_INTEGER + 1;
        assert!(matches!(
            metadata(info.clone()),
            Err(FsError::TooLarge { .. })
        ));
        info.dev = 7;
        info.ino = Some(SAFE_INTEGER + 1);
        let Output::Json(value) = metadata(info).unwrap() else {
            panic!("metadata");
        };
        assert!(value["ino"].is_null());
        assert_eq!(value["identity"], format!("7:{}", SAFE_INTEGER + 1));
    }
}
