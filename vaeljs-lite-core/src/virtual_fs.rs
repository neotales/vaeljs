//! Bounded, local-only filesystem. Names refer to stable inodes; handles never
//! resolve a path again. Unlinked open inodes retain both content and quota.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt, io,
    rc::Rc,
};

use rquickjs::{
    Array, Class, Ctx, Function, IntoJs, JsLifetime, Object, Result as JsResult, TypedArray, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Constructor,
};

pub(super) const SPECIFIER: &str = "vael:fs";
pub(crate) const MAX_VFS_FILES: usize = 128;
pub(crate) const MAX_VFS_DIRS: usize = 128;
pub(crate) const MAX_VFS_PATH_BYTES: usize = 1024;
pub(crate) const MAX_VFS_DEPTH: usize = 32;
pub(crate) const MAX_VFS_FILE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_VFS_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const MAX_HANDLES: usize = 256;

#[derive(Clone, Debug)]
pub(crate) struct VfsError {
    code: &'static str,
    message: &'static str,
}
impl VfsError {
    fn new(code: &'static str) -> Self {
        Self {
            code,
            message: "Virtual filesystem operation failed",
        }
    }
    pub(crate) fn into_io_error(self) -> io::Error {
        let kind = match self.code {
            "VAEL_FS_NOT_FOUND" => io::ErrorKind::NotFound,
            "VAEL_FS_ALREADY_EXISTS" => io::ErrorKind::AlreadyExists,
            "VAEL_FS_INVALID_PATH" => io::ErrorKind::InvalidInput,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, self)
    }
}
impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for VfsError {}
type VfsResult<T> = std::result::Result<T, VfsError>;
fn error(code: &'static str) -> VfsError {
    VfsError::new(code)
}
fn too_large() -> VfsError {
    error("VAEL_FS_TOO_LARGE")
}
fn missing() -> VfsError {
    error("VAEL_FS_NOT_FOUND")
}
fn bad_resource() -> VfsError {
    error("VAEL_FS_BAD_RESOURCE")
}

type InodeId = u64;
#[derive(Clone, Debug)]
struct Inode {
    bytes: Vec<u8>,
    mtime_ms: f64,
    atime_ms: f64,
    birthtime_ms: f64,
    links: usize,
    open: usize,
}
impl Inode {
    fn new(bytes: Vec<u8>, now: f64) -> Self {
        Self {
            bytes,
            mtime_ms: now,
            atime_ms: now,
            birthtime_ms: now,
            links: 1,
            open: 0,
        }
    }
}
type InodeTable = BTreeMap<InodeId, Inode>;
#[derive(Clone, Debug)]
struct Resource {
    inode: InodeId,
    offset: usize,
    read: bool,
    write: bool,
    append: bool,
    busy: bool,
}
#[derive(Clone, Debug, Default)]
struct ResourceSlot {
    generation: u64,
    resource: Option<Resource>,
}
#[derive(Clone, Debug, Default)]
struct VirtualResourceTable {
    slots: Vec<ResourceSlot>,
}
impl VirtualResourceTable {
    fn reserve(&self) -> VfsResult<usize> {
        self.slots
            .iter()
            .position(|s| s.resource.is_none())
            .or_else(|| (self.slots.len() < MAX_HANDLES).then_some(self.slots.len()))
            .ok_or_else(too_large)
    }
    fn get(&self, slot: usize, generation: u64) -> VfsResult<&Resource> {
        let entry = self.slots.get(slot).ok_or_else(bad_resource)?;
        if entry.generation != generation {
            return Err(bad_resource());
        }
        let resource = entry.resource.as_ref().ok_or_else(bad_resource)?;
        if resource.busy {
            return Err(bad_resource());
        }
        Ok(resource)
    }
}

/// Namespace maps normalized names to stable inode identities. Directory path
/// bytes retain the original VFS namespace accounting; file contents count once.
#[derive(Clone, Debug)]
struct VfsWalkEntry {
    path: String,
    name: String,
    is_file: bool,
    is_directory: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct VirtualFs {
    files: BTreeMap<String, InodeId>,
    dirs: BTreeSet<String>,
    directory_inodes: BTreeMap<String, (InodeId, Inode)>,
    inodes: InodeTable,
    next_inode: InodeId,
    resources: VirtualResourceTable,
    used_slots: usize,
    pending_closes: Rc<RefCell<Vec<(usize, u64)>>>,
    cursors: BTreeMap<u64, VecDeque<(String, bool)>>,
    next_cursor: u64,
    walks: BTreeMap<u64, VecDeque<VfsWalkEntry>>,
    next_walk: u64,
}
impl VirtualFs {
    pub(crate) fn normalize_path(raw: &str) -> VfsResult<String> {
        if raw.is_empty() || raw.contains('\0') {
            return Err(error("VAEL_FS_INVALID_PATH"));
        }
        let mut segments = Vec::new();
        // Count the joined form (`/` + segments + separators) before allocating.
        let mut normalized_len = 1usize;
        for segment in raw.split('/') {
            match segment {
                "" | "." => {}
                ".." => return Err(error("VAEL_FS_INVALID_PATH")),
                segment => {
                    if segments.len() == MAX_VFS_DEPTH {
                        return Err(error("VAEL_FS_INVALID_PATH"));
                    }
                    normalized_len = normalized_len
                        .saturating_add(usize::from(!segments.is_empty()))
                        .saturating_add(segment.len());
                    if normalized_len > MAX_VFS_PATH_BYTES {
                        return Err(error("VAEL_FS_INVALID_PATH"));
                    }
                    segments.push(segment);
                }
            }
        }
        let path = format!("/{}", segments.join("/"));
        Ok(path)
    }

