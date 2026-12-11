#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use vaeljs_node_core::fs::{FdTable, O_CREAT, O_EXCL, O_WRONLY, ProcessFsContext};

#[test]
fn concurrent_mask_queries_and_fd_creation() {
    let temp = tempfile::tempdir().unwrap();
    let context = ProcessFsContext::new(false);
    let worker = ProcessFsContext::new(true);
    assert!(worker.umask(Some(0o777)).is_err());
    let original = context.umask(None).unwrap();
    assert_eq!(worker.umask(None).unwrap(), original);
    let table = Arc::new(Mutex::new(FdTable::new()));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..2000 {
                assert_eq!(worker.umask(None).unwrap(), original);
                assert_eq!(context.umask(Some(original)).unwrap(), original);
            }
        });
        scope.spawn(|| {
            for i in 0..200 {
                let path = temp.path().join(i.to_string());
                let mut table = table.lock().unwrap();
                let fd = table
                    .open(&path, O_CREAT | O_EXCL | O_WRONLY, 0o666)
                    .unwrap();
                table.close(fd).unwrap();
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o666 & !original
                );
            }
        });
    });
}
