//! Engine-independent filesystem policy. Install once during realm bootstrap.
//!
//! # Host hook protocol (W1, version 1)
//!
//! Evaluate [`FACADE_JS`] to obtain `installFs(host)`. Cache its frozen return
//! value as `Vael.getBuiltInModule("vael:fs")`; evaluate [`ESM_JS`] for imports.
//! Install before user code. Hooks and intrinsic constructors are trusted,
//! private, captured bootstrap values, not public user-replaceable globals.
//!
//! ## Inspection and intrinsic hooks
//!
//! * `isProxy(value) -> boolean`: native, total, zero traps, including revoked
//!   and nested proxies. Required, never replace with JS reflection.
//! * `isOrdinaryObject(value) -> boolean`: optional, native and trap-free.
//!   Reject objects with exotic internal brands even if re-prototyped. The
//!   facade still checks prototypes, own keys and data descriptors.
//! * `urlParts(value) -> null | {protocol, username, password, hostname, port,
//!   pathname, search, hash}`: intrinsic URL brand check; strings in every field.
//!   No duck typing/getters. Must work without public global URL.
//! * `signalState(value) -> null | {aborted: boolean, reason: any}`: intrinsic
//!   AbortSignal brand/accessors; `subscribe(signal, callback) -> unsubscribe`
//!   uses captured event methods. Unsubscribe is synchronous and idempotent.
//! * `bytes(value, copy) -> Uint8Array`: accept only intrinsic Uint8Array,
//!   reject proxies/detached/shared/resizable/out-of-bounds views with TypeError.
//!   `copy=true` snapshots bytes immediately; false returns a pristine intrinsic
//!   alias of the same backing store/offset/length, without consulting user own
//!   `buffer`/`length`/`byteOffset` properties. Neither result exposes caller
//!   accessors. Revalidation of the original target remains required on reads.
//! * `streamReader(value, acquire) -> null | reader`: brand without user code.
//!   False only brands (must not acquire); true gets an intrinsic reader and
//!   rejects locked streams. Reader has bound intrinsic `read`, `cancel`,
//!   `releaseLock` methods. Reject proxies before branding.
//! * `encode(string) -> Uint8Array`, `decode(Uint8Array) -> string`: UTF-8,
//!   strict decode preserving BOM; malformed decode throws INVALID_UTF8.
//! * `ReadableStream`, `WritableStream`, `disposeSymbol`, `asyncDisposeSymbol`:
//!   private intrinsic Web constructors and Symbol.dispose/Symbol.asyncDispose,
//!   independent of Node/global installation.
//! * `isWindows: boolean`, `path: {resolve, normalize, stripTrailing, basename,
//!   join, isAbsolute, parse}`: trusted lexical path functions using backend
//!   dialect/cwd. `parse` returns `{root}` (additional fields ignored).
//!   `resolve(...strings)` and `join(...strings)` are variadic, with the same
//!   drive-relative/rooted semantics as the shared vael:path dialect.
//!   `stripTrailing` preserves filesystem roots. VFS normalization/quotas and
//!   native namespace validation remain mandatory backend checks.
//!
//! ## Dispatch DTOs
//!
//! `sync(op, request) -> value`, `async(op, request, cancellation) -> Promise`.
//! Op names are unsuffixed public operations, plus directoryOpen/Read/Close.
//! Requests are owned snapshots: `path`, second path `to`, `options` with
//! canonical public option names; chmod `mode`, chown `uid/gid`, truncate `len`,
//! utimes `atime/mtime` (epoch seconds), writes `data` (owned Uint8Array).
//! Helpers use `{}`; umask mutation uses `{mask}`. `create` carries explicit
//! open flags. Backend implements ensure/cp/move/temp/isDir/isFile semantics.
//! Native async path operands are anchored to cwd at invocation without
//! collapsing `.` or `..`; symlink target text stays literal. Adapters must
//! not apply lexical `resolve` to these paths (including the `to` operand).
//! Iterator and temp-dir paths that need native cwd anchoring must retain
//! their unsimplified suffixes too. VFS must validate raw path components
//! before lexical normalization, including the initial walk root.
//! Signals stay on the engine thread; never send JS `options.signal` to workers.
//! Cancellation is null or `{aborted:boolean}` shared by reference on the JS
//! thread: bridge it to an engine-neutral atomic flag, observing mutations.
//! Dispatch checks cancellation between <=64 KiB slices and before publication;
//! settlement collects all active native work. No synchronous I/O async fallback.
//!
//! Values: void operations return undefined, predicates boolean, paths strings,
//! readFile/readTextFile raw owned Uint8Array, open/create opaque resource token.
//! stat/lstat/resource stat return metadata DTO with public FileInfo scalar
//! fields plus `accessedMs`, `createdMs` (nullable epoch milliseconds), and
//! optional `identity` (collision-free string from full-width native identity).
//! `modifiedMs` supplies mtime; never pre-round identities through JS numbers.
//! No DTO Date fields. Fresh Dates and frozen public records are facade-owned.
//!
//! `directoryOpen({path,limit}) -> cursor`: reserve before materialization, never
//! acquire/store more than limit entries. `directoryRead({cursor,limit})` returns
//! <=min(limit,256) DirEntry DTOs, [] on EOF; directoryClose({cursor}) releases
//! everything, including on early return/failure. No dot entries; strict UTF-8.
//! A read probes one extra entry to detect overflow but must not store it.
//! In particular, limit 0 returns [] only at EOF; any remaining entry throws
//! TOO_LARGE. directoryOpen may perform that probe itself before returning.
//!
//! ## Resources, errors, and ownership
//!
//! `resourceSync(token, op, request)` and
//! `resourceAsync(token, op, request, cancellation)` use unsuffixed FsFile
//! method names. read request `{length,data}`: data is engine-thread-only root;
//! workers receive length, return owned Uint8Array prefix or null EOF. Recheck
//! original backing-store identity/detachment/offset/capacity before copy-back.
//! write request `{data}` returns partial byte count. truncate `{len}`, utimes
//! `{atime,mtime}`, lock `{exclusive}`; all others `{}`. Zero-length read returns
//! empty bytes, never null. Close synchronous/idempotent; backend enforces
//! generation/runtime/access/busy checks even if called outside this facade.
//! `registerResource(receiver, token)` installs engine-native weak finalization
//! without retaining receiver; native RAII collects active leases on teardown.
//! Every temporary stream handle reserves from the same 256-resource budget.
//! Backend also enforces 256 dispatches/32 MiB staging, masks, worker authority,
//! native/VFS capabilities and quotas. No public token/rid/fd properties.
//!
//! Throw/reject path-redacted Error with own data `code: "VAEL_FS_*"`; TypeError
//! and RangeError carry no code. Backend never includes raw OS diagnostics.
//! NOT_FOUND/ALREADY_EXISTS are converted to realm classes by the facade.
//! Move descendant refusal must throw a realm SubdirectoryMoveError (bridge may
//! retain the installed class privately). No user-controlled messages are read.
//! Cleanup failures must not replace the first operational failure.

