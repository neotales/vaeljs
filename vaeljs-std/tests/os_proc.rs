use vaeljs_std::os::{
    MAX_PROCESS_COUNT, ProcError, current_process, find_processes_by_name, get_process,
    is_process_running, list_processes,
};

#[test]
fn process_inspection_queries_current_and_list() {
    let cur = current_process().expect("current_process");
    assert_eq!(cur.pid, std::process::id());
    assert!(!cur.name.is_empty());
    assert!(is_process_running(cur.pid).expect("is_running current"));

    let fetched = get_process(cur.pid)
        .expect("get_process")
        .expect("current process exists");
    assert_eq!(fetched.pid, cur.pid);
    assert_eq!(fetched.name, cur.name);

    let all = list_processes().expect("list_processes");
    assert!(!all.is_empty());
    assert!(all.len() <= MAX_PROCESS_COUNT);
    assert!(all.iter().any(|p| p.pid == cur.pid));

    let found = find_processes_by_name(&cur.name, true).expect("find_by_name");
    assert!(found.iter().any(|p| p.pid == cur.pid));

    let found_ci =
        find_processes_by_name(&cur.name.to_uppercase(), false).expect("find_by_name ci");
    assert!(found_ci.iter().any(|p| p.pid == cur.pid));
}

#[test]
fn process_inspection_handles_missing_and_invalid_inputs() {
    assert!(matches!(get_process(0), Err(ProcError::OutOfRange(_))));
    assert!(matches!(
        is_process_running(0),
        Err(ProcError::OutOfRange(_))
    ));
    assert!(matches!(
        find_processes_by_name("bad\0proc", true),
        Err(ProcError::InvalidInput(_))
    ));

    // Probe a PID extremely unlikely to exist.
    let missing_pid = if cfg!(windows) {
        u32::MAX - 3
    } else {
        i32::MAX as u32
    };
    assert_eq!(get_process(missing_pid).expect("get missing"), None);
    assert!(!is_process_running(missing_pid).expect("is_running missing"));
}
