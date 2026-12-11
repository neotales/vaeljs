//! Shared filesystem export inventory and facade placeholders.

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
    "copy",
    "copyFile",
    "copyFileSync",
    "copySync",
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
    "isNotFoundError",
    "isPermissionDeniedError",
    "isdir",
    "isdirSync",
    "isfile",
    "isfileSync",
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
    "readTextFile",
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
    "utime",
    "utimeSync",
    "walk",
    "walkSync",
    "writeFile",
    "writeFileAtomic",
    "writeFileAtomicSync",
    "writeFileSync",
    "writeTextFile",
    "writeTextFileSync",
];

/// Sorted type-only export names for the parity surface.
pub const TYPE_EXPORTS: &[&str] = &[
    "AtomicWriteOptions",
    "CopyFileOptions",
    "CopyOptions",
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
    "SetRawOptions",
    "SymlinkOptions",
    "WalkEntry",
    "WalkOptions",
    "WriteFileOptions",
    "WriteOptions",
];

/// Placeholder for the shared facade source.
pub const FACADE_JS: &str = include_str!("fs.js");

/// Placeholder for the shared ESM wrapper source.
pub const ESM_JS: &str = include_str!("fs.esm.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventories_are_sorted_disjoint_and_complete() {
        assert_eq!(JS_EXPORTS.len(), 81);
        assert_eq!(TYPE_EXPORTS.len(), 22);
        assert!(JS_EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(TYPE_EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(JS_EXPORTS.iter().all(|name| !TYPE_EXPORTS.contains(name)));
        for name in ["exists", "existsSync", "remove", "readDir"] {
            assert!(!JS_EXPORTS.contains(&name));
        }
    }
}
