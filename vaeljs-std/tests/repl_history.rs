//! Bounded REPL history persistence and resolution fixtures.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::tempdir;
use vaeljs_std::os::dirs::{DirEnv, DirPlatform};
use vaeljs_std::repl::{
    HISTORY_MAX_BYTES, HISTORY_MAX_ENTRIES, HistoryChoice, HistoryStore, resolve_history_path,
};

fn create_private(path: &Path, content: &[u8]) {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).expect("create private file");
    file.write_all(content).expect("write fixture");
}

fn linux_env() -> DirEnv {
    DirEnv::mock(DirPlatform::Linux)
}

fn host_env(state: &Path) -> DirEnv {
    if cfg!(target_os = "windows") {
        DirEnv::mock(DirPlatform::Windows).with_var("LOCALAPPDATA", state.display().to_string())
    } else {
        let platform = if cfg!(target_os = "macos") {
            DirPlatform::MacOs
        } else {
            DirPlatform::Linux
        };
        DirEnv::mock(platform).with_var("XDG_STATE_HOME", state.display().to_string())
    }
}

#[test]
fn resolution_precedence_relative_paths_and_platform_fallbacks() {
    let env = linux_env().with_var("VAEL_REPL_HISTORY", "");
    assert_eq!(
        resolve_history_path(
            &env,
            &HistoryChoice::Explicit(PathBuf::from("ignored.hist")),
            Path::new("/work"),
        ),
        None
    );
    assert_eq!(
        resolve_history_path(&env, &HistoryChoice::Disabled, Path::new("/work")),
        None
    );

    let env = linux_env()
        .with_var("VAEL_REPL_HISTORY", "env/hist")
        .with_var("XDG_STATE_HOME", "/state");
    assert_eq!(
        resolve_history_path(&env, &HistoryChoice::Default, Path::new("/work")),
        Some(PathBuf::from("/work/env/hist"))
    );
    assert_eq!(
        resolve_history_path(
            &env,
            &HistoryChoice::Explicit(PathBuf::from("explicit.hist")),
            Path::new("/work"),
        ),
        Some(PathBuf::from("/work/explicit.hist"))
    );

    let env = linux_env().with_var("HOME", "/home/u");
    assert_eq!(
        resolve_history_path(&env, &HistoryChoice::Default, Path::new("/work")),
        Some(PathBuf::from("/home/u/.local/state/vaeljs/repl_history"))
    );

    let env =
        DirEnv::mock(DirPlatform::Windows).with_var("LOCALAPPDATA", r"C:\Users\u\AppData\Local");
    assert_eq!(
        resolve_history_path(&env, &HistoryChoice::Default, Path::new(r"C:\work")),
        Some(
            PathBuf::from(r"C:\Users\u\AppData\Local")
                .join("vaeljs")
                .join("repl_history")
        )
    );

    let env = DirEnv::mock(DirPlatform::MacOs);
    assert_eq!(
        resolve_history_path(&env, &HistoryChoice::Default, Path::new("/work")),
        None
    );
}

#[test]
fn disabled_and_empty_env_never_touch_explicit_paths() {
    let dir = tempdir().expect("temp dir");
    let explicit = dir.path().join("history");
    create_private(&explicit, b"\"keep\"\n");
    let before = fs::read(&explicit).expect("read sentinel");

    let mut store = HistoryStore::open(&linux_env(), &HistoryChoice::Disabled, dir.path());
    assert_eq!(store.path(), None);
    assert!(!store.disk_enabled());
    store.record("1 + 1");
    store.flush();
    assert!(store.take_warning().is_none());
    assert_eq!(store.entries(), &["1 + 1".to_string()]);
    assert_eq!(fs::read(&explicit).expect("read sentinel"), before);

    let env = linux_env().with_var("VAEL_REPL_HISTORY", "");
    let mut store =
        HistoryStore::open(&env, &HistoryChoice::Explicit(explicit.clone()), dir.path());
    assert_eq!(store.path(), None);
    store.record("2 + 2");
    store.flush();
    assert_eq!(fs::read(&explicit).expect("read sentinel"), before);
}

