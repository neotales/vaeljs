//! Native facade adapter. Only owned DTOs and exclusive file leases cross the
//! reactor boundary; JavaScript values never enter worker jobs.
use rquickjs::{
    Array, Class, Ctx, Function, IntoJs, JsLifetime, Object, Result, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Constructor,
    object::Accessor,
};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use vaeljs_std::fs::*;

const STAGING_LIMIT: usize = 32 * 1024 * 1024;
const DISPATCH_LIMIT: usize = 256;
type NativeResult<T> = std::result::Result<T, FsError>;

/// Runtime-owned native state, separate from both Node fd tables and VFS.
pub(super) struct FsState {
    table: Arc<FileResourceTable>,
    process: ProcessFsContext,
    cursors: Mutex<HashMap<usize, VecDeque<DirEntry>>>,
    next_cursor: AtomicUsize,
    dispatches: AtomicUsize,
    staging: AtomicUsize,
}
impl FsState {
    pub(super) fn new(worker: bool) -> Self {
        Self {
            table: Arc::new(FileResourceTable::new()),
            process: ProcessFsContext::new(worker),
            cursors: Mutex::new(HashMap::new()),
            next_cursor: AtomicUsize::new(1),
            dispatches: AtomicUsize::new(0),
            staging: AtomicUsize::new(0),
        }
    }
    pub(super) fn close_all(&self) {
        self.table.close_all();
        self.cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
impl Drop for FsState {
    fn drop(&mut self) {
        self.close_all();
    }
}

struct FileToken {
    table: Arc<FileResourceTable>,
    id: FileHandleId,
}
impl Drop for FileToken {
    fn drop(&mut self) {
        let _ = self.table.finalize(self.id);
    }
}
impl<'js> Trace<'js> for FileToken {
    fn trace<'a>(&self, _: Tracer<'a, 'js>) {}
}
unsafe impl<'js> JsLifetime<'js> for FileToken {
    type Changed<'to> = FileToken;
}
impl<'js> JsClass<'js> for FileToken {
    const NAME: &'static str = "FsResource";
    type Mutable = Readable;
    fn prototype(_: &Ctx<'js>) -> Result<Option<Object<'js>>> {
        // Opaque authority must never inherit a guest-installed `then` getter
        // when an asynchronous open resolves its private token.
        Ok(None)
    }
    fn constructor(_: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct Budget {
    state: Arc<FsState>,
    bytes: usize,
}
impl Budget {
    fn reserve(state: Arc<FsState>, bytes: usize) -> NativeResult<Self> {
        if state.dispatches.fetch_add(1, Ordering::AcqRel) >= DISPATCH_LIMIT {
            state.dispatches.fetch_sub(1, Ordering::AcqRel);
            return Err(too_large());
        }
        if state
            .staging
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= STAGING_LIMIT)
            })
            .is_err()
        {
            state.dispatches.fetch_sub(1, Ordering::AcqRel);
            return Err(too_large());
        }
        Ok(Self { state, bytes })
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        self.state.staging.fetch_sub(self.bytes, Ordering::AcqRel);
        self.state.dispatches.fetch_sub(1, Ordering::AcqRel);
    }
}
fn too_large() -> FsError {
    FsError::TooLarge {
        limit: STAGING_LIMIT as u64,
        actual: None,
    }
}
fn io_error(source: std::io::Error) -> FsError {
    match source.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound { source },
        std::io::ErrorKind::AlreadyExists => FsError::AlreadyExists { source },
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied { source },
        std::io::ErrorKind::NotADirectory => FsError::NotADirectory { source },
        _ => FsError::Io {
            reason: "Filesystem operation failed".into(),
            source: Some(source),
        },
    }
}
fn throw(ctx: &Ctx<'_>, error: FsError) -> rquickjs::Error {
    if matches!(error, FsError::SubdirectoryMove)
        && let Some(state) = ctx.userdata::<crate::vael::VaelState>()
        && let Some(module) = state.fs.borrow().as_ref()
        && let Ok(module) = module.clone().restore(ctx)
        && let Ok(class) = module.get::<_, Constructor>("SubdirectoryMoveError")
        && let Ok(value) = class.construct::<_, Value>((".", "."))
    {
        return ctx.throw(value);
    }
    crate::native::throw_coded_error(
        ctx,
        None,
        error.code().as_str(),
        "Filesystem operation failed",
    )
}
fn state(ctx: &Ctx<'_>) -> Result<Arc<FsState>> {
    Ok(ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?
        .fs_state
        .clone())
}

#[derive(Default)]
struct Request {
    path: String,
    to: String,
    data: Vec<u8>,
    options: Options,
    len: u64,
    mode: u32,
    uid: Option<u32>,
    gid: Option<u32>,
    atime: f64,
    mtime: f64,
    exclusive: bool,
    cursor: usize,
    limit: usize,
    mask: Option<u32>,
    stream_open: bool,
}
#[derive(Default)]
struct Options {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
    recursive: bool,
    overwrite: bool,
    sync: bool,
    preserve_timestamps: bool,
    max_bytes: Option<u64>,
    mode: Option<u32>,
    kind: Option<SymlinkKind>,
    dir: Option<PathBuf>,
    prefix: String,
    suffix: String,
}
fn snapshot<'js>(ctx: &Ctx<'js>, obj: Object<'js>) -> Result<Request> {
    let opts: Option<Object> = obj.get("options")?;
    let mut o = Options::default();
    if let Some(opts) = opts {
        o = Options {
            read: opts.get::<_, Option<bool>>("read")?.unwrap_or(true),
            write: opts.get::<_, Option<bool>>("write")?.unwrap_or(false),
            append: opts.get::<_, Option<bool>>("append")?.unwrap_or(false),
            truncate: opts.get::<_, Option<bool>>("truncate")?.unwrap_or(false),
            create: opts.get::<_, Option<bool>>("create")?.unwrap_or(true),
            create_new: opts.get::<_, Option<bool>>("createNew")?.unwrap_or(false),
            recursive: opts.get::<_, Option<bool>>("recursive")?.unwrap_or(false),
            overwrite: opts.get::<_, Option<bool>>("overwrite")?.unwrap_or(false),
            sync: opts.get::<_, Option<bool>>("sync")?.unwrap_or(true),
            preserve_timestamps: opts
                .get::<_, Option<bool>>("preserveTimestamps")?
                .unwrap_or(false),
            max_bytes: opts.get::<_, Option<f64>>("maxBytes")?.map(|n| n as u64),
            mode: opts.get("mode")?,
            kind: match opts.get::<_, Option<String>>("type")?.as_deref() {
                Some("file") => Some(SymlinkKind::File),
                Some("dir") => Some(SymlinkKind::Dir),
                Some("junction") => Some(SymlinkKind::Junction),
                _ => None,
            },
            dir: opts.get::<_, Option<String>>("dir")?.map(PathBuf::from),
            prefix: opts.get::<_, Option<String>>("prefix")?.unwrap_or_default(),
            suffix: opts.get::<_, Option<String>>("suffix")?.unwrap_or_default(),
        };
    }
    let value: Value = obj.get("data")?;
    let read_target: Value = obj.get("length")?;
    let data = if value.is_undefined() || !read_target.is_undefined() {
        Vec::new()
    } else {
        crate::native::with_uint8_array_bytes(ctx, &value, "Expected Uint8Array", |b| {
            if b.len() > STAGING_LIMIT {
                return Err(throw(ctx, too_large()));
            }
            Ok(b.to_vec())
        })?
    };
    Ok(Request {
        path: obj.get::<_, Option<String>>("path")?.unwrap_or_default(),
        to: obj.get::<_, Option<String>>("to")?.unwrap_or_default(),
        data,
        options: o,
        len: obj
            .get::<_, Option<f64>>("length")?
            .or(obj.get("len")?)
            .unwrap_or(0.) as u64,
        mode: obj.get::<_, Option<u32>>("mode")?.unwrap_or(0),
        uid: obj.get("uid")?,
        gid: obj.get("gid")?,
        atime: obj.get::<_, Option<f64>>("atime")?.unwrap_or(0.),
        mtime: obj.get::<_, Option<f64>>("mtime")?.unwrap_or(0.),
        exclusive: obj.get::<_, Option<bool>>("exclusive")?.unwrap_or(true),
        cursor: obj.get::<_, Option<usize>>("cursor")?.unwrap_or(0),
        limit: obj.get::<_, Option<usize>>("limit")?.unwrap_or(0),
        mask: obj.get("mask")?,
        stream_open: obj.get::<_, Option<bool>>("streamOpen")?.unwrap_or(false),
    })
}