    pub(crate) fn resolve_module_path(base: &str, specifier: &str) -> Result<String, String> {
        if specifier.is_empty() || specifier.contains('\0') {
            return Err("Invalid module path".into());
        }
        let mut parts: Vec<&str> = if specifier.starts_with('/') {
            Vec::new()
        } else {
            let mut parts: Vec<_> = base.split('/').filter(|s| !s.is_empty()).collect();
            parts.pop();
            parts
        };
        for part in specifier.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err("Module escapes virtual root".into());
                    }
                }
                _ => parts.push(part),
            }
        }
        if parts.is_empty() {
            return Err("Module path is a directory".into());
        }
        Self::normalize_path(&format!("/{}", parts.join("/"))).map_err(|e| e.to_string())
    }

    pub(crate) fn new(initial: BTreeMap<String, Vec<u8>>) -> VfsResult<Self> {
        let mut fs = Self {
            files: BTreeMap::new(),
            dirs: BTreeSet::from(["/".into()]),
            directory_inodes: BTreeMap::from([("/".into(), (0, Inode::new(Vec::new(), 0.0)))]),
            inodes: BTreeMap::new(),
            next_inode: 1,
            resources: VirtualResourceTable::default(),
            used_slots: 0,
            pending_closes: Rc::new(RefCell::new(Vec::new())),
            cursors: BTreeMap::new(),
            next_cursor: 1,
            walks: BTreeMap::new(),
            next_walk: 1,
        };
        for (path, bytes) in initial {
            let norm = Self::file_path(&path)?;
            fs.mkdir(Self::parent(&norm), true, 0.0)?;
            fs.write(&norm, &bytes, true, false, false, 0.0)?;
        }
        Ok(fs)
    }
    pub(crate) fn exists_file(&self, path: &str) -> bool {
        Self::file_path(path).is_ok_and(|p| self.files.contains_key(&p))
    }
    pub(crate) fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.files
            .iter()
            .map(|(path, id)| (path.clone(), self.inodes[id].bytes.clone()))
            .collect()
    }
    pub(crate) fn read_file(&self, path: &str, max_bytes: Option<u64>) -> VfsResult<Vec<u8>> {
        let path = Self::file_path(path)?;
        let id = self.file_id(&path)?;
        let bytes = &self.inodes[&id].bytes;
        if max_bytes.is_some_and(|limit| bytes.len() as u64 > limit) {
            return Err(too_large());
        }
        Ok(bytes.clone())
    }
    fn file_path(raw: &str) -> VfsResult<String> {
        if raw.len() > 1 && (raw.ends_with('/') || raw.trim_end_matches('/').ends_with("/.")) {
            return Err(error("VAEL_FS_INVALID_PATH"));
        }
        Self::normalize_path(raw)
    }
    fn parent(path: &str) -> &str {
        match path.rfind('/') {
            Some(0) | None => "/",
            Some(i) => &path[..i],
        }
    }
    fn file_id(&self, path: &str) -> VfsResult<InodeId> {
        if self.dirs.contains(path) {
            return Err(error("VAEL_FS_IS_A_DIRECTORY"));
        }
        self.files.get(path).copied().ok_or_else(missing)
    }
    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.dirs.contains(path)
    }
    fn parent_exists(&self, path: &str) -> VfsResult<()> {
        let parent = Self::parent(path);
        if self.files.contains_key(parent) {
            return Err(error("VAEL_FS_NOT_A_DIRECTORY"));
        }
        if !self.dirs.contains(parent) {
            return Err(missing());
        }
        Ok(())
    }
    fn total_bytes(&self) -> usize {
        self.dirs.iter().map(String::len).sum::<usize>()
            + self.inodes.values().map(|i| i.bytes.len()).sum::<usize>()
    }
    fn preflight(&self, added_files: usize, old_bytes: usize, new_bytes: usize) -> VfsResult<()> {
        if self.inodes.len() + added_files > MAX_VFS_FILES
            || self
                .total_bytes()
                .saturating_sub(old_bytes)
                .checked_add(new_bytes)
                .is_none_or(|n| n > MAX_VFS_TOTAL_BYTES)
        {
            return Err(too_large());
        }
        Ok(())
    }
    fn allocate(&mut self, bytes: Vec<u8>, now: f64) -> InodeId {
        let id = self.next_inode;
        self.next_inode += 1;
        self.inodes.insert(id, Inode::new(bytes, now));
        id
    }
    fn collect(&mut self, id: InodeId) {
        if self
            .inodes
            .get(&id)
            .is_some_and(|i| i.links == 0 && i.open == 0)
        {
            self.inodes.remove(&id);
        }
    }
    fn unlink(&mut self, path: &str) {
        if let Some(id) = self.files.remove(path) {
            self.inodes.get_mut(&id).unwrap().links -= 1;
            self.collect(id);
        }
    }
    fn replace_bytes(&mut self, id: InodeId, bytes: Vec<u8>, now: f64) -> VfsResult<()> {
        if bytes.len() > MAX_VFS_FILE_BYTES {
            return Err(too_large());
        }
        self.preflight(0, self.inodes[&id].bytes.len(), bytes.len())?;
        let inode = self.inodes.get_mut(&id).unwrap();
        inode.bytes = bytes;
        inode.mtime_ms = now;
        Ok(())
    }
    fn write(
        &mut self,
        raw: &str,
        bytes: &[u8],
        create: bool,
        create_new: bool,
        append: bool,
        now: f64,
    ) -> VfsResult<()> {
        let path = Self::file_path(raw)?;
        if self.dirs.contains(&path) {
            return Err(error("VAEL_FS_IS_A_DIRECTORY"));
        }
        self.parent_exists(&path)?;
        if let Some(&id) = self.files.get(&path) {
            if create_new {
                return Err(error("VAEL_FS_ALREADY_EXISTS"));
            }
            let mut data = if append {
                self.inodes[&id].bytes.clone()
            } else {
                Vec::new()
            };
            if data
                .len()
                .checked_add(bytes.len())
                .is_none_or(|n| n > MAX_VFS_FILE_BYTES)
            {
                return Err(too_large());
            }
            data.extend_from_slice(bytes);
            self.replace_bytes(id, data, now)
        } else {
            if !create && !create_new {
                return Err(missing());
            }
            if bytes.len() > MAX_VFS_FILE_BYTES {
                return Err(too_large());
            }
            self.preflight(1, 0, bytes.len())?;
            let id = self.allocate(bytes.to_vec(), now);
            self.files.insert(path, id);
            Ok(())
        }
    }
    fn atomic_write(
        &mut self,
        raw: &str,
        bytes: &[u8],
        overwrite: bool,
        now: f64,
    ) -> VfsResult<()> {
        let path = Self::file_path(raw)?;
        if self.dirs.contains(&path) {
            return Err(error("VAEL_FS_IS_A_DIRECTORY"));
        }
        self.parent_exists(&path)?;
        if !overwrite && self.files.contains_key(&path) {
            return Err(error("VAEL_FS_ALREADY_EXISTS"));
        }
        if bytes.len() > MAX_VFS_FILE_BYTES {
            return Err(too_large());
        }
        // Reserve the staged inode alongside the old inode before publication.
        // Even an unopened target is still live while the atomic data is staged.
        self.preflight(1, 0, bytes.len())?;
        let id = self.allocate(bytes.to_vec(), now);
        self.unlink(&path);
        self.files.insert(path, id);
        Ok(())
    }
    fn mkdir(&mut self, raw: &str, recursive: bool, now: f64) -> VfsResult<()> {
        let path = Self::normalize_path(raw)?;
        if self.exists(&path) {
            return if recursive && self.dirs.contains(&path) {
                Ok(())
            } else {
                Err(error("VAEL_FS_ALREADY_EXISTS"))
            };
        }
        let mut additions = Vec::new();
        if recursive {
            let mut cursor = String::new();
            for part in path[1..].split('/') {
                cursor.push('/');
                cursor.push_str(part);
                if self.files.contains_key(&cursor) {
                    return Err(error("VAEL_FS_NOT_A_DIRECTORY"));
                }
                if !self.dirs.contains(&cursor) {
                    additions.push(cursor.clone());
                }
            }
        } else {
            self.parent_exists(&path)?;
            additions.push(path);
        }
        if self.dirs.len() + additions.len() > MAX_VFS_DIRS {
            return Err(too_large());
        }
        self.preflight(0, 0, additions.iter().map(String::len).sum())?;
        for path in additions {
            let id = self.next_inode;
            self.next_inode += 1;
            self.directory_inodes
                .insert(path.clone(), (id, Inode::new(Vec::new(), now)));
            self.dirs.insert(path);
        }
        Ok(())
    }
    fn entries(&self, raw: &str) -> VfsResult<VecDeque<(String, bool)>> {
        self.entries_limited(raw, usize::MAX)
    }
    fn entries_limited(&self, raw: &str, limit: usize) -> VfsResult<VecDeque<(String, bool)>> {
        let path = Self::normalize_path(raw)?;
        if self.files.contains_key(&path) {
            return Err(error("VAEL_FS_NOT_A_DIRECTORY"));
        }
        if !self.dirs.contains(&path) {
            return Err(missing());
        }
        let mut entries = BTreeMap::new();
        for dir in &self.dirs {
            if dir != "/" && Self::parent(dir) == path {
                if entries.len() == limit {
                    return Err(too_large());
                }
                entries.insert(dir.rsplit('/').next().unwrap().into(), false);
            }
        }
        for file in self.files.keys() {
            if Self::parent(file) == path {
                if entries.len() == limit {
                    return Err(too_large());
                }
                entries.insert(file.rsplit('/').next().unwrap().into(), true);
            }
        }
        Ok(entries.into_iter().collect())
    }
    fn remove(&mut self, raw: &str, recursive: bool) -> VfsResult<()> {
        let path = Self::normalize_path(raw)?;
        if path == "/" {
            return Err(error("VAEL_FS_INVALID_PATH"));
        }
        if self.files.contains_key(&path) {
            Self::file_path(raw)?;
            self.unlink(&path);
            return Ok(());
        }
        if !self.dirs.contains(&path) {
            return Err(missing());
        }
        let prefix = format!("{path}/");
        if !recursive && (!self.entries(&path)?.is_empty()) {
            return Err(error("VAEL_FS_DIRECTORY_NOT_EMPTY"));
        }
        let files: Vec<_> = self
            .files
            .keys()
            .filter(|p| p.starts_with(&prefix))
            .cloned()
            .collect();
        for file in files {
            self.unlink(&file);
        }
        self.dirs.retain(|p| p != &path && !p.starts_with(&prefix));
        self.directory_inodes
            .retain(|p, _| p != &path && !p.starts_with(&prefix));
        Ok(())
    }
    fn rename(&mut self, from: &str, to: &str) -> VfsResult<()> {
        let from = Self::normalize_path(from)?;
        let to = Self::normalize_path(to)?;
        if from == "/" || to == "/" {
            return Err(error("VAEL_FS_INVALID_PATH"));
        }
        if !self.exists(&from) {
            return Err(missing());
        }
        if from == to {
            return Ok(());
        }
        self.parent_exists(&to)?;
        if self.files.contains_key(&from) {
            if self.dirs.contains(&to) {
                return Err(error("VAEL_FS_IS_A_DIRECTORY"));
            }
            self.unlink(&to);
            let id = self.files.remove(&from).unwrap();
            self.files.insert(to, id);
            return Ok(());
        }
        let prefix = format!("{from}/");
        if to.starts_with(&prefix) {
            return Err(error("VAEL_FS_SUBDIRECTORY_MOVE"));
        }
        if self.files.contains_key(&to) {
            return Err(error("VAEL_FS_NOT_A_DIRECTORY"));
        }
        if self.dirs.contains(&to) && !self.entries(&to)?.is_empty() {
            return Err(error("VAEL_FS_DIRECTORY_NOT_EMPTY"));
        }
        let moved_dirs: Vec<_> = self
            .dirs
            .iter()
            .filter(|p| **p == from || p.starts_with(&prefix))
            .map(|p| (p.clone(), format!("{to}{}", &p[from.len()..])))
            .collect();
        let moved_files: Vec<_> = self
            .files
            .keys()
            .filter(|p| p.starts_with(&prefix))
            .map(|p| (p.clone(), format!("{to}{}", &p[from.len()..])))
            .collect();
        for (_, new) in moved_dirs.iter().chain(&moved_files) {
            Self::normalize_path(new)?;
        }
        let old_bytes: usize = moved_dirs.iter().map(|(p, _)| p.len()).sum::<usize>()
            + if self.dirs.contains(&to) { to.len() } else { 0 };
        self.preflight(0, old_bytes, moved_dirs.iter().map(|(_, p)| p.len()).sum())?;
        self.dirs.remove(&to);
        self.directory_inodes.remove(&to);
        for (old, new) in moved_dirs {
            self.dirs.remove(&old);
            let inode = self.directory_inodes.remove(&old).unwrap();
            self.directory_inodes.insert(new.clone(), inode);
            self.dirs.insert(new);
        }
        for (old, new) in moved_files {
            let id = self.files.remove(&old).unwrap();
            self.files.insert(new, id);
        }
        Ok(())
    }
    fn truncate_inode(&mut self, id: InodeId, len: usize, now: f64) -> VfsResult<()> {
        if len > MAX_VFS_FILE_BYTES {
            return Err(too_large());
        }
        self.preflight(0, self.inodes[&id].bytes.len(), len)?;
        let mut bytes = self.inodes[&id].bytes.clone();
        bytes.resize(len, 0);
        self.replace_bytes(id, bytes, now)
    }
    fn require_slots(&self, count: usize) -> VfsResult<()> {
        if count > MAX_HANDLES - self.used_slots {
            return Err(too_large());
        }
        Ok(())
    }

    fn close(&mut self, slot: usize, generation: u64) {
        if let Some(entry) = self.resources.slots.get_mut(slot)
            && entry.generation == generation
            && let Some(resource) = entry.resource.take()
        {
            self.used_slots -= 1;
            let id = resource.inode;
            self.inodes.get_mut(&id).unwrap().open -= 1;
            self.collect(id);
        }
    }
    fn collect_finalized_resources(&mut self) {
        let pending = std::mem::take(&mut *self.pending_closes.borrow_mut());
        for (slot, generation) in pending {
            self.close(slot, generation);
        }
    }
}