#[test]
fn default_path_creates_private_directories_and_roundtrips_multiline() {
    let dir = tempdir().expect("temp dir");
    let state = dir.path().join("state");
    let env = host_env(&state);
    let mut store = HistoryStore::open(&env, &HistoryChoice::Default, dir.path());
    assert!(store.disk_enabled());
    assert_eq!(
        store.path(),
        Some(state.join("vaeljs").join("repl_history").as_path())
    );
    store.record("line one\nline two");
    store.record("  leading space skipped");
    store.record("   ");
    store.record("second");
    store.record("line one\nline two");
    assert!(store.take_warning().is_none());
    store.flush();
    assert!(store.take_warning().is_none());
    let entries = store.entries().to_vec();
    assert_eq!(
        entries,
        vec!["second".to_string(), "line one\nline two".to_string()]
    );

    let history_path = state.join("vaeljs").join("repl_history");
    let raw = fs::read_to_string(&history_path).expect("history file");
    assert_eq!(raw, "\"second\"\n\"line one\\nline two\"\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let file_mode = fs::metadata(&history_path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(file_mode & 0o777, 0o600);
        let dir_mode = fs::metadata(state.join("vaeljs"))
            .expect("dir metadata")
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
    }

    let reloaded = HistoryStore::open(&env, &HistoryChoice::Default, dir.path());
    assert_eq!(reloaded.entries(), entries.as_slice());
}

#[test]
fn unsafe_corrupt_truncated_and_oversized_files_warn_and_stay_intact() {
    let dir = tempdir().expect("temp dir");
    let env = linux_env();

    // Permissive mode (0644) is rejected without modification.
    #[cfg(unix)]
    {
        let unsafe_path = dir.path().join("unsafe.hist");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
        {
            let mut file = options.open(&unsafe_path).expect("create");
            file.write_all(b"\"safe\"\n").expect("write");
        }
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&unsafe_path, fs::Permissions::from_mode(0o644)).expect("chmod");
        let before = fs::read(&unsafe_path).expect("read");
        let mut store = HistoryStore::open(
            &env,
            &HistoryChoice::Explicit(unsafe_path.clone()),
            dir.path(),
        );
        assert!(!store.disk_enabled());
        assert!(store.take_warning().is_some());
        store.record("3 + 3");
        store.flush();
        assert_eq!(fs::read(&unsafe_path).expect("read"), before);
    }

    // Corrupt / truncated JSONL.
    let corrupt_path = dir.path().join("corrupt.hist");
    create_private(&corrupt_path, b"\"ok\"\nnot-json\n");
    let before = fs::read(&corrupt_path).expect("read");
    let mut store = HistoryStore::open(
        &env,
        &HistoryChoice::Explicit(corrupt_path.clone()),
        dir.path(),
    );
    assert!(!store.disk_enabled());
    assert!(store.take_warning().is_some());
    store.record("4 + 4");
    store.flush();
    assert_eq!(fs::read(&corrupt_path).expect("read"), before);

    let truncated_path = dir.path().join("truncated.hist");
    create_private(&truncated_path, b"\"no-newline\"");
    let before = fs::read(&truncated_path).expect("read");
    let mut store = HistoryStore::open(
        &env,
        &HistoryChoice::Explicit(truncated_path.clone()),
        dir.path(),
    );
    assert!(!store.disk_enabled());
    assert!(store.take_warning().is_some());
    assert_eq!(fs::read(&truncated_path).expect("read"), before);

    // Oversized file (> 1 MiB).
    let oversized_path = dir.path().join("oversized.hist");
    let oversized = vec![b'a'; HISTORY_MAX_BYTES + 1];
    create_private(&oversized_path, &oversized);
    let before = fs::read(&oversized_path).expect("read");
    let store = HistoryStore::open(
        &env,
        &HistoryChoice::Explicit(oversized_path.clone()),
        dir.path(),
    );
    assert!(!store.disk_enabled());
    assert_eq!(fs::read(&oversized_path).expect("read"), before);
}