enum Output {
    Void,
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Bytes(Vec<u8>),
    Info(FsFileInfo),
    Entries(Vec<DirEntry>),
    Token(FileHandleId),
    StagedBytes(Vec<u8>, Staging),
}
/// A read grows its charge slice by slice, not by reserving the whole 32 MiB
/// ceiling for every tiny read. The result retains the charge until JS conversion.
struct Staging {
    state: Arc<FsState>,
    bytes: usize,
}
impl Staging {
    fn grow(&mut self, bytes: usize) -> NativeResult<()> {
        self.state
            .staging
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= STAGING_LIMIT)
            })
            .map_err(|_| too_large())?;
        self.bytes += bytes;
        Ok(())
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        self.state.staging.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

fn read_staged(
    state: &Arc<FsState>,
    path: &str,
    max: Option<u64>,
    cancel: &AtomicBool,
) -> NativeResult<Output> {
    let id = state.table.open(path, OpenHandleOptions::default())?;
    let _guard = FileToken {
        table: state.table.clone(),
        id,
    };
    let mut lease = state.table.acquire(id)?;
    let limit = max
        .unwrap_or(STAGING_LIMIT as u64)
        .min(STAGING_LIMIT as u64) as usize;
    if lease.stat()?.size > limit as u64 {
        return Err(too_large());
    }
    let mut staging = Staging {
        state: state.clone(),
        bytes: 0,
    };
    let mut bytes = Vec::new();
    loop {
        check(cancel)?;
        // Probe the extra byte without storing it in the result. A maximum-size
        // result must still be able to prove EOF at the cap.
        let amount = (limit - bytes.len()).min(65536);
        if amount == 0 {
            if lease.read(1)?.is_some() {
                return Err(too_large());
            }
            break;
        }
        staging.grow(amount)?;
        let Some(chunk) = lease.read(amount)? else {
            break;
        };
        bytes
            .try_reserve_exact(chunk.len())
            .map_err(|_| too_large())?;
        bytes.extend_from_slice(&chunk);
    }
    check(cancel)?;
    Ok(Output::StagedBytes(bytes, staging))
}
fn path_string(path: PathBuf) -> NativeResult<String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| FsError::InvalidUtf8 {
            reason: "Invalid filename",
        })
}
fn check(cancel: &AtomicBool) -> NativeResult<()> {
    if cancel.load(Ordering::Acquire) {
        Err(FsError::Aborted)
    } else {
        Ok(())
    }
}