/// Canonical filesystem module specifier.
pub const SPECIFIER: &str = "vael:fs";

/// Sorted runtime export names for the coordinated parity surface.
pub const JS_EXPORTS: &[&str] = &[
    "AlreadyExistsError",
    "NotFoundError",
    "SubdirectoryMoveError",
    "WalkError",
    "chmod",
    "chmodSync",
    "chown",
    "chownSync",
    "copyFile",
    "copyFileSync",
    "cp",
    "cpSync",
    "create",
    "createSync",
    "cwd",
    "emptyDir",
    "emptyDirSync",
    "ensureDir",
    "ensureDirSync",
    "ensureFile",
    "ensureFileSync",
    "ensureLink",
    "ensureLinkSync",
    "ensureSymlink",
    "ensureSymlinkSync",
    "expandGlob",
    "expandGlobSync",
    "gid",
    "isAlreadyExistsError",
    "isDir",
    "isDirSync",
    "isFile",
    "isFileSync",
    "isNotFoundError",
    "isPermissionDeniedError",
    "link",
    "linkSync",
    "lstat",
    "lstatSync",
    "mkdir",
    "mkdirSync",
    "mkdtemp",
    "mkdtempSync",
    "mktemp",
    "mktempSync",
    "move",
    "moveSync",
    "open",
    "openSync",
    "readFile",
    "readFileSync",
    "readJson",
    "readJsonSync",
    "readTextFile",
    "readTextFileLines",
    "readTextFileLinesSync",
    "readTextFileSync",
    "readdir",
    "readdirSync",
    "readlink",
    "readlinkSync",
    "realpath",
    "realpathSync",
    "rename",
    "renameSync",
    "rm",
    "rmSync",
    "stat",
    "statSync",
    "symlink",
    "symlinkSync",
    "truncate",
    "truncateSync",
    "uid",
    "umask",
    "utimes",
    "utimesSync",
    "walk",
    "walkSync",
    "writeFile",
    "writeFileAtomic",
    "writeFileAtomicSync",
    "writeFileSync",
    "writeJson",
    "writeJsonSync",
    "writeTextFile",
    "writeTextFileSync",
];