/// Engine-native, unforgeable authority. GC and runtime teardown release leases
/// even when the JS FsFile was abandoned without an explicit close.
struct FileToken {
    fs: Rc<RefCell<VirtualFs>>,
    pending_closes: Rc<RefCell<Vec<(usize, u64)>>>,
    slot: usize,
    generation: u64,
}
impl Drop for FileToken {
    fn drop(&mut self) {
        // QuickJS may finalize another token during an allocation inside a
        // dispatch. Never reborrow filesystem state from that GC callback.
        self.pending_closes
            .borrow_mut()
            .push((self.slot, self.generation));
    }
}
impl<'js> Trace<'js> for FileToken {
    fn trace<'a>(&self, _: Tracer<'a, 'js>) {}
}
unsafe impl<'js> JsLifetime<'js> for FileToken {
    type Changed<'to> = FileToken;
}
impl<'js> JsClass<'js> for FileToken {
    const NAME: &'static str = "VirtualFsResource";
    type Mutable = Readable;
    fn prototype(_: &Ctx<'js>) -> JsResult<Option<Object<'js>>> {
        Ok(None)
    }
    fn constructor(_: &Ctx<'js>) -> JsResult<Option<Constructor<'js>>> {
        Ok(None)
    }
}
fn get_vfs(ctx: &Ctx<'_>) -> JsResult<Rc<RefCell<VirtualFs>>> {
    ctx.userdata::<crate::vael::VaelState>()
        .and_then(|s| s.virtual_fs.clone())
        .ok_or(rquickjs::Error::Unknown)
}
fn throw(ctx: &Ctx<'_>, e: VfsError) -> rquickjs::Error {
    if e.code == "VAEL_FS_SUBDIRECTORY_MOVE"
        && let Some(state) = ctx.userdata::<crate::vael::VaelState>()
        && let Some(module) = state.virtual_fs_obj.borrow().as_ref()
        && let Ok(module) = module.clone().restore(ctx)
        && let Ok(class) = module.get::<_, Constructor>("SubdirectoryMoveError")
        && let Ok(value) = class.construct::<_, Value>((".", "."))
    {
        return ctx.throw(value);
    }
    crate::native::throw_coded_error(ctx, None, e.code, e.message)
}
fn flag(options: &Object<'_>, key: &str, default: bool) -> JsResult<bool> {
    Ok(options.get::<_, Option<bool>>(key)?.unwrap_or(default))
}
fn data<'js>(ctx: &Ctx<'js>, request: &Object<'js>) -> JsResult<Vec<u8>> {
    let value = request.get("data")?;
    // Pure-Rust marker inside the callback; `throw` builds a JS error,
    // so it runs only after the `&[u8]` borrow has ended.
    enum CopyBytesError {
        TooLarge,
    }
    let copied =
        crate::native::with_uint8_array_bytes(ctx, &value, "Expected Uint8Array", |bytes| {
            if bytes.len() > MAX_VFS_FILE_BYTES {
                return Ok(Err(CopyBytesError::TooLarge));
            }
            Ok(Ok(bytes.to_vec()))
        })?;
    match copied {
        Ok(bytes) => Ok(bytes),
        Err(CopyBytesError::TooLarge) => Err(throw(ctx, too_large())),
    }
}
fn metadata<'js>(
    ctx: &Ctx<'js>,
    inode: Option<(InodeId, &Inode)>,
    directory: bool,
) -> JsResult<Object<'js>> {
    let o = crate::native::new_null_proto_object(ctx)?;
    let file = !directory;
    for (key, value) in [
        ("isFile", file),
        ("isDirectory", !file),
        ("isSymlink", false),
        ("isBlockDevice", false),
        ("isCharDevice", false),
        ("isFifo", false),
        ("isSocket", false),
        ("readonly", false),
    ] {
        o.set(key, value)?;
    }
    // FS-12: `dev` is non-nullable in the public FileInfo contract; use a
    // stable virtual device id and virtual mode bits instead of null.
    o.set("dev", 0.0)?;
    o.set("mode", if directory { 0o755 } else { 0o644 })?;
    o.set("size", inode.map_or(0, |(_, i)| i.bytes.len()))?;
    o.set("nlink", inode.map_or(1, |(_, i)| i.links))?;
    o.set("modifiedMs", inode.map_or(0.0, |(_, i)| i.mtime_ms))?;
    o.set("accessedMs", inode.map_or(0.0, |(_, i)| i.atime_ms))?;
    o.set("createdMs", inode.map_or(0.0, |(_, i)| i.birthtime_ms))?;
    if let Some((id, _)) = inode {
        o.set("identity", format!("vfs:{id}"))?;
        o.set("ino", id)?;
    }
    Ok(o)
}
fn path_metadata<'js>(ctx: &Ctx<'js>, fs: &VirtualFs, path: &str) -> JsResult<Object<'js>> {
    let path = VirtualFs::normalize_path(path).map_err(|e| throw(ctx, e))?;
    if let Some((id, inode)) = fs.directory_inodes.get(&path) {
        return metadata(ctx, Some((*id, inode)), true);
    }
    let id = fs.file_id(&path).map_err(|e| throw(ctx, e))?;
    metadata(ctx, Some((id, &fs.inodes[&id])), false)
}
fn copy_tree(
    fs: &mut VirtualFs,
    from: &str,
    to: &str,
    overwrite: bool,
    preserve: bool,
    now: f64,
) -> VfsResult<()> {
    if !overwrite && fs.exists(to) {
        return Err(error("VAEL_FS_ALREADY_EXISTS"));
    }
    fs.require_slots(2)?;
    if from == to || to.starts_with(&format!("{from}/")) {
        return Err(error("VAEL_FS_INVALID_ARGUMENT"));
    }
    if fs.dirs.contains(from) {
        if !fs.dirs.contains(to) {
            fs.mkdir(to, false, now)?;
        }
        for (name, _) in fs.entries(from)? {
            copy_tree(
                fs,
                &format!("{}/{name}", from.trim_end_matches('/')),
                &format!("{}/{name}", to.trim_end_matches('/')),
                overwrite,
                preserve,
                now,
            )?;
        }
        if preserve {
            let (_, source) = fs.directory_inodes[from].clone();
            let (_, target) = fs.directory_inodes.get_mut(to).unwrap();
            target.atime_ms = source.atime_ms;
            target.mtime_ms = source.mtime_ms;
        }
    } else {
        let id = fs.file_id(from)?;
        let source = fs.inodes[&id].clone();
        fs.write(to, &source.bytes, true, !overwrite, false, now)?;
        if preserve {
            let target = fs.inodes.get_mut(&fs.files[to]).unwrap();
            target.atime_ms = source.atime_ms;
            target.mtime_ms = source.mtime_ms;
        }
    }
    Ok(())
}

