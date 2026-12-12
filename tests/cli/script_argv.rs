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
    for (args, expected) in [
        (vec!["script.vts", "--help", "foo"], r#"["--help","foo"]"#),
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
        let entry = match args[0] {
            "-e" => "[eval]".to_owned(),
            "--" => dir.path().join(args[1]).to_string_lossy().into_owned(),
            entry => dir.path().join(entry).to_string_lossy().into_owned(),
        };
        assert_eq!(
            stdout.trim(),
            format!(
                "[{},{}",
                serde_json::to_string(&entry).unwrap(),
                &expected[1..]
            )
        );
    }
}
