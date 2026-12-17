use std::collections::BTreeMap;

#[cfg(unix)]
use vaeljs_std::env::StdEnvError;
use vaeljs_std::env::{
    AllowedCommand, CommandSubstitutionOptions, EnvDiff, EnvErrorCode, ExpandOptions,
    MemoryEnvStore, Platform, Shell, expand, is_url_like, parse_shell,
};

#[test]
fn memory_store_respects_unix_and_windows_key_casing() {
    let mut unix = MemoryEnvStore::new(Platform::Unix);
    unix.set("PATH", "/usr/bin").unwrap();
    assert!(unix.has("PATH"));
    assert!(!unix.has("Path"));
    assert_eq!(unix.get("PATH").as_deref(), Some("/usr/bin"));
    assert_eq!(unix.get("Path"), None);
    unix.set("EMPTY", "").unwrap();
    assert!(unix.has("EMPTY"));
    assert_eq!(unix.get("EMPTY").as_deref(), Some(""));
    assert!(unix.to_object().contains_key("EMPTY"));
    assert_eq!(unix.to_object().get("EMPTY").map(String::as_str), Some(""));

    let mut win = MemoryEnvStore::new(Platform::Windows);
    win.set("Path", r"C:\Windows").unwrap();
    assert!(win.has("PATH"));
    assert_eq!(win.get("PATH").as_deref(), Some(r"C:\Windows"));
    win.set("PATH", r"C:\Tools").unwrap();
    assert_eq!(win.get("Path").as_deref(), Some(r"C:\Tools"));
    assert_eq!(win.to_object().len(), 1);
    win.remove("path").unwrap();
    assert!(!win.has("Path"));
}

#[test]
fn memory_store_path_operations_and_convenience_getters() {
    let mut store = MemoryEnvStore::new(Platform::Unix);
    assert_eq!(store.path(), "");
    assert_eq!(store.split_path(None), Vec::<String>::new());

    store.append_path("/usr/bin").unwrap();
    store.prepend_path("/opt/bin").unwrap();
    store.append_path("/usr/local/bin").unwrap();
    assert_eq!(store.path(), "/opt/bin:/usr/bin:/usr/local/bin");
    assert!(store.has_path("/usr/bin"));
    assert!(!store.has_path("/missing"));

    // Idempotent prepend/append when already first/last.
    store.prepend_path("/opt/bin").unwrap();
    store.append_path("/usr/local/bin").unwrap();
    assert_eq!(store.path(), "/opt/bin:/usr/bin:/usr/local/bin");

    store.replace_path("/usr/bin", "/bin").unwrap();
    assert_eq!(store.path(), "/opt/bin:/bin:/usr/local/bin");
    store.remove_path("/bin").unwrap();
    assert_eq!(store.path(), "/opt/bin:/usr/local/bin");

    assert_eq!(store.home(), None);
    store
        .merge(&[
            ("HOME".to_owned(), Some("/home/ada".to_owned())),
            ("USER".to_owned(), Some("ada".to_owned())),
            ("SHELL".to_owned(), Some("/bin/zsh".to_owned())),
            ("HOSTNAME".to_owned(), Some("box".to_owned())),
            ("OS".to_owned(), Some("Linux".to_owned())),
        ])
        .unwrap();
    assert_eq!(store.home().as_deref(), Some("/home/ada"));
    assert_eq!(store.user().as_deref(), Some("ada"));
    assert_eq!(store.shell().as_deref(), Some("/bin/zsh"));
    assert_eq!(store.hostname().as_deref(), Some("box"));
    assert_eq!(store.os().as_deref(), Some("Linux"));

    store
        .union(&[
            ("USER".to_owned(), Some("ignored".to_owned())),
            ("NEW_KEY".to_owned(), Some("kept".to_owned())),
        ])
        .unwrap();
    assert_eq!(store.get("USER").as_deref(), Some("ada"));
    assert_eq!(store.get("NEW_KEY").as_deref(), Some("kept"));

    store.merge(&[("NEW_KEY".to_owned(), None)]).unwrap();
    assert!(!store.has("NEW_KEY"));
}