/// Rejects a QuickJS string before `to_cstring` can allocate past the path cap.
fn bounded_js_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> JsResult<String> {
    let Some(js) = value.as_string() else {
        return Err(throw(ctx, error("VAEL_FS_INVALID_PATH")));
    };
    // UTF-16 length is a lower bound on UTF-8 bytes. Reject before to_cstring
    // allocates a huge transcoded buffer.
    let utf16_len = crate::native::js_string_utf16_len(ctx, value).unwrap_or(usize::MAX);
    if utf16_len > MAX_VFS_PATH_BYTES {
        return Err(throw(ctx, error("VAEL_FS_INVALID_PATH")));
    }
    let cstr = js.clone().to_cstring()?;
    if cstr.len() > MAX_VFS_PATH_BYTES {
        return Err(throw(ctx, error("VAEL_FS_INVALID_PATH")));
    }
    std::str::from_utf8(cstr.as_bytes())
        .map(str::to_owned)
        .map_err(|_| throw(ctx, error("VAEL_FS_INVALID_PATH")))
}

fn bounded_option_string<'js>(
    ctx: &Ctx<'js>,
    options: &Object<'js>,
    key: &str,
) -> JsResult<String> {
    match read_optional_bounded_string(ctx, options, key)? {
        Some(value) => Ok(value),
        None => Ok(String::new()),
    }
}

/// `None` for a missing, null, or undefined field. A present string is length-checked
/// before it is converted to a Rust `String`.
fn read_optional_bounded_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
) -> JsResult<Option<String>> {
    let value: Option<Value> = obj.get(key)?;
    match value {
        None => Ok(None),
        Some(value) if value.is_undefined() || value.is_null() => Ok(None),
        Some(value) => Ok(Some(bounded_js_string(ctx, &value)?)),
    }
}

