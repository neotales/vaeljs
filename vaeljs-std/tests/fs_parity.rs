#![cfg(feature = "fs")]
#![forbid(unsafe_code)]
use std::{
    fs,
    sync::{Arc, Barrier, atomic::AtomicBool},
};
use vaeljs_std::fs::*;

fn code<T: std::fmt::Debug>(result: Result<T, FsError>, expected: FsErrorCode) {
    assert_eq!(result.unwrap_err().code(), expected);
}

#[test]
fn overwrite_move_refuses_ancestor_and_preserves_tree() {
    for child in ["file", "nested"] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("file"), b"source").unwrap();
        fs::write(root.join("nested/keep"), b"sibling").unwrap();
        assert!(matches!(
            move_entry(root.join(child), &root, MoveOptions { overwrite: true }),
            Err(FsError::SubdirectoryMove)
        ));
        assert_eq!(fs::read(root.join("file")).unwrap(), b"source");
        assert_eq!(fs::read(root.join("nested/keep")).unwrap(), b"sibling");
    }
}

#[test]
fn temporary_names_reject_separators_and_windows_colons() {
    let d = tempfile::tempdir().unwrap();
    for prefix in [
        "../x",
        "a/b",
        "a\\b",
        #[cfg(windows)]
        "C:pref",
        #[cfg(windows)]
        "foo:bar",
    ] {
        let options = MakeTempOptions {
            dir: Some(d.path().into()),
            prefix: prefix.into(),
            ..Default::default()
        };
        code(mktemp(options.clone()), FsErrorCode::InvalidArgument);
        code(mkdtemp(options), FsErrorCode::InvalidArgument);
    }
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn temporary_names_allow_unix_colons_in_prefix_and_suffix() {
    let d = tempfile::tempdir().unwrap();
    let options = MakeTempOptions {
        dir: Some(d.path().into()),
        prefix: "run:log-".into(),
        suffix: ":tmp".into(),
    };
    let file = mktemp(options.clone()).unwrap();
    let dir = mkdtemp(options).unwrap();
    assert!(file.is_file());
    assert!(dir.is_dir());
    for path in [file, dir] {
        assert_eq!(path.parent(), Some(d.path()));
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("run:log-") && name.ends_with(":tmp"));
    }
}