#[test]
fn expand_supports_all_bash_parameter_operators_and_escaping() {
    let mut map: BTreeMap<String, String> = BTreeMap::from([
        ("SET".to_owned(), "value".to_owned()),
        ("EMPTY".to_owned(), String::new()),
    ]);

    let run = |tpl: &str, m: &mut BTreeMap<String, String>| {
        let copy = m.clone();
        let mut opts = ExpandOptions {
            get: Box::new(move |k| copy.get(k).cloned()),
            set: Box::new(|k, v| {
                m.insert(k.to_owned(), v.to_owned());
                Ok(())
            }),
            windows_variables: false,
            unix_assignment: true,
            commands: CommandSubstitutionOptions::default(),
            max_output_size: vaeljs_std::env::DEFAULT_EXPAND_MAX_OUTPUT,
        };
        expand(tpl, &mut opts)
    };

    assert_eq!(run("$SET/x", &mut map).unwrap(), "value/x");
    assert_eq!(run("${SET}", &mut map).unwrap(), "value");
    assert_eq!(run(r"\$SET", &mut map).unwrap(), "$SET");
    assert_eq!(run("$$SET", &mut map).unwrap(), "$SET");

    // :- vs -
    assert_eq!(run("${EMPTY:-def}", &mut map).unwrap(), "def");
    assert_eq!(run("${EMPTY-def}", &mut map).unwrap(), "");
    assert_eq!(run("${MISSING-def}", &mut map).unwrap(), "def");

    // :+ vs +
    assert_eq!(run("${SET:+alt}", &mut map).unwrap(), "alt");
    assert_eq!(run("${EMPTY:+alt}", &mut map).unwrap(), "");
    assert_eq!(run("${EMPTY+alt}", &mut map).unwrap(), "alt");
    assert_eq!(run("${MISSING+alt}", &mut map).unwrap(), "");

    // :? vs ?
    assert_eq!(run("${EMPTY?err}", &mut map).unwrap(), "");
    let req_empty = run("${EMPTY:?must be non-empty}", &mut map).unwrap_err();
    assert_eq!(req_empty.code(), EnvErrorCode::Required);
    assert_eq!(req_empty.to_string(), "must be non-empty");
    let req_unset = run("${MISSING?must be set}", &mut map).unwrap_err();
    assert_eq!(req_unset.code(), EnvErrorCode::Required);
    assert_eq!(req_unset.to_string(), "must be set");

    // := vs =
    assert_eq!(run("${EMPTY=assigned}", &mut map).unwrap(), "");
    assert_eq!(map.get("EMPTY").map(String::as_str), Some(""));
    assert_eq!(run("${EMPTY:=assigned}", &mut map).unwrap(), "assigned");
    assert_eq!(map.get("EMPTY").map(String::as_str), Some("assigned"));
    assert_eq!(run("${NEW_VAR=fresh}", &mut map).unwrap(), "fresh");
    assert_eq!(map.get("NEW_VAR").map(String::as_str), Some("fresh"));
}

