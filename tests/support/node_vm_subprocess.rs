use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MEMORY_LIMIT_SOURCE: &str = r#"
import { runInThisContext } from "node:vm";
runInThisContext("const heap = []; for (;;) heap.push(Array(65536).fill(123));", { timeout: 5000 });
"#;

/// Re-run one test in isolation so V8 or QuickJS aborts and hangs are test
/// failures, not reasons to lose the rest of the harness.
pub fn verify_child(test: &str, scenario: &str) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("VAELJS_VM_TEST_CHILD", scenario)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{scenario}: child {status}");
            eprintln!("{scenario}: child {status}");
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{scenario}: VM subprocess exceeded 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