fn execute(
    state: &Arc<FsState>,
    op: &str,
    r: Request,
    cancel: &AtomicBool,
) -> NativeResult<Output> {
    check(cancel)?;
    let o = r.options;
    let p = &r.path;
    let to = &r.to;
    // Path helpers which open temporary files share FsFile's handle budget.
    let _reservation = if matches!(op, "writeFile" | "writeTextFile" | "writeFileAtomic") {
        Some(state.table.reserve()?)
    } else {
        None
    };
    let result = match op {
        "readFile" | "readTextFile" => read_staged(state, p, o.max_bytes, cancel)?,
        "writeFile" | "writeTextFile" => {
            write_file_cancellable(
                p,
                &r.data,
                WriteFileOptions {
                    create: o.create,
                    create_new: o.create_new,
                    append: o.append,
                    mode: o.mode,
                    max_bytes: o.max_bytes,
                },
                Some(cancel),
            )?;
            Output::Void
        }
        "writeFileAtomic" => {
            write_file_atomic_cancellable(
                p,
                &r.data,
                AtomicFileOptions {
                    sync: o.sync,
                    overwrite: o.overwrite,
                    mode: o.mode,
                },
                Some(cancel),
            )?;
            Output::Void
        }
        "stat" => Output::Info(stat_rich(p)?),
        "lstat" => Output::Info(lstat_rich(p)?),
        "isdir" => Output::Bool(isdir(p)?),
        "isfile" => Output::Bool(isfile(p)?),
        "realpath" => Output::Text(path_string(realpath(p)?)?),
        "readlink" => Output::Text(readlink(p)?),
        "open" | "create" => {
            let id = state.table.open(
                p,
                OpenHandleOptions {
                    read: o.read,
                    write: o.write,
                    append: o.append,
                    truncate: o.truncate,
                    create: o.create,
                    create_new: o.create_new,
                    mode: o.mode,
                },
            )?;
            if r.stream_open
                && let Some(mode) = o.mode
                && let Err(error) = state.table.set_mode(id, mode)
            {
                let _ = state.table.finalize(id);
                return Err(error);
            }
            Output::Token(id)
        }
        "directoryOpen" => {
            // Reserve the cursor slot before enumeration, and store at most the
            // caller's bound. The extra probe is never materialized.
            let mut cursors = state.cursors.lock().unwrap_or_else(|e| e.into_inner());
            if cursors.len() >= 256 {
                return Err(too_large());
            }
            let id = state.next_cursor.fetch_add(1, Ordering::Relaxed);
            let mut entries = VecDeque::new();
            let iter = std::fs::read_dir(p).map_err(io_error)?;
            for entry in iter {
                check(cancel)?;
                let entry = entry.map_err(io_error)?;
                if entries.len() >= r.limit.min(65536) {
                    return Err(too_large());
                }
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| FsError::InvalidUtf8 {
                        reason: "Invalid filename",
                    })?;
                let ty = entry.file_type().map_err(io_error)?;
                entries.push_back(DirEntry {
                    name,
                    is_file: ty.is_file(),
                    is_directory: ty.is_dir(),
                    is_symlink: ty.is_symlink(),
                });
            }
            cursors.insert(id, entries);
            Output::Number(id as f64)
        }
        "directoryRead" => {
            let mut cursors = state.cursors.lock().unwrap_or_else(|e| e.into_inner());
            let entries = cursors.get_mut(&r.cursor).ok_or(FsError::BadResource)?;
            if r.limit == 0 && !entries.is_empty() {
                return Err(too_large());
            }
            Output::Entries(
                entries
                    .drain(..entries.len().min(r.limit).min(256))
                    .collect(),
            )
        }
        "directoryClose" => {
            state
                .cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&r.cursor);
            Output::Void
        }
        "cwd" => Output::Text(cwd()?),
        "uid" => uid()
            .map(|n| Output::Number(n as f64))
            .unwrap_or(Output::Null),
        "gid" => gid()
            .map(|n| Output::Number(n as f64))
            .unwrap_or(Output::Null),
        "umask" => Output::Number(umask(state.process, r.mask)? as f64),
        "mktemp" | "mkdtemp" => {
            let opts = MakeTempOptions {
                dir: o.dir,
                prefix: o.prefix,
                suffix: o.suffix,
            };
            Output::Text(path_string(if op == "mktemp" {
                mktemp(opts)?
            } else {
                mkdtemp(opts)?
            })?)
        }
        _ => {
            match op {
                "chmod" => chmod(p, r.mode)?,
                "chown" => chown(p, r.uid, r.gid)?,
                "truncate" => truncate(p, r.len)?,
                "utime" => utime(p, r.atime, r.mtime)?,
                "rm" => rm(
                    p,
                    RemoveOptions {
                        recursive: o.recursive,
                    },
                )?,
                "mkdir" => mkdir_with_mode(p, o.recursive, o.mode)?,
                "rename" => rename(p, to)?,
                "copyFile" => copy_file_with_options(
                    p,
                    to,
                    CopyOptions {
                        overwrite: o.overwrite,
                    },
                )?,
                "copy" => copy_entry(
                    p,
                    to,
                    CopyTreeOptions {
                        overwrite: o.overwrite,
                        preserve_timestamps: o.preserve_timestamps,
                    },
                )?,
                "move" => move_entry(
                    p,
                    to,
                    MoveOptions {
                        overwrite: o.overwrite,
                    },
                )?,
                "link" => link(p, to)?,
                "symlink" => symlink_with_options(p, to, o.kind)?,
                "ensureLink" => ensure_link(p, to)?,
                "ensureSymlink" => ensure_symlink(p, to)?,
                "ensureDir" => ensure_dir(p)?,
                "ensureFile" => ensure_file(p)?,
                "emptyDir" => empty_dir(p)?,
                _ => return Err(FsError::unsupported("filesystem operation")),
            }
            Output::Void
        }
    };
    Ok(result)
}

