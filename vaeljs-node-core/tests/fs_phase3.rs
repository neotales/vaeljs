//! Unit tests for `utimes` and recursive `readdir` used by `node:fs`.

use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

use vaeljs_node_core::fs::{
    FsErrorCode, MAX_READDIR_DEPTH, MkdirOptions, SymlinkKind, WriteOptions, mkdir,
    read_dir_recursive, read_dir_recursive_with_limits, stat, symlink, utimes, write_file,
};

fn sep_join(parts: &[&str]) -> String {
    parts.join(MAIN_SEPARATOR_STR)
}

#[test]
fn utimes_updates_mtime_for_number_and_rejects_non_finite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stamp.txt");
    write_file(&path, b"hello", WriteOptions::default()).unwrap();

    utimes(&path, 1_700_000_000.5, 1_700_000_111.0).unwrap();
    let info = stat(&path).unwrap();
    let mtime = info.modified_ms.expect("mtime");
    assert!(
        (mtime - 1_700_000_111_000).abs() < 2_000,
        "mtime {mtime} was not updated"
    );
    let atime = info.atime_ms.expect("atime");
    assert!(
        (atime - 1_700_000_000_500.0).abs() < 2_000.0,
        "atime {atime} was not updated"
    );

    utimes(&path, -1.5, -2.0).unwrap();
    let pre_epoch = stat(&path).unwrap().modified_ms.expect("pre-epoch mtime");
    assert!(pre_epoch < 0, "expected a pre-epoch mtime, got {pre_epoch}");

    let err = utimes(&path, f64::NAN, 0.0).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidArgument);
    let err = utimes(&path, f64::INFINITY, 1.0).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidArgument);
    let err = utimes("", 0.0, 0.0).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidPath);
}

#[test]
fn utimes_updates_an_owned_directory_on_unix() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("dir");
    mkdir(&nested, MkdirOptions::default()).unwrap();
    match utimes(&nested, 1_600_000_000.0, 1_600_000_000.0) {
        Ok(()) => {
            let info = stat(&nested).unwrap();
            let mtime = info.modified_ms.expect("dir mtime");
            assert!((mtime - 1_600_000_000_000).abs() < 2_000);
        }
        Err(err)
            if cfg!(windows)
                && matches!(
                    err.code(),
                    FsErrorCode::PermissionDenied | FsErrorCode::IsADirectory
                ) => {}
        Err(err) => panic!("unexpected directory utimes error: {err}"),
    }
}

#[test]
fn read_dir_recursive_sorts_and_skips_directory_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    mkdir(&sub, MkdirOptions::default()).unwrap();
    write_file(dir.path().join("b.txt"), b"b", WriteOptions::default()).unwrap();
    write_file(dir.path().join("a.txt"), b"a", WriteOptions::default()).unwrap();
    write_file(sub.join("c.txt"), b"c", WriteOptions::default()).unwrap();

    let link = dir.path().join("loop");
    if let Err(err) = symlink(dir.path(), &link, SymlinkKind::Dir) {
        if cfg!(windows) && err.code() == FsErrorCode::PermissionDenied {
            return;
        }
        panic!("unexpected symlink error: {err}");
    }

    let entries = read_dir_recursive(dir.path()).unwrap();
    let rel: Vec<&str> = entries.iter().map(|e| e.relative_path.as_str()).collect();
    let nested = sep_join(&["sub", "c.txt"]);
    assert_eq!(rel, ["a.txt", "b.txt", "loop", "sub", nested.as_str()]);

    let sub_file = entries
        .iter()
        .find(|e| e.relative_path == sep_join(&["sub", "c.txt"]))
        .expect("nested file");
    assert_eq!(sub_file.name, "c.txt");
    assert_eq!(sub_file.parent_path, sub.to_str().unwrap());
    assert!(sub_file.is_file);

    let link_entry = entries.iter().find(|e| e.name == "loop").expect("symlink");
    assert!(link_entry.is_symlink);
    assert!(!link_entry.is_directory);
    assert!(
        !entries.iter().any(|e| e
            .relative_path
            .starts_with(&format!("loop{MAIN_SEPARATOR}"))),
        "directory symlink must not be traversed"
    );
}

#[test]
fn read_dir_recursive_accepts_depth_64_and_rejects_65() {
    let dir = tempfile::tempdir().unwrap();
    let mut current = dir.path().to_path_buf();
    for i in 0..MAX_READDIR_DEPTH {
        current.push(format!("d{i}"));
        mkdir(&current, MkdirOptions::default()).unwrap();
    }

    let allowed = read_dir_recursive(dir.path()).unwrap();
    assert_eq!(allowed.len(), MAX_READDIR_DEPTH);

    current.push(format!("d{MAX_READDIR_DEPTH}"));
    mkdir(&current, MkdirOptions::default()).unwrap();
    let err = read_dir_recursive(dir.path()).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidArgument);
    let message = err.to_string();
    assert!(
        message.contains("depth"),
        "expected a depth failure, got {message}"
    );
}

#[test]
fn read_dir_recursive_with_limits_rejects_entry_cap_before_unbounded_materialization() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write_file(dir.path().join(name), b"x", WriteOptions::default()).unwrap();
    }

    let err = read_dir_recursive_with_limits(dir.path(), 4, 2).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidArgument);
    let message = err.to_string();
    assert!(
        message.contains("entry"),
        "expected an entry-cap failure, got {message}"
    );

    let entries = read_dir_recursive_with_limits(dir.path(), 4, 4).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["a.txt", "b.txt", "c.txt", "d.txt"]);
}

#[test]
fn read_dir_recursive_with_limits_counts_nested_entries_against_the_same_budget() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    mkdir(&sub, MkdirOptions::default()).unwrap();
    write_file(dir.path().join("a.txt"), b"a", WriteOptions::default()).unwrap();
    write_file(sub.join("nested.txt"), b"n", WriteOptions::default()).unwrap();

    // Root fits in a budget of 2 (`a.txt`, `sub`). Descent then sees `nested.txt`
    // with no remaining budget and fails before that child directory is stored.
    let err = read_dir_recursive_with_limits(dir.path(), 4, 2).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidArgument);
    assert!(err.to_string().contains("entry"), "{err}");

    let entries = read_dir_recursive_with_limits(dir.path(), 4, 3).unwrap();
    assert_eq!(entries.len(), 3);
    let nested = entries
        .iter()
        .find(|e| e.name == "nested.txt")
        .expect("nested file");
    assert_eq!(nested.parent_path, sub.to_str().unwrap());
    assert!(!nested.parent_path.contains('/') || MAIN_SEPARATOR == '/');
}

#[cfg(windows)]
#[test]
fn read_dir_recursive_parent_path_normalizes_forward_slashes() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    mkdir(&sub, MkdirOptions::default()).unwrap();
    write_file(sub.join("a.txt"), b"a", WriteOptions::default()).unwrap();

    let forward = dir.path().to_str().unwrap().replace('\\', "/");
    let entries = read_dir_recursive(&forward).unwrap();
    let child = entries
        .iter()
        .find(|e| e.name == "a.txt")
        .expect("nested file");
    assert!(
        !child.parent_path.contains('/'),
        "parent_path mixed separators: {}",
        child.parent_path
    );
    assert!(child.parent_path.contains('\\'));
}