#[test]
fn expand_command_substitution_security_invariants() {
    // 1. Combining `allowed` with `shell: true` fails validation BEFORE running.
    let mut opts = ExpandOptions::with_get(|_| None);
    opts.commands = CommandSubstitutionOptions {
        enabled: true,
        allowed: Some(vec![AllowedCommand::Program("echo".to_owned())]),
        shell: true,
        ..CommandSubstitutionOptions::default()
    };
    let err = expand("$(echo hi)", &mut opts).unwrap_err();
    assert_eq!(err.code(), EnvErrorCode::InvalidOption);

    // 2. `allowed` without `enabled: true` leaves command substitution disabled.
    let mut opts = ExpandOptions::with_get(|_| None);
    opts.commands = CommandSubstitutionOptions {
        enabled: false,
        allowed: Some(vec![AllowedCommand::Program("echo".to_owned())]),
        ..CommandSubstitutionOptions::default()
    };
    assert_eq!(expand("$(echo hi)", &mut opts).unwrap(), "$(echo hi)");

    #[cfg(unix)]
    {
        // 3. Unpermitted command returns UnpermittedCommand without echoing command in Display.
        let mut opts = ExpandOptions::with_get(|_| None);
        opts.commands = CommandSubstitutionOptions {
            enabled: true,
            allowed: Some(vec![AllowedCommand::Prefix(vec![
                "echo".to_owned(),
                "ok".to_owned(),
            ])]),
            ..CommandSubstitutionOptions::default()
        };
        assert_eq!(expand("$(echo ok world)", &mut opts).unwrap(), "ok world");
        let err = expand("$(echo secret-token)", &mut opts).unwrap_err();
        assert_eq!(err.code(), EnvErrorCode::UnpermittedCommand);
        assert!(!err.to_string().contains("secret-token"));
        assert!(matches!(
            err,
            StdEnvError::UnpermittedCommand { command } if command == "echo secret-token"
        ));

        // 4. Non-zero exit throws exact exit code message and never leaks stdout.
        let mut opts = ExpandOptions::with_get(|_| None);
        opts.commands = CommandSubstitutionOptions {
            enabled: true,
            ..CommandSubstitutionOptions::default()
        };
        let err = expand("$(sh -c 'echo LEAKED; exit 7')", &mut opts).unwrap_err();
        assert_eq!(err.code(), EnvErrorCode::CommandFailed);
        assert_eq!(
            err.to_string(),
            "Command substitution failed with exit code 7."
        );
        assert!(!err.to_string().contains("LEAKED"));

        // 5. maxSize enforces bounded read.
        let mut opts = ExpandOptions::with_get(|_| None);
        opts.commands = CommandSubstitutionOptions {
            enabled: true,
            max_size: 4,
            ..CommandSubstitutionOptions::default()
        };
        let err = expand("$(echo 1234567890)", &mut opts).unwrap_err();
        assert_eq!(err.code(), EnvErrorCode::OutputTooLarge);

        // 6. timeout enforces command deadline.
        let mut opts = ExpandOptions::with_get(|_| None);
        opts.commands = CommandSubstitutionOptions {
            enabled: true,
            timeout_ms: 50,
            ..CommandSubstitutionOptions::default()
        };
        let err = expand("$(sleep 2)", &mut opts).unwrap_err();
        assert_eq!(err.code(), EnvErrorCode::CommandTimeout);
    }
}

#[test]
fn env_diff_and_url_detection_work() {
    assert!(is_url_like("op://vault/item"));
    assert!(is_url_like("https://example.com"));
    assert!(!is_url_like("://bad"));
    assert!(!is_url_like("/plain/path"));

    let mut diff = EnvDiff::new();
    diff.set("FOO", "bar").unwrap();
    diff.unset("OLD").unwrap();
    diff.path_prepend("PATH", "/opt/bin").unwrap();
    diff.path_append("PATH", "/usr/local/bin").unwrap();

    assert_eq!(parse_shell("bash").unwrap(), Shell::Bash);
    assert_eq!(parse_shell("pwsh").unwrap(), Shell::PowerShell);
    assert!(parse_shell("unknown-shell").is_err());

    let bash = diff.render(Shell::Bash).unwrap();
    assert!(bash.contains("export FOO='bar'"));
    assert!(bash.contains("unset -v OLD"));
    let fish = diff.render(Shell::Fish).unwrap();
    assert!(fish.contains("set -gx FOO 'bar'"));
    let pwsh = diff.render(Shell::PowerShell).unwrap();
    assert!(pwsh.contains("$env:FOO = 'bar'"));
    let nu = diff.render(Shell::Nushell).unwrap();
    assert!(nu.contains("$env.FOO = \"bar\""));
    assert_eq!(parse_shell("nu").unwrap(), Shell::Nushell);
}