/// Sorted type-only export names for the parity surface.
pub const TYPE_EXPORTS: &[&str] = &[
    "AtomicWriteOptions",
    "CopyFileOptions",
    "CopyOptions",
    "CpOptions",
    "DirEntry",
    "ExpandGlobOptions",
    "FileInfo",
    "FsErrorCode",
    "FsFile",
    "GlobOptions",
    "MakeTempOptions",
    "MkdirOptions",
    "MoveOptions",
    "OpenOptions",
    "ReadFileOptions",
    "ReadOptions",
    "RemoveOptions",
    "RmOptions",
    "SetRawOptions",
    "SymlinkOptions",
    "WalkEntry",
    "WalkOptions",
    "WriteFileOptions",
    "WriteOptions",
];

/// Factory expression with a private bounded matcher in the same lexical scope.
pub const FACADE_JS: &str = concat!(
    "(function () {\n",
    include_str!("fs_glob.js"),
    "\n",
    include_str!("fs.js"),
    "\nreturn installFs;\n})()"
);

/// Identity-preserving ESM wrapper, without a default export.
pub const ESM_JS: &str = include_str!("fs.esm.js");

/// Shared lexical path factory expression for filesystem adapters.
pub const PATH_FACTORY_SOURCE: &str = concat!("(\n", include_str!("path.js"), "\n)");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventories_are_sorted_disjoint_and_complete() {
        assert_eq!(JS_EXPORTS.len(), 87);
        assert_eq!(TYPE_EXPORTS.len(), 24);
        assert!(JS_EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(TYPE_EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(JS_EXPORTS.iter().all(|name| !TYPE_EXPORTS.contains(name)));
        for name in [
            "exists",
            "existsSync",
            "remove",
            "readDir",
            "copy",
            "copySync",
            "utime",
            "utimeSync",
            "isdir",
            "isdirSync",
            "isfile",
            "isfileSync",
        ] {
            assert!(!JS_EXPORTS.contains(&name));
        }
    }

    #[test]
    fn esm_bindings_match_canonical_inventory() {
        let bindings: Vec<&str> = ESM_JS
            .lines()
            .filter_map(|line| line.strip_prefix("export const "))
            .map(|line| line.split(" = ").next().unwrap())
            .collect();
        assert_eq!(bindings, JS_EXPORTS);
        assert!(!ESM_JS.contains("export default"));
        for name in JS_EXPORTS {
            assert!(ESM_JS.contains(&format!("export const {name} = fs.{name};")));
        }
        assert!(FACADE_JS.contains("function installFs(host)"));
        assert!(FACADE_JS.contains("function createFsGlob("));
    }

    #[test]
    fn javascript_sources_parse_and_fake_host_contract_passes() {
        // This tests the public factory through its actual host boundary.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for source in ["fs.js", "fs_glob.js"] {
            let status = std::process::Command::new("node")
                .arg("--check")
                .arg(root.join("src").join(source))
                .status()
                .expect("node is required for shared fs syntax verification");
            assert!(status.success(), "invalid JS source: {source}");
        }
        let output = std::process::Command::new("node")
            .arg("--test")
            .arg(root.join("src/fs_test.mjs"))
            .output()
            .expect("node is required for shared fs host contract verification");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