#[test]
fn rich_metadata_and_legacy_struct_literals() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    fs::write(&p, b"abc").unwrap();
    utime(&p, 1234.25, 2345.5).unwrap();
    let m = stat_rich(&p).unwrap();
    assert!(m.is_file);
    assert_eq!(m.size, 3);
    assert_eq!(m.mtime_ms, Some(2_345_500));
    assert_eq!(m.modified_ms, m.mtime_ms);
    assert_eq!(m.atime_ms, Some(1_234_250));
    assert_eq!(fstat_rich(&fs::File::open(&p).unwrap()).unwrap(), m);
    #[cfg(unix)]
    {
        assert!(m.ino.is_some());
        assert!(m.mode.is_some());
        assert_eq!(m.is_fifo, Some(false));
    }
    #[cfg(windows)]
    {
        assert_eq!(m.ino, None);
        assert_eq!(m.mode, None);
        assert_eq!(m.is_fifo, None);
    }
    let _ = FileInfo {
        is_file: true,
        is_directory: false,
        is_symlink: false,
        size: 3,
        modified_ms: None,
        readonly: false,
        mode: 0,
        atime_ms: None,
        ctime_ms: None,
        birthtime_ms: None,
        is_fifo: false,
        is_socket: false,
        is_block_device: false,
        is_char_device: false,
        uid: 0,
        gid: 0,
        dev: 0,
        ino: 0,
        nlink: 0,
        rdev: 0,
        blksize: 0,
        blocks: 0,
        atime_ns: None,
        mtime_ns: None,
        ctime_ns: None,
        birthtime_ns: None,
    };
    let _ = ReadOptions { max_bytes: None };
    let _ = WriteOptions {
        create: true,
        create_new: false,
        append: false,
        truncate: true,
        open_flags: 0,
    };
    let _ = AtomicWriteOptions {
        sync: true,
        overwrite: true,
    };
    let _ = MkdirOptions { recursive: false };
    let _ = RemoveOptions { recursive: false };
    let _ = CopyOptions { overwrite: false };
    let _ = CpOptions {
        recursive: false,
        force: true,
        error_on_exist: false,
        dereference: false,
        verbatim_symlinks: false,
        preserve_timestamps: false,
    };
    assert_eq!(EXPORTS, JS_EXPORTS);
    assert_eq!(JS_EXPORTS.len(), 87);
    assert_eq!(TYPE_EXPORTS.len(), 24);
}
#[test]
fn error_codes_causes_and_redaction() {
    assert_eq!(FsError::Aborted.code().as_str(), "VAEL_FS_ABORTED");
    assert_eq!(FsError::BadResource.code().as_str(), "VAEL_FS_BAD_RESOURCE");
    assert_eq!(
        FsError::unsupported("test").code().as_str(),
        "VAEL_FS_UNSUPPORTED"
    );
    let error = FsError::Io {
        reason: "operation failed".into(),
        source: Some(std::io::ErrorKind::CrossesDevices.into()),
    };
    assert!(error.is_cross_device());
    assert_eq!(error.code(), FsErrorCode::Io);
    assert!(!FsError::Aborted.is_cross_device());
    code(stat_rich(""), FsErrorCode::InvalidPath);
    code(stat_rich("no\0path"), FsErrorCode::InvalidPath);
}
#[test]
fn writes_flags_bounds_and_bom() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    code(
        write_file_with_options(
            &p,
            b"x",
            WriteFileOptions {
                create: false,
                ..Default::default()
            },
        ),
        FsErrorCode::NotFound,
    );
    code(
        write_file_with_options(
            &p,
            b"x",
            WriteFileOptions {
                create_new: true,
                append: true,
                ..Default::default()
            },
        ),
        FsErrorCode::InvalidArgument,
    );
    code(
        write_file_with_options(
            &p,
            b"abc",
            WriteFileOptions {
                max_bytes: Some(2),
                ..Default::default()
            },
        ),
        FsErrorCode::TooLarge,
    );
    assert!(!p.exists());
    write_text_file_with_options(&p, "\u{feff}a", WriteFileOptions::default()).unwrap();
    write_file_with_options(
        &p,
        b"b",
        WriteFileOptions {
            append: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fs::read(&p).unwrap(), "\u{feff}ab".as_bytes());
    assert_eq!(
        read_text_file_cancellable(&p, ReadOptions::default(), None).unwrap(),
        "\u{feff}ab"
    );
    write_text_file_cancellable(&p, "\u{feff}ab", WriteFileOptions::default(), None).unwrap();
    code(
        write_file_with_options(
            &p,
            b"x",
            WriteFileOptions {
                create_new: true,
                ..Default::default()
            },
        ),
        FsErrorCode::AlreadyExists,
    );
    assert_eq!(
        read_file_cancellable(&p, ReadOptions { max_bytes: Some(5) }, None)
            .unwrap()
            .len(),
        5
    );
    code(
        read_file_cancellable(&p, ReadOptions { max_bytes: Some(4) }, None),
        FsErrorCode::TooLarge,
    );
    code(
        read_file_cancellable(&p, ReadOptions { max_bytes: Some(0) }, None),
        FsErrorCode::TooLarge,
    );
}
#[test]
fn cancellation_precedes_side_effects_and_large_reads() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    let cancel = AtomicBool::new(true);
    code(
        write_file_cancellable(&p, b"x", WriteFileOptions::default(), Some(&cancel)),
        FsErrorCode::Aborted,
    );
    code(
        write_file_atomic_cancellable(&p, b"x", AtomicFileOptions::default(), Some(&cancel)),
        FsErrorCode::Aborted,
    );
    code(
        read_file_cancellable(&p, ReadOptions::default(), Some(&cancel)),
        FsErrorCode::Aborted,
    );
    assert!(!p.exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
    let bytes = vec![7; 200_000];
    fs::write(&p, &bytes).unwrap();
    assert_eq!(
        read_file_cancellable(&p, ReadOptions::default(), None).unwrap(),
        bytes
    );
    assert_eq!(
        read_file_cancellable(
            &p,
            ReadOptions {
                max_bytes: Some(u64::MAX)
            },
            None
        )
        .unwrap()
        .len(),
        bytes.len()
    );
}
#[test]
fn atomic_modes_no_clobber_and_cleanup() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    write_file_atomic_with_options(&p, b"one", AtomicFileOptions::default()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    code(
        write_file_atomic_with_options(
            &p,
            b"two",
            AtomicFileOptions {
                overwrite: false,
                ..Default::default()
            },
        ),
        FsErrorCode::AlreadyExists,
    );
    assert_eq!(fs::read(&p).unwrap(), b"one");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    code(
        write_file_atomic_with_options(d.path().join("f/"), b"", AtomicFileOptions::default()),
        FsErrorCode::InvalidPath,
    );
    code(
        write_file_atomic_with_options(d.path().join("f/."), b"", AtomicFileOptions::default()),
        FsErrorCode::InvalidPath,
    );
    write_file_atomic_with_options(
        &p,
        b"two",
        AtomicFileOptions {
            mode: Some(0o640),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fs::read(p).unwrap(), b"two");
}
#[test]
fn ensure_file_concurrent_creators_never_truncate() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a/b/f");
    let barrier = Arc::new(Barrier::new(9));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let barrier = barrier.clone();
            let p = &p;
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..30 {
                    ensure_file(p).unwrap();
                }
            });
        }
        barrier.wait();
        ensure_file(&p).unwrap();
        fs::write(&p, b"retain").unwrap();
    });
    assert_eq!(fs::read(&p).unwrap(), b"retain");
    code(ensure_file(d.path()), FsErrorCode::IsADirectory);
    code(ensure_dir(&p), FsErrorCode::NotADirectory);
}
#[test]
fn directories_empty_remove_and_queries() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a/b");
    empty_dir(&p).unwrap();
    ensure_dir(&p).unwrap();
    ensure_file(p.join("f")).unwrap();
    assert!(isdir(&p).unwrap());
    assert!(isfile(p.join("f")).unwrap());
    assert!(!isfile(p.join("f/sub")).unwrap());
    assert!(!isdir(p.join("missing")).unwrap());
    code(isdir(""), FsErrorCode::InvalidPath);
    code(
        rm(&p, RemoveOptions::default()),
        FsErrorCode::DirectoryNotEmpty,
    );
    empty_dir(&p).unwrap();
    assert!(p.is_dir());
    assert_eq!(fs::read_dir(&p).unwrap().count(), 0);
    rm(&p, RemoveOptions::default()).unwrap();
    code(
        empty_dir(d.path().join("a/f/x\0")),
        FsErrorCode::InvalidPath,
    );
}
#[test]
fn temps_are_exclusive_validated_and_private() {
    let d = tempfile::tempdir().unwrap();
    let options = MakeTempOptions {
        dir: Some(d.path().into()),
        prefix: "pre".into(),
        suffix: ".tmp".into(),
    };
    let a = mktemp(options.clone()).unwrap();
    let b = mktemp(options.clone()).unwrap();
    assert_ne!(a, b);
    let name = a.file_name().unwrap().to_str().unwrap();
    assert_eq!(name.len(), 3 + 32 + 4);
    assert!(
        name[3..35]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let dir = mkdtemp(options).unwrap();
    assert!(dir.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(a).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    for prefix in ["../x", "a\\b", "\0"] {
        code(
            mktemp(MakeTempOptions {
                prefix: prefix.into(),
                ..Default::default()
            }),
            FsErrorCode::InvalidArgument,
        );
    }
    code(
        mkdtemp(MakeTempOptions {
            dir: Some(d.path().join("absent")),
            ..Default::default()
        }),
        FsErrorCode::NotFound,
    );
}
#[test]
fn copy_tree_metadata_merge_and_guard() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let dst = d.path().join("dst");
    ensure_file(src.join("a/f")).unwrap();
    fs::write(src.join("a/f"), b"copy").unwrap();
    utime(src.join("a/f"), 100.0, 200.0).unwrap();
    utime(&src, 300.0, 400.0).unwrap();
    copy_entry(
        &src,
        &dst,
        CopyTreeOptions {
            preserve_timestamps: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fs::read(dst.join("a/f")).unwrap(), b"copy");
    assert_eq!(stat_rich(dst.join("a/f")).unwrap().mtime_ms, Some(200_000));
    assert_eq!(stat_rich(&dst).unwrap().mtime_ms, Some(400_000));
    code(
        copy_entry(&src, &dst, CopyTreeOptions::default()),
        FsErrorCode::AlreadyExists,
    );
    ensure_file(dst.join("keep")).unwrap();
    copy_entry(
        &src,
        &dst,
        CopyTreeOptions {
            overwrite: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(dst.join("keep").exists());
    code(
        copy_entry(&src, src.join("a/deep"), CopyTreeOptions::default()),
        FsErrorCode::InvalidArgument,
    );
    code(
        copy_entry(&src, &src, CopyTreeOptions::default()),
        FsErrorCode::InvalidArgument,
    );
    assert!(!src.join("a/deep").exists());
}
#[test]
fn move_no_clobber_same_identity_and_subdirectory_indicator() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a");
    let b = d.path().join("b");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    code(
        move_entry(&a, &b, MoveOptions::default()),
        FsErrorCode::AlreadyExists,
    );
    assert_eq!(fs::read(&a).unwrap(), b"a");
    assert_eq!(fs::read(&b).unwrap(), b"b");
    move_entry(&a, &a, MoveOptions::default()).unwrap();
    move_entry(&a, &b, MoveOptions { overwrite: true }).unwrap();
    assert!(!a.exists());
    assert_eq!(fs::read(&b).unwrap(), b"a");
    move_entry(&b, &a, MoveOptions::default()).unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"a");
    assert!(!b.exists());
    fs::create_dir(&b).unwrap();
    let c = d.path().join("c");
    move_entry(&b, &c, MoveOptions::default()).unwrap();
    assert!(c.is_dir());
    assert!(!b.exists());
    assert!(matches!(
        move_entry(d.path(), d.path().join("nested"), MoveOptions::default()),
        Err(FsError::SubdirectoryMove)
    ));
}
#[test]
fn cwd_ids_times_and_worker_context() {
    assert_eq!(
        cwd().unwrap(),
        std::env::current_dir().unwrap().to_str().unwrap()
    );
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    fs::write(&p, b"abcd").unwrap();
    for time in [f64::NAN, f64::INFINITY, 1e12] {
        code(utime(&p, time, 0.0), FsErrorCode::InvalidArgument);
    }
    utime(&p, -2.0, -1.0).unwrap();
    assert_eq!(stat_rich(&p).unwrap().mtime_ms, Some(-1000));
    truncate(&p, 2).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"ab");
    chown(&p, None, None).unwrap();
    code(
        chown(&p, Some(u32::MAX), None),
        FsErrorCode::InvalidArgument,
    );
    code(
        umask(ProcessFsContext::new(true), Some(0)),
        FsErrorCode::InvalidArgument,
    );
    #[cfg(unix)]
    {
        assert_eq!(uid(), Some(rustix::process::getuid().as_raw()));
        assert_eq!(gid(), Some(rustix::process::getgid().as_raw()));
        assert!(umask(ProcessFsContext::new(true), None).unwrap() <= 0o777);
        code(
            umask(ProcessFsContext::default(), Some(0o1000)),
            FsErrorCode::InvalidArgument,
        );
    }
}
#[test]
fn sorted_utf8_and_walk_depth_order_caps_and_pruning() {
    let d = tempfile::tempdir().unwrap();
    ensure_file(d.path().join("a/sub")).unwrap();
    for name in ["z", "\u{e000}", "\u{10000}"] {
        ensure_file(d.path().join(name)).unwrap();
    }
    let names = readdir_sorted(d.path())
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["a", "z", "\u{e000}", "\u{10000}"]);
    let entries = NativeWalk::new(d.path(), NativeWalkOptions::default())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(entries.len(), 6);
    assert_eq!(entries[1].name, "a");
    assert_eq!(entries[2].name, "sub");
    assert_eq!(
        NativeWalk::new(
            d.path(),
            NativeWalkOptions {
                max_depth: 0,
                ..Default::default()
            }
        )
        .unwrap()
        .count(),
        1
    );
    let err = NativeWalk::new(
        d.path(),
        NativeWalkOptions {
            max_entries: 2,
            ..Default::default()
        },
    )
    .unwrap()
    .find_map(Result::err)
    .unwrap();
    assert_eq!(err.code(), FsErrorCode::TooLarge);
    assert_eq!(err.root, d.path().to_str().unwrap());
    assert_eq!(err.to_string(), "filesystem walk failed");
    let mut walk = NativeWalk::new(d.path(), NativeWalkOptions::default()).unwrap();
    walk.next().unwrap().unwrap();
    walk.skip_descendants();
    assert!(walk.next().is_none());
    let err = NativeWalk::new(d.path().join("absent"), NativeWalkOptions::default())
        .unwrap()
        .next()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code(), FsErrorCode::NotFound);
}
#[test]
fn resources_flags_access_and_eof() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    let t = FileResourceTable::new();
    for options in [
        OpenHandleOptions {
            read: false,
            ..Default::default()
        },
        OpenHandleOptions {
            truncate: true,
            ..Default::default()
        },
        OpenHandleOptions {
            create: true,
            ..Default::default()
        },
        OpenHandleOptions {
            write: true,
            append: true,
            truncate: true,
            ..Default::default()
        },
        OpenHandleOptions {
            append: true,
            create_new: true,
            ..Default::default()
        },
    ] {
        code(t.open(&p, options), FsErrorCode::InvalidArgument);
    }
    assert!(t.is_empty());
    assert!(!p.exists());
    let id = t.create(&p).unwrap();
    assert_eq!(t.write(id, b"abc").unwrap(), 3);
    t.set_mode(id, 0o600).unwrap();
    code(t.set_mode(id, 0o10000), FsErrorCode::InvalidArgument);
    code(
        t.write(id, &vec![0; MAX_HANDLE_BYTES + 1]),
        FsErrorCode::TooLarge,
    );
    code(t.read(id, 1), FsErrorCode::BadResource);
    t.sync(id).unwrap();
    t.sync_data(id).unwrap();
    t.truncate(id, 5).unwrap();
    t.utime(id, 100.0, 200.0).unwrap();
    assert_eq!(t.stat(id).unwrap().size, 5);
    assert_eq!(t.stat(id).unwrap().mtime_ms, Some(200_000));
    assert!(!t.is_terminal(id).unwrap());
    code(t.set_raw(id), FsErrorCode::Unsupported);
    t.close(id).unwrap();
    t.close(id).unwrap();
    let id = t.open(&p, OpenHandleOptions::default()).unwrap();
    assert_eq!(t.read(id, 0).unwrap(), Some(Vec::new()));
    assert_eq!(t.read(id, 100).unwrap().unwrap(), b"abc\0\0");
    assert_eq!(t.read(id, 1).unwrap(), None);
    assert_eq!(t.read(id, 0).unwrap(), Some(Vec::new()));
    code(t.write(id, b""), FsErrorCode::BadResource);
    code(t.truncate(id, 0), FsErrorCode::BadResource);
    code(t.read(id, MAX_HANDLE_BYTES + 1), FsErrorCode::TooLarge);
    code(t.set_mode(id, 0o600), FsErrorCode::BadResource);
}
#[test]
fn resources_generation_foreign_busy_and_teardown() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    let t = FileResourceTable::new();
    let id = t.create(&p).unwrap();
    let other = FileResourceTable::new();
    code(other.stat(id), FsErrorCode::BadResource);
    code(other.close(id), FsErrorCode::BadResource);
    let mut lease = t.acquire(id).unwrap();
    code(t.stat(id), FsErrorCode::BadResource);
    code(t.close(id), FsErrorCode::BadResource);
    lease.write(b"active").unwrap();
    drop(lease);
    t.close(id).unwrap();
    let new = t.create(&p).unwrap();
    assert_ne!(new, id);
    code(t.stat(id), FsErrorCode::BadResource);
    t.close(id).unwrap();
    assert_eq!(t.stat(new).unwrap().size, 0);
    let lease = t.acquire(new).unwrap();
    t.close_all();
    assert_eq!(t.len(), 1);
    code(t.stat(new), FsErrorCode::BadResource);
    code(lease.stat(), FsErrorCode::BadResource);
    drop(lease);
    assert!(t.is_empty());
    code(t.create(&p), FsErrorCode::BadResource);
}
#[test]
fn resource_capacity_is_reserved_before_truncation() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    fs::write(&p, b"preserve").unwrap();
    let t = FileResourceTable::new();
    let mut reservations = Vec::new();
    for _ in 0..MAX_FILE_RESOURCES {
        reservations.push(t.reserve().unwrap());
    }
    assert_eq!(t.len(), 256);
    code(t.create(&p), FsErrorCode::TooLarge);
    assert_eq!(fs::read(&p).unwrap(), b"preserve");
    reservations.pop();
    let id = t.open(&p, OpenHandleOptions::default()).unwrap();
    assert_eq!(t.len(), 256);
    drop(reservations);
    t.close(id).unwrap();
    assert!(t.is_empty());
    code(
        t.open(d.path(), OpenHandleOptions::default()),
        FsErrorCode::IsADirectory,
    );
    assert!(t.is_empty());
    code(
        t.open(d.path().join("absent"), OpenHandleOptions::default()),
        FsErrorCode::NotFound,
    );
    assert!(t.is_empty());
}
#[test]
fn resource_finalization_and_cross_thread_lease() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    let t = FileResourceTable::new();
    let id = t.create(&p).unwrap();
    let mut lease = t.acquire(id).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            lease.write(b"worker").unwrap();
        })
        .join()
        .unwrap();
    });
    t.finalize(id).unwrap();
    code(t.stat(id), FsErrorCode::BadResource);
    assert_eq!(t.len(), 1);
    drop(lease);
    assert!(t.is_empty());
    assert_eq!(fs::read(&p).unwrap(), b"worker");
}
#[test]
fn resource_real_locks_and_cancellation() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    fs::write(&p, b"locks").unwrap();
    let t = FileResourceTable::new();
    let a = t
        .open(
            &p,
            OpenHandleOptions {
                write: true,
                ..Default::default()
            },
        )
        .unwrap();
    let b = t
        .open(
            &p,
            OpenHandleOptions {
                write: true,
                ..Default::default()
            },
        )
        .unwrap();
    t.lock(a, true).unwrap();
    code(t.lock(a, true), FsErrorCode::BadResource);
    let mut lease = t.acquire(b).unwrap();
    code(
        lease.lock_cancellable(true, &AtomicBool::new(true)),
        FsErrorCode::Aborted,
    );
    t.unlock(a).unwrap();
    lease
        .lock_cancellable(false, &AtomicBool::new(false))
        .unwrap();
    lease.unlock().unwrap();
    drop(lease);
    t.lock(a, false).unwrap();
    t.lock(b, false).unwrap();
    t.close(a).unwrap();
    t.unlock(b).unwrap();
    t.unlock(b).unwrap();
}