#[test]
fn command_words_handles_escaped_quotes_and_backslashes_and_validates_bounds() {
    use vaeljs_std::env::{
        CommandSegment, MAX_COMMAND_MAX_SIZE, MAX_COMMAND_TIMEOUT_MS, TemplateNode, parse_template,
    };

    let nodes = parse_template(r#"$(echo "a \"b\" \\c" "d\\$X")"#, false, true).unwrap();
    assert_eq!(nodes.len(), 1);
    let TemplateNode::Command { words, .. } = &nodes[0] else {
        panic!("expected command node");
    };
    assert_eq!(words.len(), 3);
    assert_eq!(
        words[1],
        vec![
            CommandSegment::Expandable(vec![TemplateNode::Literal("a ".to_owned())]),
            CommandSegment::Literal("\"".to_owned()),
            CommandSegment::Expandable(vec![TemplateNode::Literal("b".to_owned())]),
            CommandSegment::Literal("\"".to_owned()),
            CommandSegment::Expandable(vec![TemplateNode::Literal(" ".to_owned())]),
            CommandSegment::Literal("\\".to_owned()),
            CommandSegment::Expandable(vec![TemplateNode::Literal("c".to_owned())]),
        ]
    );
    assert_eq!(
        words[2],
        vec![
            CommandSegment::Expandable(vec![TemplateNode::Literal("d".to_owned())]),
            CommandSegment::Literal("\\".to_owned()),
            CommandSegment::Expandable(vec![TemplateNode::Var {
                name: "X".to_owned(),
                op: vaeljs_std::env::VarOp::Plain,
                operand: Vec::new(),
            }]),
        ]
    );

    let too_long = CommandSubstitutionOptions {
        enabled: true,
        timeout_ms: MAX_COMMAND_TIMEOUT_MS + 1,
        ..CommandSubstitutionOptions::default()
    };
    assert_eq!(
        too_long.validate().unwrap_err().code(),
        EnvErrorCode::InvalidOption
    );

    let too_big = CommandSubstitutionOptions {
        enabled: true,
        max_size: MAX_COMMAND_MAX_SIZE + 1,
        ..CommandSubstitutionOptions::default()
    };
    assert_eq!(
        too_big.validate().unwrap_err().code(),
        EnvErrorCode::InvalidOption
    );
}

#[test]
fn expand_bounds_nested_template_depth() {
    let mut opts = ExpandOptions::with_get(|_| None);
    let depth = 512;
    let template = format!("{}x{}", "${A:-".repeat(depth), "}".repeat(depth));
    let err = expand(&template, &mut opts).expect_err("deep nesting must fail");
    assert_eq!(err.code(), EnvErrorCode::Syntax);

    let mut shallow = ExpandOptions::with_get(|_| None);
    assert_eq!(
        expand("${A:-${B:-ok}}", &mut shallow).expect("shallow nesting"),
        "ok"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn expand_process_options_are_read_only() {
    const KEY: &str = "VAELJS_STD_EXPAND_PROCESS_READ_ONLY_TEST_VAR_928374";
    let mut options = ExpandOptions::process();
    assert_eq!(
        expand(&format!("${{{KEY}:=fallback}}"), &mut options).expect("assignment disabled"),
        "fallback"
    );
    let set_result = (options.set)(KEY, "written");
    assert!(set_result.is_err(), "host setter must reject writes");
    assert!(
        std::env::var_os(KEY).is_none(),
        "host environment was mutated"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn process_env_writers_validate_before_host_mutation() {
    // SAFETY: these inputs fail validation and return before touching the host
    // environment, so no concurrent environment access can occur.
    let invalid_key = unsafe { vaeljs_std::env::process::set("BAD=KEY", "x") }
        .expect_err("invalid key must be rejected");
    assert_eq!(invalid_key.code(), EnvErrorCode::InvalidKey);
    // SAFETY: the NUL value is rejected before `std::env::set_var` is called.
    let nul_value = unsafe { vaeljs_std::env::process::set("GOOD_KEY", "x\0y") }
        .expect_err("NUL value must be rejected");
    assert_eq!(nul_value.code(), EnvErrorCode::NulValue);
}

#[test]
fn memory_store_rejects_key_cap() {
    let mut store = MemoryEnvStore::new(Platform::Unix);
    for i in 0..8 {
        store.set(&format!("K{i}"), "v").unwrap();
    }
    store
        .set(&"K".repeat(vaeljs_std::env::MAX_ENV_BYTES), "v")
        .unwrap_err();
}

#[test]
fn deeply_nested_expansion_returns_syntax_error_instead_of_overflowing_stack() {
    let nested = format!("{}x{}", "${A:-".repeat(1800), "}".repeat(1800));
    let mut opts = ExpandOptions::with_get(|_| None);
    let err = expand(&nested, &mut opts).expect_err("deep nesting must fail cleanly");
    assert_eq!(err.code(), EnvErrorCode::Syntax);

    // A shallow nesting level remains accepted.
    let mut opts = ExpandOptions::with_get(|name| {
        if name == "B" {
            Some("fallback".to_owned())
        } else {
            None
        }
    });
    assert_eq!(expand("${A:-${B}}", &mut opts).unwrap(), "fallback");
}