fn dispatch<'js>(ctx: Ctx<'js>, op: String, request: Object<'js>) -> JsResult<Value<'js>> {
    let fs = get_vfs(&ctx)?;
    let mut fs = fs.borrow_mut();
    fs.collect_finalized_resources();
    // Copy the dispatch DTO at the Rust boundary using own data properties.
    let options = crate::native::new_null_proto_object(&ctx)?;
    let input: Option<Value> = request.get("options")?;
    crate::native::parse_options(
        &ctx,
        input.as_ref(),
        "Expected options DTO",
        |_, key, value| options.set(key, value.clone()),
    )?;
    let raw = read_optional_bounded_string(&ctx, &request, "path")?.unwrap_or_default();
    let path = if raw.is_empty() {
        String::new()
    } else {
        VirtualFs::normalize_path(&raw).map_err(|e| throw(&ctx, e))?
    };
    let raw_to = read_optional_bounded_string(&ctx, &request, "to")?;
    let to = raw_to
        .as_deref()
        .map(VirtualFs::normalize_path)
        .transpose()
        .map_err(|e| throw(&ctx, e))?
        .unwrap_or_default();
    // Runtime permission gate (virtual namespace) before any VFS I/O.
    {
        use vaeljs_module_policy::permissions::FsVerb;
        let snap = crate::perm_state::snapshot(&ctx);
        if !snap.fast_path {
            let checks: Vec<(FsVerb, &str)> = match op.as_str() {
                "readFile" | "readTextFile" | "stat" | "lstat" | "isDir" | "isFile"
                | "realpath" | "readlink" => vec![(FsVerb::Read, path.as_str())],
                "directoryOpen" | "walkOpen" => vec![(FsVerb::List, path.as_str())],
                "writeFile" | "writeTextFile" | "writeFileAtomic" | "mkdir" | "ensureDir"
                | "ensureFile" | "mktemp" | "mkdtemp" => vec![(FsVerb::Write, path.as_str())],
                "open" | "create" => {
                    let mut v = Vec::new();
                    if flag(&options, "read", true)? {
                        v.push((FsVerb::Read, path.as_str()));
                    }
                    if flag(&options, "write", false)?
                        || flag(&options, "append", false)?
                        || flag(&options, "truncate", false)?
                        || flag(&options, "create", false)?
                    {
                        v.push((FsVerb::Write, path.as_str()));
                    }
                    v
                }
                "chmod" | "chown" | "utimes" => vec![(FsVerb::Metadata, path.as_str())],
                "truncate" => vec![
                    (FsVerb::Write, path.as_str()),
                    (FsVerb::Metadata, path.as_str()),
                ],
                "rm" | "emptyDir" => vec![(FsVerb::Remove, path.as_str())],
                "rename" | "move" => vec![
                    (FsVerb::Read, path.as_str()),
                    (FsVerb::Remove, path.as_str()),
                    (FsVerb::Write, to.as_str()),
                    (FsVerb::Remove, to.as_str()),
                ],
                "copyFile" => {
                    let mut v = vec![(FsVerb::Read, path.as_str()), (FsVerb::Write, to.as_str())];
                    if flag(&options, "overwrite", false)? {
                        v.push((FsVerb::Remove, to.as_str()));
                    }
                    v
                }
                "cp" => vec![(FsVerb::Read, path.as_str()), (FsVerb::Write, to.as_str())],
                "link" | "ensureLink" => vec![
                    (FsVerb::Read, path.as_str()),
                    (FsVerb::Link, path.as_str()),
                    (FsVerb::Link, to.as_str()),
                ],
                "symlink" | "ensureSymlink" => vec![(FsVerb::Link, to.as_str())],
                "cwd" | "uid" | "gid" | "umask" | "directoryRead" | "directoryClose"
                | "walkRead" | "walkSkip" | "walkClose" => Vec::new(),
                _ => return Err(throw(&ctx, error("VAEL_PERMISSION_DENIED"))),
            };
            for (verb, target) in checks {
                if crate::perm_state::check_fs_virtual_snapshot(&snap, verb, target, "vael:fs", &op)
                    .is_err()
                {
                    return Err(throw(&ctx, error("VAEL_PERMISSION_DENIED")));
                }
            }
            // Recursive descendant authorization before any mutation:
            // every descendant of a `cp` source, `rm -r`, `emptyDir`,
            // `rename`, or `move` target must pass its verb, and `cp` /
            // `rename` / `move` counterparts must pass Write, mirroring
            // the host-filesystem prewalk.
            let recursive = (op == "rm" && flag(&options, "recursive", false)?)
                || op == "emptyDir"
                || op == "cp"
                || op == "rename"
                || op == "move";
            if recursive && fs.dirs.contains(&path) {
                let prefix = format!("{}/", path.trim_end_matches('/'));
                let mut descendants: Vec<String> = fs
                    .files
                    .keys()
                    .chain(fs.dirs.iter())
                    .filter(|key| key.starts_with(&prefix))
                    .cloned()
                    .collect();
                descendants.sort();
                for descendant in &descendants {
                    let rel = descendant.strip_prefix(&prefix).unwrap_or(descendant);
                    let checks_for_descendant: &[(FsVerb, String)] = if op == "cp" {
                        &[
                            (FsVerb::Read, descendant.clone()),
                            (FsVerb::Write, format!("{}/{rel}", to.trim_end_matches('/'))),
                        ]
                    } else if op == "rename" || op == "move" {
                        &[
                            (FsVerb::Read, descendant.clone()),
                            (FsVerb::Remove, descendant.clone()),
                            (FsVerb::Write, format!("{}/{rel}", to.trim_end_matches('/'))),
                        ]
                    } else {
                        &[(FsVerb::Remove, descendant.clone())]
                    };
                    for (verb, target) in checks_for_descendant {
                        if crate::perm_state::check_fs_virtual_snapshot(
                            &snap, *verb, target, "vael:fs", &op,
                        )
                        .is_err()
                        {
                            return Err(throw(&ctx, error("VAEL_PERMISSION_DENIED")));
                        }
                    }
                }
            }
        }
    }
    let now = request.get::<_, Option<f64>>("now")?.unwrap_or(0.0);
    // These local operations hold the VFS borrow throughout; checking
    // capacity here reserves their transient slots until dispatch returns.
    if matches!(
        op.as_str(),
        "readFile"
            | "readTextFile"
            | "writeFile"
            | "writeTextFile"
            | "writeFileAtomic"
            | "mktemp"
            | "ensureFile"
            | "truncate"
    ) {
        fs.require_slots(1).map_err(|e| throw(&ctx, e))?;
    }
    let result: VfsResult<()> = match op.as_str() {
        "chmod" | "chown" | "link" | "ensureLink" | "symlink" | "ensureSymlink" | "readlink"
        | "umask" => Err(error("VAEL_FS_UNSUPPORTED")),
        "cwd" => return "/".into_js(&ctx),
        "uid" | "gid" => return Ok(Value::new_null(ctx)),
        "readFile" | "readTextFile" => {
            let limit = options.get::<_, Option<u64>>("maxBytes")?;
            let bytes = fs.read_file(&raw, limit).map_err(|e| throw(&ctx, e))?;
            let id = fs.files[&path];
            fs.inodes.get_mut(&id).unwrap().atime_ms = now;
            return TypedArray::new(ctx.clone(), bytes)?.into_js(&ctx);
        }
        "writeFile" | "writeTextFile" => fs.write(
            &raw,
            &data(&ctx, &request)?,
            flag(&options, "create", true)?,
            flag(&options, "createNew", false)?,
            flag(&options, "append", false)?,
            now,
        ),
        "writeFileAtomic" => fs.atomic_write(
            &raw,
            &data(&ctx, &request)?,
            flag(&options, "overwrite", true)?,
            now,
        ),
        "stat" | "lstat" => {
            if fs.files.contains_key(&path) {
                VirtualFs::file_path(&raw).map_err(|e| throw(&ctx, e))?;
            }
            return path_metadata(&ctx, &fs, &path)?.into_js(&ctx);
        }
        "realpath" => {
            if !fs.exists(&path) {
                return Err(throw(&ctx, missing()));
            }
            if fs.files.contains_key(&path) {
                VirtualFs::file_path(&raw).map_err(|e| throw(&ctx, e))?;
            }
            return path.into_js(&ctx);
        }
        "isDir" | "isFile" => {
            // FS-12: a trailing slash on a file path is ENOTDIR on native
            // backends, not a valid file lookup.
            let present = if op == "isDir" {
                fs.dirs.contains(&path)
            } else {
                fs.files.contains_key(&path) && VirtualFs::file_path(&raw).is_ok()
            };
            return present.into_js(&ctx);
        }
        "mkdir" => fs.mkdir(&raw, flag(&options, "recursive", false)?, now),
        "ensureDir" => fs.mkdir(&raw, true, now),
        "ensureFile" => {
            if fs.files.contains_key(&path) {
                Ok(())
            } else {
                fs.mkdir(VirtualFs::parent(&path), true, now)
                    .and_then(|()| fs.write(&raw, &[], true, false, false, now))
            }
        }
        "rm" => fs.remove(&raw, flag(&options, "recursive", false)?),
        "emptyDir" => {
            if !fs.exists(&path) {
                fs.mkdir(&path, true, now)
            } else {
                let entries = fs.entries(&path).map_err(|e| throw(&ctx, e))?;
                for (name, _) in entries {
                    fs.remove(&format!("{}/{name}", path.trim_end_matches('/')), true)
                        .map_err(|e| throw(&ctx, e))?;
                }
                Ok(())
            }
        }
        "rename" | "move" => {
            if op == "move" && fs.exists(&to) && !flag(&options, "overwrite", false)? {
                Err(error("VAEL_FS_ALREADY_EXISTS"))
            } else {
                if fs.files.contains_key(&path) {
                    VirtualFs::file_path(&raw).map_err(|e| throw(&ctx, e))?;
                    let raw_to = raw_to
                        .clone()
                        .ok_or_else(|| throw(&ctx, error("VAEL_FS_INVALID_PATH")))?;
                    VirtualFs::file_path(&raw_to).map_err(|e| throw(&ctx, e))?;
                }
                fs.rename(&path, &to)
            }
        }
        "copyFile" | "cp" => {
            if op == "copyFile" {
                VirtualFs::file_path(&raw).map_err(|e| throw(&ctx, e))?;
                let raw_to = raw_to
                    .clone()
                    .ok_or_else(|| throw(&ctx, error("VAEL_FS_INVALID_PATH")))?;
                VirtualFs::file_path(&raw_to).map_err(|e| throw(&ctx, e))?;
                if fs.dirs.contains(&path) {
                    return Err(throw(&ctx, error("VAEL_FS_IS_A_DIRECTORY")));
                }
            }
            copy_tree(
                &mut fs,
                &path,
                &to,
                flag(&options, "overwrite", false)?,
                flag(&options, "preserveTimestamps", false)?,
                now,
            )
        }
        "truncate" | "utimes" => {
            if op == "utimes"
                && let Some((_, inode)) = fs.directory_inodes.get_mut(&path)
            {
                inode.atime_ms = request.get::<_, f64>("atime")? * 1000.0;
                inode.mtime_ms = request.get::<_, f64>("mtime")? * 1000.0;
                return Ok(Value::new_undefined(ctx));
            }
            let id = fs.file_id(&path).map_err(|e| throw(&ctx, e))?;
            if op == "truncate" {
                let len: usize = request.get("len")?;
                fs.truncate_inode(id, len, now)
            } else {
                let inode = fs.inodes.get_mut(&id).unwrap();
                inode.atime_ms = request.get::<_, f64>("atime")? * 1000.0;
                inode.mtime_ms = request.get::<_, f64>("mtime")? * 1000.0;
                Ok(())
            }
        }
        "open" | "create" => {
            VirtualFs::file_path(&raw).map_err(|e| throw(&ctx, e))?;
            fs.require_slots(1).map_err(|e| throw(&ctx, e))?;
            let slot = fs.resources.reserve().map_err(|e| throw(&ctx, e))?;
            let create_new = flag(&options, "createNew", false)?;
            if create_new && fs.exists(&path) {
                return Err(throw(&ctx, error("VAEL_FS_ALREADY_EXISTS")));
            }
            if !fs.exists(&path) {
                fs.write(
                    &path,
                    &[],
                    flag(&options, "create", false)?,
                    create_new,
                    false,
                    now,
                )
                .map_err(|e| throw(&ctx, e))?;
            }
            let id = fs.file_id(&path).map_err(|e| throw(&ctx, e))?;
            if flag(&options, "truncate", false)? {
                fs.truncate_inode(id, 0, now).map_err(|e| throw(&ctx, e))?;
            }
            let resource = Resource {
                inode: id,
                offset: 0,
                read: flag(&options, "read", true)?,
                write: flag(&options, "write", false)? || flag(&options, "append", false)?,
                append: flag(&options, "append", false)?,
                busy: false,
            };
            if slot == fs.resources.slots.len() {
                fs.resources.slots.push(ResourceSlot::default());
            }
            let entry = &mut fs.resources.slots[slot];
            entry.generation += 1;
            let generation = entry.generation;
            entry.resource = Some(resource);
            fs.used_slots += 1;
            fs.inodes.get_mut(&id).unwrap().open += 1;
            let pending_closes = Rc::clone(&fs.pending_closes);
            drop(fs);
            let token = Class::instance(
                ctx.clone(),
                FileToken {
                    fs: get_vfs(&ctx)?,
                    pending_closes,
                    slot,
                    generation,
                },
            )?;
            return token.into_js(&ctx);
        }
        "directoryOpen" => {
            fs.require_slots(1).map_err(|e| throw(&ctx, e))?;
            let limit: usize = request.get("limit")?;
            let entries = fs
                .entries_limited(&path, limit)
                .map_err(|e| throw(&ctx, e))?;
            let id = fs.next_cursor;
            fs.next_cursor += 1;
            fs.cursors.insert(id, entries);
            fs.used_slots += 1;
            return id.into_js(&ctx);
        }
        "directoryRead" => {
            let id: u64 = request.get("cursor")?;
            let limit: usize = request.get("limit")?;
            let entries = fs
                .cursors
                .get_mut(&id)
                .ok_or_else(|| throw(&ctx, bad_resource()))?;
            if limit == 0 && !entries.is_empty() {
                return Err(throw(&ctx, too_large()));
            }
            let array = Array::new(ctx.clone())?;
            for i in 0..limit.min(256).min(entries.len()) {
                let (name, file) = entries.pop_front().unwrap();
                let entry = crate::native::new_null_proto_object(&ctx)?;
                entry.set("name", name)?;
                entry.set("isFile", file)?;
                entry.set("isDirectory", !file)?;
                entry.set("isSymlink", false)?;
                array.set(i, entry)?;
            }
            return array.into_js(&ctx);
        }
        "directoryClose" => {
            if fs
                .cursors
                .remove(&request.get::<_, u64>("cursor")?)
                .is_some()
            {
                fs.used_slots -= 1;
            }
            Ok(())
        }
        "walkOpen" => {
            let follow = options
                .get::<_, Option<bool>>("followSymlinks")?
                .unwrap_or(false);
            let _ = follow; // virtual filesystem has no symlinks
            let include_files = options
                .get::<_, Option<bool>>("includeFiles")?
                .unwrap_or(true);
            let include_dirs = options
                .get::<_, Option<bool>>("includeDirs")?
                .unwrap_or(true);
            let max_depth = options
                .get::<_, Option<f64>>("maxDepth")?
                .map(|n| {
                    if n.is_finite() && n >= 0.0 {
                        n as usize
                    } else {
                        64
                    }
                })
                .unwrap_or(64)
                .min(64);
            if !fs.exists(&path) {
                return Err(throw(&ctx, missing()));
            }
            let root_is_dir = fs.dirs.contains(&path);
            let prefix = if path == "/" {
                "/".to_owned()
            } else {
                format!("{path}/")
            };
            let depth_of = |candidate: &str| -> usize {
                if candidate == path {
                    return 0;
                }
                let rel = candidate.strip_prefix(&prefix).unwrap_or("");
                rel.split('/').filter(|s| !s.is_empty()).count()
            };
            let mut candidates: Vec<VfsWalkEntry> = Vec::new();
            if root_is_dir {
                if include_dirs {
                    candidates.push(VfsWalkEntry {
                        path: path.clone(),
                        name: path.rsplit('/').next().unwrap_or(&path).to_owned(),
                        is_file: false,
                        is_directory: true,
                    });
                }
                for dir in &fs.dirs {
                    if dir != &path && dir.starts_with(&prefix) {
                        let depth = depth_of(dir);
                        if depth <= max_depth && include_dirs {
                            candidates.push(VfsWalkEntry {
                                path: dir.clone(),
                                name: dir.rsplit('/').next().unwrap_or(dir).to_owned(),
                                is_file: false,
                                is_directory: true,
                            });
                        }
                    }
                }
                for file in fs.files.keys() {
                    if file.starts_with(&prefix) {
                        let depth = depth_of(file);
                        if depth <= max_depth && include_files {
                            candidates.push(VfsWalkEntry {
                                path: file.clone(),
                                name: file.rsplit('/').next().unwrap_or(file).to_owned(),
                                is_file: true,
                                is_directory: false,
                            });
                        }
                    }
                }
            } else if include_files {
                candidates.push(VfsWalkEntry {
                    path: path.clone(),
                    name: path.rsplit('/').next().unwrap_or(&path).to_owned(),
                    is_file: true,
                    is_directory: false,
                });
            }
            candidates.sort_by(|a, b| a.path.cmp(&b.path));
            if candidates.len() > 65_536 {
                return Err(throw(&ctx, too_large()));
            }
            fs.require_slots(1).map_err(|e| throw(&ctx, e))?;
            let id = fs.next_walk;
            fs.next_walk += 1;
            fs.walks.insert(id, candidates.into());
            fs.used_slots += 1;
            return id.into_js(&ctx);
        }
        "walkRead" => {
            let id: u64 = request.get("cursor")?;
            let limit: usize = request.get("limit")?;
            let entries = fs
                .walks
                .get_mut(&id)
                .ok_or_else(|| throw(&ctx, bad_resource()))?;
            let count = limit.min(256).min(entries.len());
            let array = Array::new(ctx.clone())?;
            let mut emitted = 0usize;
            for i in 0..count {
                let entry = entries.pop_front().unwrap();
                let directory = entry.is_directory;
                let obj = crate::native::new_null_proto_object(&ctx)?;
                obj.set("path", entry.path)?;
                obj.set("name", entry.name)?;
                obj.set("isFile", entry.is_file)?;
                obj.set("isDirectory", entry.is_directory)?;
                obj.set("isSymlink", false)?;
                array.set(i, obj)?;
                emitted += 1;
                // Stop so the caller can prune before descendants are returned.
                if directory {
                    break;
                }
            }
            let _ = emitted;
            return array.into_js(&ctx);
        }
        "walkSkip" => {
            let id: u64 = request.get("cursor")?;
            let skipped = read_optional_bounded_string(&ctx, &request, "path")?
                .ok_or_else(|| throw(&ctx, error("VAEL_FS_INVALID_PATH")))?;
            let prefix = if skipped.ends_with('/') {
                skipped
            } else {
                format!("{skipped}/")
            };
            let entries = fs
                .walks
                .get_mut(&id)
                .ok_or_else(|| throw(&ctx, bad_resource()))?;
            entries.retain(|entry| !entry.path.starts_with(&prefix));
            Ok(())
        }
        "walkClose" => {
            if fs.walks.remove(&request.get::<_, u64>("cursor")?).is_some() {
                fs.used_slots -= 1;
            }
            Ok(())
        }
        "mktemp" | "mkdtemp" => {
            let dir = {
                let raw = bounded_option_string(&ctx, &options, "dir")?;
                if raw.is_empty() {
                    "/tmp".to_owned()
                } else {
                    raw
                }
            };
            let dir = VirtualFs::normalize_path(&dir).map_err(|e| throw(&ctx, e))?;
            // A failed random source cannot mutate even the virtual temp tree.
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| throw(&ctx, error("VAEL_FS_IO")))?;
            let prefix = bounded_option_string(&ctx, &options, "prefix")?;
            let suffix = bounded_option_string(&ctx, &options, "suffix")?;
            let dir_body = dir.trim_end_matches('/');
            let joined_len = dir_body
                .len()
                .saturating_add(1)
                .saturating_add(prefix.len())
                .saturating_add(32)
                .saturating_add(suffix.len());
            if prefix.len() > MAX_VFS_PATH_BYTES
                || suffix.len() > MAX_VFS_PATH_BYTES
                || joined_len > MAX_VFS_PATH_BYTES
            {
                return Err(throw(&ctx, error("VAEL_FS_INVALID_PATH")));
            }
            let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let target = VirtualFs::normalize_path(&format!("{dir_body}/{prefix}{name}{suffix}"))
                .map_err(|e| throw(&ctx, e))?;
            // FS-04: validate quota/parent state without deep-cloning the
            // entire in-memory filesystem, then commit one new inode/dir.
            let dir_missing = dir == "/tmp" && !fs.exists(&dir);
            if fs.exists(&target) {
                return Err(throw(&ctx, error("VAEL_FS_ALREADY_EXISTS")));
            }
            if !dir_missing {
                let parent = VirtualFs::parent(&target);
                if fs.files.contains_key(parent) {
                    return Err(throw(&ctx, error("VAEL_FS_NOT_A_DIRECTORY")));
                }
                if !fs.dirs.contains(parent) {
                    return Err(throw(&ctx, missing()));
                }
            }
            let added_dirs = usize::from(dir_missing) + usize::from(op == "mkdtemp");
            if fs.dirs.len() + added_dirs > MAX_VFS_DIRS {
                return Err(throw(&ctx, too_large()));
            }
            let added_bytes = (if dir_missing { dir.len() } else { 0 })
                + (if op == "mkdtemp" { target.len() } else { 0 });
            fs.preflight(usize::from(op == "mktemp"), 0, added_bytes)
                .map_err(|e| throw(&ctx, e))?;
            if dir_missing {
                fs.mkdir(&dir, false, now).map_err(|e| throw(&ctx, e))?;
            }
            if op == "mktemp" {
                fs.write(&target, &[], true, true, false, now)
                    .map_err(|e| throw(&ctx, e))?;
            } else {
                fs.mkdir(&target, false, now).map_err(|e| throw(&ctx, e))?;
            }
            return target.into_js(&ctx);
        }
        _ => Err(error("VAEL_FS_UNSUPPORTED")),
    };
    result.map_err(|e| throw(&ctx, e))?;
    Ok(Value::new_undefined(ctx))
}