#[test]
fn concurrent_atomic_publication_has_exactly_one_winner() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("winner");
    let barrier = Barrier::new(8);
    let results = std::thread::scope(|scope| {
        (0..8)
            .map(|value| {
                let path = &path;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    write_file_atomic_with_options(
                        path,
                        [value],
                        AtomicFileOptions {
                            overwrite: false,
                            ..Default::default()
                        },
                    )
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(e) if e.code() == FsErrorCode::AlreadyExists))
            .count(),
        7
    );
    assert_eq!(fs::read(&path).unwrap().len(), 1);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn strict_copy_file_rejects_self_without_touching_legacy_policy() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("f");
    fs::write(&path, b"original").unwrap();
    code(
        copy_file_with_options(&path, &path, CopyOptions::default()),
        FsErrorCode::InvalidArgument,
    );
    copy_file(&path, &path, CopyOptions { overwrite: true }).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn interprocess_lock_child() {
    let Some(path) = std::env::var_os("VAEL_FS_TEST_LOCK_FILE") else {
        return;
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    if std::env::var_os("VAEL_FS_TEST_LOCK_HELD").is_some() {
        assert!(matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)));
        assert!(matches!(
            file.try_lock_shared(),
            Err(fs::TryLockError::WouldBlock)
        ));
    } else {
        file.try_lock().unwrap();
        file.unlock().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn advisory_locks_work_across_processes_and_release_on_close() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("f");
    fs::write(&path, b"locks").unwrap();
    let t = FileResourceTable::new();
    let id = t
        .open(
            &path,
            OpenHandleOptions {
                write: true,
                ..Default::default()
            },
        )
        .unwrap();
    let child = |held: bool| {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "interprocess_lock_child"])
            .env("VAEL_FS_TEST_LOCK_FILE", &path)
            .env_remove("VAEL_FS_TEST_LOCK_HELD");
        if held {
            command.env("VAEL_FS_TEST_LOCK_HELD", "1");
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "lock child failed");
    };
    t.lock(id, true).unwrap();
    child(true);
    t.close(id).unwrap();
    child(false);
}

