use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn atlas_0010_stdio_binary_pipe_and_empty_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("pipe.mjs");
    fs::write(&probe, include_str!("../js/fixtures/stdio_pipe.mjs")).unwrap();
    for (lane, flags) in [
        ("N", &["--no-node-compat", "--no-node-globals"][..]),
        ("C", &["--no-node-globals"][..]),
        ("G", &["--node-globals"][..]),
    ] {
        if lane == "G" && !cfg!(feature = "node-compat") {
            continue;
        }
        for input in [&[0x00, 0xff, 0xc3, 0x28, 0x0a][..], &[]] {
            let mut cmd = Command::new(BIN);
            cmd.env_remove("VAELJS_NODE_GLOBALS")
                .env_remove("VAELJS_ALLOW_REMOTE")
                .args(["--no-config", "--no-allow-remote"]);
            if cfg!(feature = "npm") {
                cmd.arg("--no-npm");
            }
            let mut child = cmd
                .args(flags)
                .arg(&probe)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, input);
            assert_eq!(output.stderr, [0xc3, 0xa9]);
            println!(
                "{PROG} {lane} 0010: stdout {:02x?} ({} bytes), stderr {:02x?} (2 bytes)",
                output.stdout,
                output.stdout.len(),
                output.stderr,
            );
        }
    }
}
