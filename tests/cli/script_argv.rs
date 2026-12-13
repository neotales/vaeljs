#[test]
fn forwards_script_arguments_without_reparsing() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
        import process from 'node:process';
        import { current } from 'vael:os/proc';
        if (globalThis.process !== process || process.argv[0] !== process.execPath ||
            JSON.stringify(process.argv) !== JSON.stringify(current().cmdline)) {
            throw new Error('inconsistent argv');
        }
        console.log(JSON.stringify(process.argv.slice(1)));
    "#;
    std::fs::write(dir.path().join("script.vts"), source).unwrap();
    std::fs::write(dir.path().join("--script.vts"), source).unwrap();
    std::fs::write(dir.path().join("run"), source).unwrap();
    for (args, expected) in [
        (vec!["script.vts", "--help", "foo"], r#"["--help","foo"]"#),
        (
            vec!["run", "--local-cjs-root", ".", "script.vts"],
            r#"["--local-cjs-root",".","script.vts"]"#,
        ),
        (
            vec!["script.vts", "--local-cjs-root", ".", "run"],
            r#"["--local-cjs-root",".","run"]"#,
        ),
        (
            vec![
                "script.vts",
                "--no-config",
                "--allow-scripts",
                "--deny-lifecycle-scripts",
                "--script-key=literal",
            ],
            r#"["--no-config","--allow-scripts","--deny-lifecycle-scripts","--script-key=literal"]"#,
        ),
        (
            vec!["script.vts", "--", "--help", "foo"],
            r#"["--","--help","foo"]"#,
        ),
        (vec!["--", "--script.vts", "--help"], r#"["--help"]"#),
        (
            vec!["-e", source, "--", "--flag", "val"],
            r#"["--flag","val"]"#,
        ),
    ] {
        let output = std::process::Command::new(BIN)
            .current_dir(dir.path())
            .args(["--node-globals", "--no-config"])
            .args(&args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let argv: Vec<String> = serde_json::from_str(stdout.trim()).unwrap();
        let expected_tail: Vec<String> = serde_json::from_str(expected).unwrap();
        assert_eq!(&argv[1..], expected_tail);
        if args[0] == "-e" {
            assert_eq!(argv[0], "[eval]");
        } else {
            let entry = if args[0] == "--" { args[1] } else { args[0] };
            let path = std::path::Path::new(&argv[0]);
            assert!(path.is_absolute(), "{path:?}");
            assert_eq!(
                path.canonicalize().unwrap(),
                dir.path().join(entry).canonicalize().unwrap()
            );
        }
    }
}