fn resource_dispatch<'js>(
    ctx: Ctx<'js>,
    token: Class<'js, FileToken>,
    op: String,
    request: Object<'js>,
) -> JsResult<Value<'js>> {
    let token = token.borrow();
    let mut fs = token.fs.borrow_mut();
    fs.collect_finalized_resources();
    if op == "close" {
        fs.close(token.slot, token.generation);
        return Ok(Value::new_undefined(ctx));
    }
    let resource = fs
        .resources
        .get(token.slot, token.generation)
        .map_err(|e| throw(&ctx, e))?
        .clone();
    let id = resource.inode;
    let now = request.get::<_, Option<f64>>("now")?.unwrap_or(0.0);
    match op.as_str() {
        "read" => {
            if !resource.read {
                return Err(throw(&ctx, bad_resource()));
            }
            let len: usize = request.get("length")?;
            let inode = fs.inodes.get_mut(&id).unwrap();
            if len > 0 && resource.offset >= inode.bytes.len() {
                return Ok(Value::new_null(ctx));
            }
            let start = resource.offset.min(inode.bytes.len());
            let end = start.saturating_add(len).min(inode.bytes.len());
            let bytes = inode.bytes[start..end].to_vec();
            inode.atime_ms = now;
            fs.resources.slots[token.slot]
                .resource
                .as_mut()
                .unwrap()
                .offset += bytes.len();
            TypedArray::new(ctx.clone(), bytes)?.into_js(&ctx)
        }
        "write" => {
            if !resource.write {
                return Err(throw(&ctx, bad_resource()));
            }
            let data = data(&ctx, &request)?;
            let current_len = fs.inodes[&id].bytes.len();
            let start = if resource.append {
                current_len
            } else {
                resource.offset
            };
            let end = start
                .checked_add(data.len())
                .filter(|n| *n <= MAX_VFS_FILE_BYTES)
                .ok_or_else(|| throw(&ctx, too_large()))?;
            if !data.is_empty() {
                // FS-04: resize/write the inode in place after the same quota
                // preflight, instead of cloning the whole byte vector.
                let new_len = current_len.max(end);
                fs.preflight(0, current_len, new_len)
                    .map_err(|e| throw(&ctx, e))?;
                let inode = fs.inodes.get_mut(&id).unwrap();
                inode.bytes.resize(new_len, 0);
                inode.bytes[start..end].copy_from_slice(&data);
                inode.mtime_ms = now;
                fs.resources.slots[token.slot]
                    .resource
                    .as_mut()
                    .unwrap()
                    .offset = end;
            }
            data.len().into_js(&ctx)
        }
        "stat" => metadata(&ctx, Some((id, &fs.inodes[&id])), false)?.into_js(&ctx),
        "truncate" => {
            if !resource.write {
                return Err(throw(&ctx, bad_resource()));
            }
            fs.truncate_inode(id, request.get("len")?, now)
                .map_err(|e| throw(&ctx, e))?;
            Ok(Value::new_undefined(ctx))
        }
        "utimes" => {
            let inode = fs.inodes.get_mut(&id).unwrap();
            inode.atime_ms = request.get::<_, f64>("atime")? * 1000.0;
            inode.mtime_ms = request.get::<_, f64>("mtime")? * 1000.0;
            Ok(Value::new_undefined(ctx))
        }
        "sync" | "syncData" => Ok(Value::new_undefined(ctx)),
        "isTerminal" => false.into_js(&ctx),
        _ => Err(throw(&ctx, error("VAEL_FS_UNSUPPORTED"))),
    }
}