#[test]
fn walk_hard_depth_cap_and_batch_bound() {
    let d = tempfile::tempdir().unwrap();
    let mut deepest = d.path().to_path_buf();
    for _ in 0..65 {
        deepest.push("d");
    }
    ensure_dir(&deepest).unwrap();
    let error = NativeWalk::new(d.path(), NativeWalkOptions::default())
        .unwrap()
        .find_map(Result::err)
        .unwrap();
    assert_eq!(error.code(), FsErrorCode::TooLarge);
    assert_eq!(
        NativeWalk::new(
            d.path(),
            NativeWalkOptions {
                max_depth: 64,
                ..Default::default()
            }
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .len(),
        65
    );
    let flat = tempfile::tempdir().unwrap();
    for index in 0..300 {
        ensure_file(flat.path().join(index.to_string())).unwrap();
    }
    let mut walk = NativeWalk::new(flat.path(), NativeWalkOptions::default()).unwrap();
    // The root directory ends the batch so a caller can prune before descent.
    assert_eq!(walk.next_batch(1000).len(), 1);
    assert_eq!(walk.next_batch(1000).len(), 256);
    assert_eq!(walk.next_batch(1000).len(), 44);
    assert_eq!(walk.next_batch(1000).len(), 0);
}

#[test]
fn busy_lock_wait_observes_teardown_and_releases_lease() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("locks");
    fs::write(&path, b"locks").unwrap();
    let t = FileResourceTable::new();
    let first = t
        .open(
            &path,
            OpenHandleOptions {
                write: true,
                ..Default::default()
            },
        )
        .unwrap();
    let second = t
        .open(
            &path,
            OpenHandleOptions {
                write: true,
                ..Default::default()
            },
        )
        .unwrap();
    t.lock(first, true).unwrap();
    let mut lease = t.acquire(second).unwrap();
    let (sender, receiver) = channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let result = lease.lock_cancellable(true, &AtomicBool::new(false));
            drop(lease);
            sender.send(result).unwrap();
        });
        assert!(matches!(
            receiver.recv_timeout(Duration::from_millis(75)),
            Err(RecvTimeoutError::Timeout)
        ));
        code(t.close(second), FsErrorCode::BadResource);
        t.close_all();
        code(
            receiver.recv_timeout(Duration::from_secs(2)).unwrap(),
            FsErrorCode::BadResource,
        );
    });
    assert!(t.is_empty());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{PermissionsExt, symlink as native_symlink},
    };

    #[test]
    fn fifo_wait_does_not_hold_the_creation_gate() {
        use rustix::fs::{CWD, Mode, OFlags, openat};
        use std::{process::Command, sync::mpsc, thread, time::Duration};

        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("fifo");
        let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(status.success());
        let (starting, started) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let writer = thread::spawn({
            let fifo = fifo.clone();
            move || {
                starting.send(()).unwrap();
                done.send(write_file_cancellable(
                    &fifo,
                    b"x",
                    WriteFileOptions::default(),
                    None,
                ))
                .unwrap();
            }
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let blocked = finished.recv_timeout(Duration::from_secs(2));
        let (progress, progressed) = mpsc::channel();
        let creator = thread::spawn(move || {
            let result = ProcessFsContext::default()
                .umask(None)
                .and_then(|_| ensure_file(d.path().join("second")));
            // Keep the FIFO's parent alive until the writer is released.
            progress.send((result, d)).unwrap();
        });
        let before_peer = progressed.recv_timeout(Duration::from_secs(2));
        let peer = openat(CWD, &fifo, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty()).unwrap();
        // A nonblocking open must reject the FIFO instead of waiting for a peer.
        let write_result = blocked.expect("FIFO write must fail without blocking");
        assert!(write_result.is_err(), "{write_result:?}");
        writer.join().unwrap();
        drop(peer);
        creator.join().unwrap();
        before_peer
            .expect("mask query and file creation must finish before the FIFO has a peer")
            .0
            .unwrap();
    }

    /// Writerless reads must EOF inside the startup grace. A writer that opens
    /// and closes with no bytes is EOF without that grace on Linux. A writer
    /// that stays open past the grace must still deliver its later bytes.
    #[test]
    fn fifo_read_eof_follows_writer_lifetime() {
        use std::{
            io::Write,
            os::unix::fs::OpenOptionsExt,
            process::Command,
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };

        fn make_fifo() -> (tempfile::TempDir, std::path::PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let fifo = dir.path().join("fifo");
            let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
            assert!(status.success(), "mkfifo failed");
            (dir, fifo)
        }

        fn read_fifo(path: std::path::PathBuf) -> Result<Vec<u8>, FsError> {
            read_file_cancellable_with_budget(path, ReadOptions::default(), None, true, |_| Ok(()))
        }

        fn open_writer_when_reader_ready(path: &std::path::Path) -> fs::File {
            let started = Instant::now();
            loop {
                match fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                    .open(path)
                {
                    Ok(file) => return file,
                    Err(err) if err.raw_os_error() == Some(libc::ENXIO) => {
                        assert!(
                            started.elapsed() < Duration::from_secs(2),
                            "FIFO reader did not connect"
                        );
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(err) => panic!("open FIFO writer: {err}"),
                }
            }
        }

        // No writer ever connects: bounded empty EOF, never an indefinite wait.
        {
            let (dir, fifo) = make_fifo();
            let (done, finished) = mpsc::channel();
            thread::spawn(move || {
                let started = Instant::now();
                let result = read_fifo(fifo);
                let _ = done.send((started.elapsed(), result));
            });
            let (elapsed, result) = finished
                .recv_timeout(Duration::from_millis(2000))
                .expect("writerless FIFO read hung");
            drop(dir);
            assert!(
                result.expect("writerless FIFO").is_empty(),
                "writerless FIFO must return empty EOF"
            );
            assert!(
                elapsed >= Duration::from_millis(400) && elapsed < Duration::from_millis(1500),
                "writerless FIFO read took {elapsed:?}, want the 500ms grace and < 1.5s"
            );
        }

        // Writer opens and closes with zero bytes while the reader is connected.
        {
            let (dir, fifo) = make_fifo();
            let reader_path = fifo.clone();
            let (done, finished) = mpsc::channel();
            thread::spawn(move || {
                let started = Instant::now();
                let result = read_fifo(reader_path);
                let _ = done.send((started.elapsed(), result));
            });
            let writer = open_writer_when_reader_ready(&fifo);
            drop(writer);
            let (elapsed, result) = finished
                .recv_timeout(Duration::from_millis(1500))
                .expect("zero-byte writer FIFO read hung");
            drop(dir);
            assert!(
                result.expect("zero-byte writer").is_empty(),
                "zero-byte writer must return empty EOF"
            );
            assert!(
                elapsed < Duration::from_millis(1500),
                "zero-byte writer read took {elapsed:?}"
            );
            #[cfg(target_os = "linux")]
            assert!(
                elapsed < Duration::from_millis(400),
                "Linux zero-byte writer must not wait out the 500ms grace, took {elapsed:?}"
            );
        }

        // Writer stays open past the 500ms connect grace, then writes and closes.
        {
            let (dir, fifo) = make_fifo();
            let reader_path = fifo.clone();
            let (done, finished) = mpsc::channel();
            thread::spawn(move || {
                let _ = done.send(read_fifo(reader_path));
            });
            let mut writer = open_writer_when_reader_ready(&fifo);
            thread::sleep(Duration::from_millis(650));
            match finished.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                other => {
                    panic!("slow connected writer was dropped at the grace deadline: {other:?}")
                }
            }
            writer.write_all(b"delayed").expect("write delayed payload");
            drop(writer);
            let result = finished
                .recv_timeout(Duration::from_secs(3))
                .expect("slow writer FIFO read hung");
            drop(dir);
            assert_eq!(result.expect("slow writer"), b"delayed");
        }
    }

    #[cfg(feature = "unix")]
    #[test]
    fn unix_worker_may_query_but_not_set_umask() {
        use vaeljs_std::unix::{UnixError, user::umask_for_role};

        // Linux (`/proc/self/status`) and FreeBSD (`KERN_PROC_UMASK` sysctl
        // with the current pid) have non-mutating umask queries; on macOS
        // there is no such probe, so worker queries are refused rather than
        // mutating the host umask to probe it.
        #[cfg(target_os = "linux")]
        {
            let probe_available = std::fs::read_to_string("/proc/self/status")
                .is_ok_and(|s| s.lines().any(|l| l.starts_with("Umask:")));
            if probe_available {
                let current = umask_for_role(true, None).unwrap();
                assert!(current <= 0o777);
                assert!(matches!(
                    umask_for_role(true, Some(current)),
                    Err(UnixError::PermissionDenied(_))
                ));
            } else {
                // Unreadable/missing `/proc/self/status` makes
                // `read_proc_umask` return `None`, so a worker query is
                // refused with `PermissionDenied` instead of mutating the umask.
                assert!(matches!(
                    umask_for_role(true, None),
                    Err(UnixError::PermissionDenied(_))
                ));
                assert!(matches!(
                    umask_for_role(true, Some(0o022)),
                    Err(UnixError::PermissionDenied(_))
                ));
            }
        }
        #[cfg(target_os = "freebsd")]
        {
            let current = umask_for_role(true, None).unwrap();
            assert!(current <= 0o777);
            assert!(matches!(
                umask_for_role(true, Some(current)),
                Err(UnixError::PermissionDenied(_))
            ));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            // macOS has no non-mutating probe, so an unprimed worker query
            // is refused; but sibling tests in this parallel binary may
            // have primed the process-global umask cache, in which case a
            // read-only cached query legitimately succeeds. Mutating
            // (Some) always fails closed for workers.
            match umask_for_role(true, None) {
                Ok(m) => assert!(m <= 0o777, "cached umask {m:o} exceeds 0o777"),
                Err(UnixError::PermissionDenied(_)) => {}
                Err(other) => panic!("unexpected worker umask query error: {other:?}"),
            }
            assert!(matches!(
                umask_for_role(true, Some(0o022)),
                Err(UnixError::PermissionDenied(_))
            ));
        }
    }

    #[test]
    fn write_can_create_the_referent_of_a_dangling_link() {
        let d = tempfile::tempdir().unwrap();
        let link = d.path().join("link");
        native_symlink("file", &link).unwrap();
        write_file_cancellable(&link, b"x", WriteFileOptions::default(), None).unwrap();
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        assert_eq!(fs::read(d.path().join("file")).unwrap(), b"x");
    }

    #[test]
    fn recursive_copy_and_empty_dir_do_not_follow_child_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        let source = d.path().join("source");
        let destination = d.path().join("destination");
        ensure_file(outside.join("keep")).unwrap();
        fs::write(outside.join("keep"), b"protected").unwrap();
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("nested/file"), b"copied").unwrap();
        native_symlink(&outside, source.join("nested/link")).unwrap();
        native_symlink(&outside, &destination).unwrap();

        code(
            copy_entry(&source, &destination, CopyTreeOptions::default()),
            FsErrorCode::AlreadyExists,
        );
        copy_entry(
            &source,
            &destination,
            CopyTreeOptions {
                overwrite: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            fs::read(destination.join("nested/file")).unwrap(),
            b"copied"
        );
        assert_eq!(
            fs::read_link(destination.join("nested/link")).unwrap(),
            outside
        );
        code(
            empty_dir(destination.join("nested/link")),
            FsErrorCode::NotADirectory,
        );
        empty_dir(&destination).unwrap();
        assert!(fs::read_dir(destination).unwrap().next().is_none());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"protected");
    }

    #[test]
    fn resources_keep_open_inode_through_rename_unlink_and_recreation() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("file");
        let moved = d.path().join("moved");
        fs::write(&path, b"old inode").unwrap();
        let t = FileResourceTable::new();
        let id = t
            .open(
                &path,
                OpenHandleOptions {
                    write: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let original = t.stat(id).unwrap().ino;
        rename(&path, &moved).unwrap();
        rm(&moved, RemoveOptions::default()).unwrap();
        fs::write(&path, b"new inode").unwrap();
        assert_eq!(t.stat(id).unwrap().ino, original);
        assert_ne!(stat_rich(&path).unwrap().ino, original);
        assert_eq!(t.stat(id).unwrap().nlink, Some(0));
        assert_eq!(t.read(id, 100).unwrap().unwrap(), b"old inode");
        t.truncate(id, 2).unwrap();
        assert_eq!(t.stat(id).unwrap().size, 2);
        assert_eq!(fs::read(path).unwrap(), b"new inode");
        t.close(id).unwrap();
    }
    #[test]
    fn permission_failures_are_not_missing_or_empty_directories() {
        if uid() == Some(0) {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let protected = d.path().join("protected");
        ensure_file(protected.join("file")).unwrap();
        fs::set_permissions(&protected, fs::Permissions::from_mode(0o0)).unwrap();
        let directory_query = isdir(protected.join("file"));
        let file_query = isfile(protected.join("file"));
        let empty_result = empty_dir(&protected);
        fs::set_permissions(&protected, fs::Permissions::from_mode(0o700)).unwrap();
        code(directory_query, FsErrorCode::PermissionDenied);
        code(file_query, FsErrorCode::PermissionDenied);
        code(empty_result, FsErrorCode::PermissionDenied);
        assert!(protected.join("file").exists());
    }
    #[test]
    fn symlink_parent_dotdot_cannot_bypass_descendant_move_guard() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("source");
        ensure_dir(source.join("sub")).unwrap();
        let alias = d.path().join("alias");
        native_symlink(source.join("sub"), &alias).unwrap();
        assert!(matches!(
            move_entry(&source, alias.join("../new"), MoveOptions::default()),
            Err(FsError::SubdirectoryMove)
        ));
        assert!(!source.join("new").exists());
    }
    #[test]
    fn symlinks_no_follow_ensure_and_identity() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("f");
        fs::write(&file, b"keep").unwrap();
        let linkname = d.path().join("links/l");
        ensure_symlink("../../invalid", &linkname).unwrap_err();
        ensure_symlink("../f", &linkname).unwrap();
        ensure_symlink(".././f", &linkname).unwrap();
        code(ensure_file(&linkname), FsErrorCode::InvalidArgument);
        assert!(lstat_rich(&linkname).unwrap().is_symlink);
        assert!(stat_rich(&linkname).unwrap().is_file);
        let hard = d.path().join("hard/h");
        ensure_link(&file, &hard).unwrap();
        ensure_link(&file, &hard).unwrap();
        code(ensure_link(&file, &linkname), FsErrorCode::AlreadyExists);
        assert_eq!(stat_rich(&file).unwrap().ino, stat_rich(&hard).unwrap().ino);
        let dirlink = d.path().join("dl");
        native_symlink(d.path().join("hard"), &dirlink).unwrap();
        ensure_dir(&dirlink).unwrap();
        code(empty_dir(&dirlink), FsErrorCode::NotADirectory);
        code(
            empty_dir(format!("{}/", dirlink.display())),
            FsErrorCode::NotADirectory,
        );
        let copied_link = d.path().join("copied-link");
        copy_entry(
            format!("{}/", dirlink.display()),
            &copied_link,
            CopyTreeOptions::default(),
        )
        .unwrap();
        assert!(lstat_rich(&copied_link).unwrap().is_symlink);
        let moved_link = d.path().join("moved-link");
        move_entry(
            format!("{}/", copied_link.display()),
            &moved_link,
            MoveOptions::default(),
        )
        .unwrap();
        assert!(lstat_rich(&moved_link).unwrap().is_symlink);
        assert!(hard.exists());
        assert!(
            lstat_rich(format!("{}/", dirlink.display()))
                .unwrap()
                .is_symlink
        );
        code(
            lstat_rich(format!("{}/.", dirlink.display())),
            FsErrorCode::InvalidPath,
        );
        rm(
            format!("{}/", dirlink.display()),
            RemoveOptions { recursive: true },
        )
        .unwrap();
        assert!(hard.exists());
    }
    #[test]
    fn copy_dangling_symlinks_and_destination_safety() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("src");
        let dest = d.path().join("dst");
        symlink_with_options("missing", &source, None).unwrap();
        copy_entry(&source, &dest, CopyTreeOptions::default()).unwrap();
        assert_eq!(
            fs::read_link(&dest).unwrap(),
            std::path::Path::new("missing")
        );
        let root = d.path().join("tree");
        ensure_file(root.join("f")).unwrap();
        let alias = d.path().join("alias");
        native_symlink(&root, &alias).unwrap();
        code(
            copy_entry(&root, alias.join("deep"), CopyTreeOptions::default()),
            FsErrorCode::InvalidArgument,
        );
        assert!(!root.join("deep").exists());
    }
    #[test]
    fn write_mode_applies_to_existing_open_handle_and_mkdir_is_creation_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        fs::write(&p, b"old").unwrap();
        write_file_with_options(
            &p,
            b"new",
            WriteFileOptions {
                mode: Some(0o640),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let dir = d.path().join("dir");
        mkdir_with_mode(&dir, false, Some(0o700)).unwrap();
        mkdir_with_mode(&dir, true, Some(0o777)).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let t = FileResourceTable::new();
        let id = t
            .open(
                &p,
                OpenHandleOptions {
                    mode: Some(0o600),
                    ..Default::default()
                },
            )
            .unwrap();
        t.close(id).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    #[test]
    fn walk_cycles_aliases_dangling_and_invalid_utf8() {
        let d = tempfile::tempdir().unwrap();
        ensure_file(d.path().join("a/f")).unwrap();
        native_symlink(d.path(), d.path().join("a/back")).unwrap();
        native_symlink("a", d.path().join("alias")).unwrap();
        let entries = NativeWalk::new(
            d.path(),
            NativeWalkOptions {
                follow_symlinks: true,
                canonicalize: false,
                ..Default::default()
            },
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
        assert_eq!(entries.len(), 5);
        let canonical = NativeWalk::new(
            d.path(),
            NativeWalkOptions {
                follow_symlinks: true,
                ..Default::default()
            },
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
        assert_eq!(canonical.len(), 3);
        native_symlink("missing", d.path().join("dangling")).unwrap();
        let error = NativeWalk::new(
            d.path(),
            NativeWalkOptions {
                follow_symlinks: true,
                ..Default::default()
            },
        )
        .unwrap()
        .find_map(Result::err)
        .unwrap();
        assert_eq!(error.code(), FsErrorCode::NotFound);
        match fs::write(d.path().join(std::ffi::OsString::from_vec(vec![0xff])), b"") {
            Ok(()) => code(readdir_sorted(d.path()), FsErrorCode::InvalidUtf8),
            Err(err) if err.raw_os_error() == Some(libc::EILSEQ) => {}
            Err(err) => panic!("unexpected error creating non-UTF-8 fixture: {err}"),
        }
    }
    #[test]
    fn atomic_never_follows_destination_link() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("target");
        let dest = d.path().join("dest");
        fs::write(&target, b"protected").unwrap();
        native_symlink(&target, &dest).unwrap();
        code(
            write_file_atomic_with_options(
                &dest,
                b"new",
                AtomicFileOptions {
                    overwrite: false,
                    ..Default::default()
                },
            ),
            FsErrorCode::AlreadyExists,
        );
        write_file_atomic_with_options(&dest, b"new", AtomicFileOptions::default()).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert_eq!(fs::read(&target).unwrap(), b"protected");
        assert!(!lstat_rich(&dest).unwrap().is_symlink);
    }
    #[test]
    fn concurrent_link_and_symlink_ensures_are_idempotent() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("source");
        fs::write(&source, b"retain").unwrap();
        let hard = d.path().join("nested/hard");
        let symbolic = d.path().join("nested/symbolic");
        let barrier = Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let source = &source;
                let hard = &hard;
                let symbolic = &symbolic;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    ensure_link(source, hard).unwrap();
                    ensure_symlink("../source", symbolic).unwrap();
                });
            }
        });
        assert_eq!(
            stat_rich(&source).unwrap().ino,
            stat_rich(&hard).unwrap().ino
        );
        assert_eq!(fs::read(symbolic).unwrap(), b"retain");
    }
}