fn resource(
    mut lease: FileLease,
    op: &str,
    r: Request,
    cancel: &AtomicBool,
    asynchronous: bool,
) -> NativeResult<Output> {
    check(cancel)?;
    Ok(match op {
        "read" => match lease.read(r.len as usize)? {
            Some(b) => Output::Bytes(b),
            None => Output::Null,
        },
        "write" => Output::Number(lease.write(&r.data)? as f64),
        "stat" => Output::Info(lease.stat()?),
        "isTerminal" => Output::Bool(lease.is_terminal()?),
        _ => {
            match op {
                "sync" => lease.sync()?,
                "syncData" => lease.sync_data()?,
                "truncate" => lease.truncate(r.len)?,
                "utime" => lease.utime(r.atime, r.mtime)?,
                "lock" if asynchronous => lease.lock_cancellable(r.exclusive, cancel)?,
                "lock" => lease.lock(r.exclusive)?,
                "unlock" => lease.unlock()?,
                "setRaw" => lease.set_raw()?,
                _ => return Err(FsError::unsupported("resource operation")),
            }
            Output::Void
        }
    })
}

fn info<'js>(ctx: &Ctx<'js>, m: FsFileInfo) -> Result<Object<'js>> {
    const SAFE: u64 = 9_007_199_254_740_991;
    if m.size > SAFE || m.dev > SAFE {
        return Err(throw(ctx, too_large()));
    }
    let obj = crate::native::new_null_proto_object(ctx)?;
    macro_rules! field {
        ($name:literal, $value:expr) => {
            obj.set($name, $value)?;
        };
    }
    field!("isFile", m.is_file);
    field!("isDirectory", m.is_directory);
    field!("isSymlink", m.is_symlink);
    field!("size", m.size as f64);
    field!("dev", m.dev as f64);
    field!("modifiedMs", m.modified_ms.map(|n| n as f64));
    field!("accessedMs", m.atime_ms.map(|n| n as f64));
    field!("createdMs", m.birthtime_ms.map(|n| n as f64));
    field!("readonly", m.readonly);
    field!("ino", m.ino.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("nlink", m.nlink.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("rdev", m.rdev.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!(
        "blksize",
        m.blksize.filter(|n| *n <= SAFE).map(|n| n as f64)
    );
    field!("blocks", m.blocks.filter(|n| *n <= SAFE).map(|n| n as f64));
    field!("mode", m.mode);
    field!("uid", m.uid);
    field!("gid", m.gid);
    field!("isBlockDevice", m.is_block_device);
    field!("isCharDevice", m.is_char_device);
    field!("isFifo", m.is_fifo);
    field!("isSocket", m.is_socket);
    if let Some(ino) = m.ino {
        field!("identity", format!("{}:{ino}", m.dev));
    }
    Ok(obj)
}
fn output<'js>(ctx: &Ctx<'js>, state: &FsState, value: Output) -> Result<Value<'js>> {
    match value {
        Output::Void => Ok(Value::new_undefined(ctx.clone())),
        Output::Null => Ok(Value::new_null(ctx.clone())),
        Output::Bool(b) => b.into_js(ctx),
        Output::Number(n) => n.into_js(ctx),
        Output::Text(s) => s.into_js(ctx),
        Output::Bytes(b) => Ok(rquickjs::TypedArray::new(ctx.clone(), b)?.into_value()),
        Output::StagedBytes(b, _staging) => {
            Ok(rquickjs::TypedArray::new(ctx.clone(), b)?.into_value())
        }
        Output::Info(m) => Ok(info(ctx, m)?.into_value()),
        Output::Token(id) => Ok(Class::instance(
            ctx.clone(),
            FileToken {
                table: state.table.clone(),
                id,
            },
        )?
        .into_value()),
        Output::Entries(entries) => {
            let array = Array::new(ctx.clone())?;
            for (i, entry) in entries.into_iter().enumerate() {
                let obj = crate::native::new_null_proto_object(ctx)?;
                obj.set("name", entry.name)?;
                obj.set("isFile", entry.is_file)?;
                obj.set("isDirectory", entry.is_directory)?;
                obj.set("isSymlink", entry.is_symlink)?;
                array.set(i, obj)?;
            }
            Ok(array.into_value())
        }
    }
}