#[test]
fn explicit_parent_must_exist_and_symlinks_are_refused() {
    let dir = tempdir().expect("temp dir");
    let env = linux_env();
    let missing = dir.path().join("missing").join("history");
    let mut store = HistoryStore::open(&env, &HistoryChoice::Explicit(missing.clone()), dir.path());
    assert!(!store.disk_enabled());
    assert!(store.take_warning().is_some());
    assert!(!dir.path().join("missing").exists());

    #[cfg(unix)]
    {
        let target = dir.path().join("target.hist");
        create_private(&target, b"\"target\"\n");
        let link = dir.path().join("link.hist");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let mut store =
            HistoryStore::open(&env, &HistoryChoice::Explicit(link.clone()), dir.path());
        assert!(!store.disk_enabled());
        assert!(store.take_warning().is_some());
        store.record("5 + 5");
        store.flush();
        assert_eq!(fs::read(&target).expect("read target"), b"\"target\"\n");
    }
}

#[test]
fn existing_default_parent_is_validated_for_private_permissions() {
    let dir = tempdir().expect("temp dir");
    let state = dir.path().join("state");
    let parent = state.join("vaeljs");
    fs::create_dir_all(&parent).expect("create parent");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).expect("chmod");
    }
    let env = host_env(&state);
    let mut store = HistoryStore::open(&env, &HistoryChoice::Default, dir.path());
    #[cfg(unix)]
    {
        assert!(!store.disk_enabled());
        assert!(store.take_warning().is_some());
        assert!(!parent.join("repl_history").exists());
    }
    #[cfg(not(unix))]
    let _ = &mut store;
}

#[test]
fn records_are_bounded_and_encode_only_qualifying_entries() {
    let dir = tempdir().expect("temp dir");
    let env = linux_env();
    let mut store = HistoryStore::open(&env, &HistoryChoice::Disabled, dir.path());
    store.record(&"x".repeat(70_000));
    assert!(store.entries().is_empty());
    for index in 0..(HISTORY_MAX_ENTRIES + 25) {
        store.record(&format!("entry {index}"));
    }
    assert_eq!(store.entries().len(), HISTORY_MAX_ENTRIES);
    let expected_last = format!("entry {}", HISTORY_MAX_ENTRIES + 24);
    assert_eq!(
        store.entries().last().map(String::as_str),
        Some(expected_last.as_str())
    );
    let path = dir.path().join("bounded.hist");
    let mut store = HistoryStore::open(&env, &HistoryChoice::Explicit(path.clone()), dir.path());
    store.record(&"x".repeat(70_000));
    store.record("persisted");
    store.flush();
    let raw = fs::read(&path).expect("read history");
    assert!(raw.len() <= HISTORY_MAX_BYTES);
    assert_eq!(std::str::from_utf8(&raw).expect("utf8"), "\"persisted\"\n");
}

#[test]
fn concurrent_writers_merge_under_lock_and_contention_retries() {
    let dir = tempdir().expect("temp dir");
    let env = linux_env();
    let path = dir.path().join("shared.hist");
    let mut first = HistoryStore::open(&env, &HistoryChoice::Explicit(path.clone()), dir.path());
    let mut second = HistoryStore::open(&env, &HistoryChoice::Explicit(path.clone()), dir.path());
    first.record("first");
    assert!(first.take_warning().is_none());
    second.record("second");
    second.flush();
    assert!(second.take_warning().is_none());
    let raw = fs::read_to_string(&path).expect("shared history");
    assert_eq!(raw, "\"first\"\n\"second\"\n");

    // Hold the sibling lock while recording; entries stay dirty and retry later.
    let lock_path = dir.path().join("shared.hist.lock");
    let mut lock_options = OpenOptions::new();
    lock_options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        lock_options.custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options.open(&lock_path).expect("open lock");
    lock.try_lock().expect("hold exclusive lock");
    let mut third = HistoryStore::open(&env, &HistoryChoice::Explicit(path.clone()), dir.path());
    third.record("third");
    third.record("fourth");
    let during = fs::read_to_string(&path).expect("history during lock");
    assert_eq!(during, "\"first\"\n\"second\"\n");
    drop(lock);
    third.flush();
    assert!(third.take_warning().is_none());
    let after = fs::read_to_string(&path).expect("history after lock");
    assert!(after.contains("\"third\"\n"), "{after}");
    assert!(after.contains("\"fourth\"\n"), "{after}");
    assert!(Path::new(&path).exists());
    let _ = File::open(&lock_path);
}