/// The shared facade owns all validation, cancellation, streams and traversal.
/// These adapters only schedule local jobs; no HostReactor exists in this path.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> JsResult<Object<'js>> {
    crate::fs_hooks::install(ctx, host(ctx)?)
}

pub(super) fn host<'js>(ctx: &Ctx<'js>) -> JsResult<Object<'js>> {
    let host = crate::native::new_null_proto_object(ctx)?;
    host.set("sync", Function::new(ctx.clone(), dispatch)?)?;
    host.set(
        "resourceSync",
        Function::new(ctx.clone(), resource_dispatch)?,
    )?;
    host.set(
        "registerResource",
        Function::new(ctx.clone(), |_: Value, _: Value| {})?,
    )?;
    host.set("isWindows", false)?;
    let path_factory: Function = ctx.eval(vaeljs_builtins::fs::PATH_FACTORY_SOURCE)?;
    let path_host = crate::native::new_null_proto_object(ctx)?;
    path_host.set("isWindows", false)?;
    path_host.set("readCwd", Function::new(ctx.clone(), || "/")?)?;
    let path: Object = path_factory.call((path_host,))?;
    let adapt: Function = ctx.eval(r#"(host => {
        const path = host.path;
        const parse = path.parse, slice = String.prototype.slice;
        const apply = Reflect.apply;
        path.stripTrailing = value => {
            const root = parse(value).root;
            while (value.length > root.length && value.endsWith("/")) value = apply(slice, value, [0, -1]);
            return value;
        };
        const sync = host.sync, resource = host.resourceSync, now = Date.now;
        host.sync = (op, request) => { request.now = now(); return sync(op, request); };
        host.resourceSync = (token, op, request) => { request.now = now(); return resource(token, op, request); };
        host.async = async (op, request, cancellation) => {
            if (cancellation?.aborted) { const e = new Error("Filesystem operation aborted"); e.code = "VAEL_FS_ABORTED"; throw e; }
            return host.sync(op, request);
        };
        host.resourceAsync = async (token, op, request, cancellation) => {
            if (cancellation?.aborted) { const e = new Error("Filesystem operation aborted"); e.code = "VAEL_FS_ABORTED"; throw e; }
            return host.resourceSync(token, op, request);
        };
        return host;
    })"#)?;
    // path.js returns a frozen API; build the host's private mutable adapter.
    let clone_path: Function = ctx.eval("(path => Object.assign(Object.create(null), path))")?;
    host.set("path", clone_path.call::<_, Object>((path,))?)?;
    let host: Object = adapt.call((host,))?;
    let path: Object = host.get("path")?;
    path.set(
        "resolve",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, parts: rquickjs::function::Rest<Value<'js>>| -> JsResult<String> {
                let mut checked = Vec::with_capacity(parts.0.len());
                let mut joined_len = 0usize;
                for part in &parts.0 {
                    let Some(js) = part.as_string() else {
                        return Err(throw(&ctx, error("VAEL_FS_INVALID_PATH")));
                    };
                    let utf16_len =
                        crate::native::js_string_utf16_len(&ctx, part).unwrap_or(usize::MAX);
                    if utf16_len > MAX_VFS_PATH_BYTES {
                        return Err(throw(&ctx, error("VAEL_FS_INVALID_PATH")));
                    }
                    let cstr = js.clone().to_cstring()?;
                    if cstr.len() > MAX_VFS_PATH_BYTES {
                        return Err(throw(&ctx, error("VAEL_FS_INVALID_PATH")));
                    }
                    let text = std::str::from_utf8(cstr.as_bytes())
                        .map_err(|_| throw(&ctx, error("VAEL_FS_INVALID_PATH")))?;
                    if text.starts_with('/') {
                        joined_len = 0;
                    }
                    joined_len = joined_len
                        .saturating_add(usize::from(joined_len != 0))
                        .saturating_add(text.len());
                    if joined_len > MAX_VFS_PATH_BYTES {
                        return Err(throw(&ctx, error("VAEL_FS_INVALID_PATH")));
                    }
                    checked.push(text.to_owned());
                }
                let mut joined = String::new();
                for part in &checked {
                    if part.starts_with('/') {
                        joined.clear();
                    }
                    if !joined.is_empty() {
                        joined.push('/');
                    }
                    joined.push_str(part);
                }
                if joined.is_empty() {
                    joined.push('/');
                }
                let mut normalized =
                    VirtualFs::normalize_path(&joined).map_err(|e| throw(&ctx, e))?;
                // Preserve file-target syntax for backend validation, including async
                // paths snapshotted by the shared facade before dispatch.
                if normalized != "/" {
                    if joined.ends_with('/') {
                        normalized.push('/');
                    } else if joined.ends_with("/.") {
                        normalized.push_str("/.");
                    }
                }
                Ok(normalized)
            },
        )?,
    )?;
    crate::native::freeze_native(ctx, &path)?;
    Ok(host)
}