fn sync<'js>(ctx: Ctx<'js>, op: String, request: Object<'js>) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let request = snapshot(&ctx, request)?;
    let _budget =
        Budget::reserve(state.clone(), staging(&op, &request)).map_err(|e| throw(&ctx, e))?;
    let value =
        execute(&state, &op, request, &AtomicBool::new(false)).map_err(|e| throw(&ctx, e))?;
    output(&ctx, &state, value)
}
fn staging(op: &str, r: &Request) -> usize {
    if matches!(op, "readFile" | "readTextFile") {
        0
    } else if op == "read" {
        r.len as usize
    } else {
        r.data.len()
    }
}

fn cancellation<'js>(ctx: &Ctx<'js>, token: Option<Object<'js>>) -> Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    if let Some(token) = token {
        flag.store(token.get("aborted")?, Ordering::Release);
        let read = flag.clone();
        let write = flag.clone();
        token.prop(
            "aborted",
            Accessor::new(
                move || read.load(Ordering::Acquire),
                move |value: bool| {
                    write.store(value, Ordering::Release);
                },
            )
            .configurable(),
        )?;
    }
    let _ = ctx;
    Ok(flag)
}

fn dispatch<'js>(
    ctx: &Ctx<'js>,
    state: Arc<FsState>,
    bytes: usize,
    cancel: Arc<AtomicBool>,
    work: impl FnOnce(&AtomicBool) -> NativeResult<Output> + Send + 'static,
) -> Result<Value<'js>> {
    let budget = Budget::reserve(state.clone(), bytes).map_err(|e| throw(ctx, e))?;
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (state, cancel, work, budget);
        Err(throw(
            ctx,
            FsError::unsupported("native asynchronous filesystem"),
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let runtime = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut reactor = runtime.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (id, promise) = reactor.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(cancel.clone())),
        )?;
        let job = Box::new(move || {
            let result = work(&cancel);
            completions.push_resolve(
                id,
                Box::new(move |ctx| {
                    let _budget = budget;
                    match result {
                        Ok(value) => Ok(crate::reactor::JsOutcome::Resolve(output(
                            ctx, &state, value,
                        )?)),
                        Err(error) => {
                            let _ = throw(ctx, error);
                            Ok(crate::reactor::JsOutcome::Reject(ctx.catch()))
                        }
                    }
                }),
            );
        });
        if reactor.spawn_worker(job).is_err() {
            let _ = reactor.cancel_op(id);
            return Err(throw(ctx, too_large()));
        }
        Ok(promise.into_value())
    }
}
fn asynchronous<'js>(
    ctx: Ctx<'js>,
    op: String,
    request: Object<'js>,
    token: Option<Object<'js>>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let request = snapshot(&ctx, request)?;
    let cancel = cancellation(&ctx, token)?;
    let bytes = staging(&op, &request);
    let worker = state.clone();
    dispatch(&ctx, state, bytes, cancel, move |cancel| {
        execute(&worker, &op, request, cancel)
    })
}
fn resource_sync<'js>(
    ctx: Ctx<'js>,
    token: Class<'js, FileToken>,
    op: String,
    request: Object<'js>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    let token = token.borrow();
    if op == "close" {
        state.table.close(token.id).map_err(|e| throw(&ctx, e))?;
        return Ok(Value::new_undefined(ctx));
    }
    let lease = state.table.acquire(token.id).map_err(|e| throw(&ctx, e))?;
    let request = snapshot(&ctx, request)?;
    let _budget =
        Budget::reserve(state.clone(), staging(&op, &request)).map_err(|e| throw(&ctx, e))?;
    let result = resource(lease, &op, request, &AtomicBool::new(false), false)
        .map_err(|e| throw(&ctx, e))?;
    output(&ctx, &state, result)
}
fn resource_async<'js>(
    ctx: Ctx<'js>,
    token: Class<'js, FileToken>,
    op: String,
    request: Object<'js>,
    cancellation_token: Option<Object<'js>>,
) -> Result<Value<'js>> {
    let state = state(&ctx)?;
    // Acquire on the engine thread, never after the worker has been queued.
    let lease = state
        .table
        .acquire(token.borrow().id)
        .map_err(|e| throw(&ctx, e))?;
    let request = snapshot(&ctx, request)?;
    let cancel = cancellation(&ctx, cancellation_token)?;
    let bytes = staging(&op, &request);
    dispatch(&ctx, state, bytes, cancel, move |cancel| {
        resource(lease, &op, request, cancel, true)
    })
}

pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let host = crate::native::new_null_proto_object(ctx)?;
    host.set("sync", Function::new(ctx.clone(), sync)?)?;
    host.set("async", Function::new(ctx.clone(), asynchronous)?)?;
    host.set("resourceSync", Function::new(ctx.clone(), resource_sync)?)?;
    host.set("resourceAsync", Function::new(ctx.clone(), resource_async)?)?;
    // The opaque token itself is a native finalizer guard. It contains no
    // receiver/root; the facade's private WeakMap controls its reachability.
    host.set(
        "registerResource",
        Function::new(
            ctx.clone(),
            |_receiver: Object<'js>, _token: Class<'js, FileToken>| {},
        )?,
    )?;
    host.set("isWindows", cfg!(windows))?;
    let path_factory: Function = ctx.eval(concat!(
        "(",
        include_str!("../../vaeljs-builtins/src/path.js"),
        ")"
    ))?;
    let path_host = crate::native::new_null_proto_object(ctx)?;
    path_host.set("isWindows", cfg!(windows))?;
    path_host.set(
        "readCwd",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| {
            cwd().map_err(|e| throw(&ctx, e))
        })?,
    )?;
    let path: Object = path_factory.call((path_host,))?;
    let adapt: Function = ctx.eval(r#"(path => {
        const result = Object.create(null);
        for (const name of ["resolve","normalize","basename","join","isAbsolute","parse"]) result[name] = path[name];
        const parse = path.parse, normalize = path.normalize;
        const slice = Function.prototype.call.bind(String.prototype.slice);
        result.stripTrailing = value => {
            const root = parse(value).root;
            while (value.length > root.length && (value[value.length-1] === "/" ||
                (path.SEPARATOR === "\\" && value[value.length-1] === "\\"))) value = slice(value, 0, -1);
            return value || normalize(value);
        };
        return Object.freeze(result);
    })"#)?;
    host.set("path", adapt.call::<_, Object>((path,))?)?;
    crate::fs_hooks::install(ctx, host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalizer_and_shutdown_defer_close_until_active_lease_drops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lease");
        let state = FsState::new(false);
        let id = state.table.create(&path).unwrap();
        let guard = FileToken {
            table: state.table.clone(),
            id,
        };
        let lease = state.table.acquire(id).unwrap();
        drop(guard);
        assert_eq!(state.table.len(), 1);
        assert!(matches!(state.table.acquire(id), Err(FsError::BadResource)));
        drop(lease);
        assert!(state.table.is_empty());
        let id = state.table.create(&path).unwrap();
        let lease = state.table.acquire(id).unwrap();
        state.close_all();
        assert_eq!(state.table.len(), 1);
        assert!(matches!(lease.stat(), Err(FsError::BadResource)));
        drop(lease);
        assert!(state.table.is_empty());
    }

    #[test]
    fn directory_cursor_zero_limit_overflow_eof_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(FsState::new(false));
        let cancel = AtomicBool::new(false);
        let request = || Request {
            path: dir.path().to_str().unwrap().into(),
            limit: 0,
            ..Default::default()
        };
        let Output::Number(cursor) = execute(&state, "directoryOpen", request(), &cancel).unwrap()
        else {
            panic!("cursor")
        };
        assert!(
            matches!(execute(&state, "directoryRead", Request {cursor:cursor as usize,..Default::default()}, &cancel),
            Ok(Output::Entries(entries)) if entries.is_empty())
        );
        execute(
            &state,
            "directoryClose",
            Request {
                cursor: cursor as usize,
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        std::fs::write(dir.path().join("entry"), []).unwrap();
        assert!(matches!(
            execute(&state, "directoryOpen", request(), &cancel),
            Err(FsError::TooLarge { .. })
        ));
        assert!(state.cursors.lock().unwrap().is_empty());
        execute(
            &state,
            "directoryOpen",
            Request {
                limit: 1,
                ..request()
            },
            &cancel,
        )
        .unwrap();
        state.close_all();
        assert!(state.cursors.lock().unwrap().is_empty());
    }

    #[test]
    fn dispatch_and_staging_raii_recover_after_refusal() {
        let state = Arc::new(FsState::new(false));
        let mut guards = Vec::new();
        for _ in 0..DISPATCH_LIMIT {
            guards.push(Budget::reserve(state.clone(), 0).unwrap());
        }
        assert!(matches!(
            Budget::reserve(state.clone(), 0),
            Err(FsError::TooLarge { .. })
        ));
        drop(guards);
        let guard = Budget::reserve(state.clone(), STAGING_LIMIT).unwrap();
        assert!(matches!(
            Budget::reserve(state.clone(), 1),
            Err(FsError::TooLarge { .. })
        ));
        drop(guard);
        assert_eq!(state.dispatches.load(Ordering::Acquire), 0);
        assert_eq!(state.staging.load(Ordering::Acquire), 0);
    }

    #[test]
    fn native_weak_finalization_reclaims_receiver_cycles_and_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = serde_json::to_string(dir.path().join("gc").to_str().unwrap()).unwrap();
        crate::Runtime::new()
            .unwrap()
            .run_source(
                "fs-gc.js",
                &format!(
                    r#"
            import {{createSync}} from "vael:fs";
            for (let pass=0;pass<3;pass++) {{
                (() => {{
                    for (let i=0;i<256;i++) {{
                        const f = createSync({path});
                        f.cycle = f;
                    }}
                }})();
                __vaeljsLiteGc();
            }}
            const file = createSync({path});
            file.close();
        "#
                ),
            )
            .unwrap();
    }
}
