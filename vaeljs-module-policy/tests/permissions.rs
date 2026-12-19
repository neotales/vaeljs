use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use vaeljs_module_policy::permissions::*;

fn event(detail: PermissionDetail) -> PermissionEvent {
    PermissionEvent {
        id: 1,
        step: 0,
        runtime_id: 1,
        origin: "test".to_owned(),
        operation: "test-op".to_owned(),
        mode: Mode::Sync,
        phase: Phase::Request,
        detail,
    }
}

fn fs_ev(verb: FsVerb, namespace: Namespace, path: &str) -> PermissionEvent {
    event(PermissionDetail::Fs {
        verb,
        namespace,
        path: path.to_owned(),
        role: FileRole::Single,
        follow: false,
        via_handle: false,
    })
}

fn env_ev(verb: EnvVerb, key: &str) -> PermissionEvent {
    event(PermissionDetail::Env {
        verb,
        key: key.to_owned(),
        store: EnvStore::Process,
        purpose: EnvPurpose::Direct,
    })
}

fn net_ev(
    verb: NetVerb,
    host: Option<&str>,
    port: Option<u16>,
    ip: Option<IpAddr>,
    ipc_path: Option<&str>,
) -> PermissionEvent {
    event(PermissionDetail::Net {
        verb,
        transport: if verb == NetVerb::Dns {
            Transport::Dns
        } else if verb == NetVerb::Ipc {
            Transport::Unix
        } else {
            Transport::Tcp
        },
        host: host.map(str::to_owned),
        port,
        ip,
        peer_port: None,
        ipc_path: ipc_path.map(str::to_owned),
        scheme: None,
        method: None,
        rrtype: None,
        hop: 0,
        attempt: 0,
    })
}

fn run_spawn(executable: &str) -> PermissionEvent {
    event(PermissionDetail::Run {
        verb: RunVerb::Spawn,
        executable: Some(executable.to_owned()),
        argc: 0,
        cwd: None,
        shell: false,
        inherited_env: false,
        pid: None,
        signal: None,
        entry: None,
    })
}

fn run_kill(pid: u32) -> PermissionEvent {
    event(PermissionDetail::Run {
        verb: RunVerb::Kill,
        executable: None,
        argc: 0,
        cwd: None,
        shell: false,
        inherited_env: false,
        pid: Some(pid),
        signal: None,
        entry: None,
    })
}

fn run_worker(entry: EntryKind) -> PermissionEvent {
    event(PermissionDetail::Run {
        verb: RunVerb::Worker,
        executable: None,
        argc: 0,
        cwd: None,
        shell: false,
        inherited_env: false,
        pid: None,
        signal: None,
        entry: Some(entry),
    })
}

fn ffi_ev(verb: FfiVerb, image: Image, path: Option<&str>) -> PermissionEvent {
    event(PermissionDetail::Ffi {
        verb,
        image,
        path: path.map(str::to_owned),
        symbol: None,
    })
}

fn native_ev(path: &str) -> PermissionEvent {
    event(PermissionDetail::Native {
        verb: NativeVerb::Load,
        path: path.to_owned(),
    })
}

fn sys_resource_ev(verb: SysVerb, resource: &str) -> PermissionEvent {
    event(PermissionDetail::Sys {
        verb,
        resource: resource.to_owned(),
        action: "test".to_owned(),
        module: None,
        export_name: None,
    })
}

fn sys_host_ev(module: &str, export: &str) -> PermissionEvent {
    event(PermissionDetail::Sys {
        verb: SysVerb::Host,
        resource: String::new(),
        action: "test".to_owned(),
        module: Some(module.to_owned()),
        export_name: Some(export.to_owned()),
    })
}

fn policy_from_flags_on(platform: Platform, base: &Path, flags: &[&str]) -> PermissionPolicy {
    let mut policy = PermissionPolicy::deny_all()
        .with_platform(platform)
        .unwrap_or_else(|e| panic!("platform: {e}"));
    for flag in flags {
        let rule = parse_cli_permission_flag(flag, base).unwrap_or_else(|e| panic!("{flag}: {e}"));
        policy = policy
            .with_rule(rule)
            .unwrap_or_else(|e| panic!("{flag}: {e}"));
    }
    policy
}

fn policy_from_flags(base: &Path, flags: &[&str]) -> PermissionPolicy {
    policy_from_flags_on(Platform::host(), base, flags)
}

fn allowed(policy: &PermissionPolicy, event: impl std::borrow::Borrow<PermissionEvent>) -> bool {
    policy.evaluate(event.borrow()).is_ok()
}

/// Maps a Unix-shaped test path (for example `/work/inputs/a.txt`) to the
/// host platform's absolute path syntax: unchanged on Unix, drive-qualified
/// with forward slashes on Windows (`C:/work/inputs/a.txt`).
fn host(unix: &str) -> String {
    if cfg!(windows) {
        format!("C:{unix}")
    } else {
        unix.to_owned()
    }
}

/// Host-platform absolute base path (`/work` on Unix, `C:/work` on Windows).
fn host_base(unix: &'static str) -> &'static Path {
    #[cfg(not(windows))]
    {
        Path::new(unix)
    }
    #[cfg(windows)]
    {
        Path::new(Box::leak(format!("C:{unix}").into_boxed_str()))
    }
}

#[test]
fn cli_grammar_accepts_every_documented_form() {
    let base = host_base("/work");
    let rule = |flag: &str| {
        parse_cli_permission_flag(flag, base).unwrap_or_else(|e| panic!("{flag}: {e}"))
    };

    assert!(rule("--allow-all").is_allow_all());
    assert!(rule("--deny-all").is_deny_all());
    assert_eq!(
        rule("--allow-env")
            .verbs()
            .unwrap()
            .iter()
            .collect::<Vec<_>>(),
        vec![
            Verb::Env(EnvVerb::Read),
            Verb::Env(EnvVerb::List),
            Verb::Env(EnvVerb::Write),
            Verb::Env(EnvVerb::Remove)
        ]
    );
    assert_eq!(
        rule("--allow-env=read")
            .verbs()
            .unwrap()
            .iter()
            .collect::<Vec<_>>(),
        vec![Verb::Env(EnvVerb::Read), Verb::Env(EnvVerb::List)]
    );
    assert_eq!(
        rule("--allow-env=write")
            .verbs()
            .unwrap()
            .iter()
            .collect::<Vec<_>>(),
        vec![Verb::Env(EnvVerb::Write)]
    );
    assert_eq!(
        rule("--allow-env=remove")
            .verbs()
            .unwrap()
            .iter()
            .collect::<Vec<_>>(),
        vec![Verb::Env(EnvVerb::Remove)]
    );
    assert_eq!(
        rule("--allow-env=read,write")
            .verbs()
            .unwrap()
            .iter()
            .collect::<Vec<_>>(),
        vec![
            Verb::Env(EnvVerb::Read),
            Verb::Env(EnvVerb::List),
            Verb::Env(EnvVerb::Write)
        ]
    );
    assert_eq!(
        rule("--allow-env=read@glob:APP_*")
            .selector()
            .unwrap()
            .to_string(),
        "glob:APP_*"
    );
    assert_eq!(
        rule("--deny-env=read@key:APP_PRIVATE")
            .selector()
            .unwrap()
            .to_string(),
        "key:APP_PRIVATE"
    );
    assert_eq!(
        rule("--allow-env=*@key:read")
            .selector()
            .unwrap()
            .to_string(),
        "key:read"
    );
    assert_eq!(
        rule("--allow-fs=read,list@tree:./in")
            .selector()
            .unwrap()
            .to_string(),
        format!("tree:{}", host("/work/in"))
    );
    assert_eq!(
        rule("--allow-fs=write@path:./out/a,b@c")
            .selector()
            .unwrap()
            .to_string(),
        format!("path:{}", host("/work/out/a,b@c"))
    );
    assert_eq!(
        rule("--allow-net=dns@name:api.example.org")
            .selector()
            .unwrap()
            .to_string(),
        "name:api.example.org"
    );
    assert_eq!(
        rule("--allow-net=connect@host:api.example.org:443")
            .selector()
            .unwrap()
            .to_string(),
        "host:api.example.org:443"
    );
    assert_eq!(
        rule("--allow-net=listen,accept@host:[::1]:8080")
            .selector()
            .unwrap()
            .to_string(),
        "host:[::1]:8080"
    );
    let report_rule = format!("--allow-run=spawn@bin:{}", host("/opt/tools/report"));
    assert_eq!(
        rule(&report_rule).selector().unwrap().to_string(),
        format!("bin:{}", host("/opt/tools/report"))
    );
    assert_eq!(
        rule("--allow-sys=read@resource:cpu")
            .selector()
            .unwrap()
            .to_string(),
        "resource:cpu"
    );
    let fs_lib_rule = format!("--allow-fs=read@path:{}", host("/opt/lib/a.so"));
    assert_eq!(
        rule(&fs_lib_rule).selector().unwrap().to_string(),
        format!("path:{}", host("/opt/lib/a.so"))
    );
    let ffi_lib_rule = format!("--allow-ffi=open,symbol,call@lib:{}", host("/opt/lib/a.so"));
    assert_eq!(
        rule(&ffi_lib_rule).selector().unwrap().to_string(),
        format!("lib:{}", host("/opt/lib/a.so"))
    );
    assert_eq!(
        rule("--allow-fs=read@path:./addon.node")
            .selector()
            .unwrap()
            .to_string(),
        format!("path:{}", host("/work/addon.node"))
    );
    assert_eq!(
        rule("--allow-native=load@addon:./addon.node")
            .selector()
            .unwrap()
            .to_string(),
        format!("addon:{}", host("/work/addon.node"))
    );
    assert_eq!(rule("--deny-env=read@key:PRIVATE").effect(), Effect::Deny);

    let policy = policy_from_flags(
        base,
        &[
            "--allow-all",
            "--deny-run",
            "--deny-native",
            "--deny-ffi",
            "--deny-env=read@key:PRIVATE",
        ],
    );
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/x"))
    ));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "PRIVATE")));
    assert!(!allowed(&policy, native_ev(&host("/work/addon.node"))));
}

#[test]
fn env_literal_read_write_remove_names_are_not_confused_with_verbs() {
    let base = host_base("/");
    let rule = parse_cli_permission_flag("--allow-env=write@key:remove", base).unwrap();
    assert_eq!(
        rule.verbs().unwrap().iter().collect::<Vec<_>>(),
        vec![Verb::Env(EnvVerb::Write)]
    );
    assert_eq!(rule.selector().unwrap().to_string(), "key:remove");

    let policy = policy_from_flags(
        base,
        &[
            "--allow-env=read@key:read",
            "--allow-env=write@key:write",
            "--allow-env=remove@key:remove",
            "--allow-env=write@key:remove",
        ],
    );
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "read")));
    assert!(allowed(&policy, env_ev(EnvVerb::List, "read")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Write, "read")));
    assert!(allowed(&policy, env_ev(EnvVerb::Write, "write")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "write")));
    assert!(allowed(&policy, env_ev(EnvVerb::Remove, "remove")));
    assert!(allowed(&policy, env_ev(EnvVerb::Write, "remove")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Remove, "write")));
}

#[test]
fn cli_grammar_rejects_malformed_and_ambiguous_flags() {
    let base = host_base("/work");
    let malformed = [
        "",
        "allow-all",
        "--allow",
        "--allow-",
        "--allow-all=env",
        "--allow-all=",
        "--allow-all@key:X",
        "--allow-env=HOME",
        "--allow-env=@key:X",
        "--allow-env=",
        "--allow-env=read@",
        "--allow-env=read,read",
        "--allow-env=*,read",
        "--allow-env=read,,write",
        "--allow-fin=read",
        "--allow-env=read@bad:X",
        "--allow-env=read@key:",
        "--allow-fs=read@key:X",
        "--allow-fs=read@path:",
        "--allow-net=dns@host:api.example.org",
        "--allow-net=connect@name:api.example.org",
        "--allow-net=connect@host:api.example.org:0",
        "--allow-net=connect@host:api.example.org:65536",
        "--allow-net=connect@host:api.example.org:080",
        "--allow-net=connect@host:api.example.org:",
        "--allow-net=connect@host:::1",
        "--allow-net=connect@ipc:relative.sock",
        "--deny-net=connect@host:",
        "--allow-net=listen@host:[::1]:0\n",
        "--allow-run=kill@bin:/bin/x",
        "--allow-run=worker@bin:/bin/x",
        "--allow-run=spawn@pid:1",
        "--allow-run=spawn@bin:./relative",
        "--allow-run=kill@pid:0",
        "--allow-run=kill@pid:01",
        "--allow-ffi=callback@lib:/opt/lib/a.so",
        "--allow-ffi=memory@image:self",
        "--allow-ffi=open@image:library",
        "--allow-native=load@addon:./addon.so",
        "--allow-sys=stdout@resource:cpu",
        "--allow-sys=vm@resource:cpu",
        "--allow-sys=host@resource:cpu",
        "--allow-sys=read@resource:not-a-resource",
        "--allow-sys=read@op:vael:tasks",
        "--allow-sys=host@op:vael:tasks#",
        "--allow-env=read@key:A=B",
        "--allow-env=read@key:A\0B",
        "--allow-env=read@glob:APP_",
        "--allow-env=read@glob:",
        "--allow-env@key:X",
        "--allow-env=read=write",
        "--allow-all-extra",
    ];
    for flag in malformed {
        let result = parse_cli_permission_flag(flag, base);
        // `--allow-net=listen@host:[::1]:0\n` fails on the control character;
        // `glob:APP_` is actually valid as a literal glob, so only assert the
        // others in the dedicated table below.
        if flag == "--allow-env=read@glob:APP_" {
            continue;
        }
        assert!(result.is_err(), "flag should be rejected: {flag:?}");
    }
    assert!(parse_cli_permission_flag("--allow-env=read@glob:APP_", base).is_ok());

    // Invalid base paths are rejected independently of the selector.
    for bad_base in [Path::new("relative"), Path::new("")] {
        assert_eq!(
            parse_cli_permission_flag("--allow-all", bad_base).unwrap_err(),
            PermissionError::InvalidBase
        );
    }
}

#[test]
fn selector_and_layer_bounds_overflow_with_limit_code() {
    let base = host_base("/");
    let long_selector = format!("key:{}", "A".repeat(MAX_SELECTOR_BYTES));
    let flag = format!("--allow-env=write@{long_selector}");
    let error = parse_cli_permission_flag(&flag, base).unwrap_err();
    assert_eq!(error, PermissionError::LimitExceeded);
    assert_eq!(error.code(), VAEL_PERMISSION_LIMIT_CODE);

    let long_glob = format!("glob:{}", "A".repeat(MAX_GLOB_SCALARS + 1));
    let flag = format!("--allow-env=write@{long_glob}");
    assert_eq!(
        parse_cli_permission_flag(&flag, base).unwrap_err(),
        PermissionError::LimitExceeded
    );
    let max_glob = format!("--allow-env=write@glob:{}", "A".repeat(MAX_GLOB_SCALARS));
    assert!(parse_cli_permission_flag(&max_glob, base).is_ok());

    // 1,024 expanded rules per layer; repeated identical rules are idempotent.
    let mut policy = PermissionPolicy::deny_all();
    for index in 0..MAX_RULES_PER_LAYER {
        let flag = format!("--allow-env=write@key:K{index}");
        policy = policy
            .with_rule(parse_cli_permission_flag(&flag, base).unwrap())
            .unwrap();
    }
    // Identical rule is idempotent even at capacity.
    policy = policy
        .with_rule(parse_cli_permission_flag("--allow-env=write@key:K0", base).unwrap())
        .unwrap();
    let overflow = parse_cli_permission_flag("--allow-env=write@key:OVERFLOW", base).unwrap();
    let error = policy.with_rule(overflow).unwrap_err();
    assert_eq!(error, PermissionError::LimitExceeded);

    // Total rule text per layer is bounded too.
    let mut text_policy = PermissionPolicy::deny_all();
    let key = "K".repeat(4000);
    let mut hit_limit = false;
    for index in 0..100 {
        let flag = format!("--allow-env=write@key:{index}{key}");
        let rule = parse_cli_permission_flag(&flag, base).unwrap();
        match text_policy.with_rule(rule) {
            Ok(next) => text_policy = next,
            Err(error) => {
                assert_eq!(error, PermissionError::LimitExceeded);
                hit_limit = true;
                break;
            }
        }
    }
    assert!(
        hit_limit,
        "rule text bound should trigger before 100 4 KiB rules"
    );
}

#[test]
fn unix_filesystem_paths_normalize_and_match_by_component() {
    let base = host_base("/work/project");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-fs=read,list@tree:./src",
            "--allow-fs=read@path:./exact.txt",
            "--deny-fs=read@path:./src/secret.txt",
        ],
    );

    assert!(allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src/main.ts")
        )
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::List, Namespace::Host, &host("/work/project/src"))
    ));
    assert!(allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/exact.txt")
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/exact.txt/child")
        )
    ));
    // Component boundary: `src` does not match `src2`.
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src2/main.ts")
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src/secret.txt")
        )
    ));
    // `.` is normalized; any `..` component in checked native input fails closed.
    assert!(allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src/./main.ts")
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src/./../src/main.ts")
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/project/src/../../etc/passwd")
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Write,
            Namespace::Host,
            &host("/work/project/src/main.ts")
        )
    ));
    // Malformed relative event path fails closed.
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, "relative/path")
    ));

    let normalized = parse_cli_permission_flag("--allow-fs=read@tree:./a/./b/../c", base).unwrap();
    assert_eq!(
        normalized.selector().unwrap().to_string(),
        format!("tree:{}", host("/work/project/a/c"))
    );
}

#[test]
fn windows_paths_are_strict_and_component_based() {
    let base = Path::new(r"C:\work\proj");
    let policy = policy_from_flags_on(
        Platform::Windows,
        base,
        &[
            "--allow-fs=read@tree:./src",
            r"--allow-fs=read@path:C:\data\exact.txt",
        ],
    );
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\work\proj\src\main.ts")
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, "C:/work/proj/src/main.ts")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\work\proj\src2\main.ts")
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\data\exact.txt")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\data\exact.txt.bak")
    ));

    let parsed = parse_cli_permission_flag(r"--allow-fs=read@tree:C:\data", base).unwrap();
    assert_eq!(parsed.selector().unwrap().to_string(), "tree:C:/data");

    let bad_paths = [
        r"C:foo",
        "C:",
        r"\rooted",
        r"\\server\share\file",
        r"\\?\C:\data",
        r"\\?\GLOBALROOT\x",
        r"C:\data\a:b",
        r"C:\data\dir.",
        r"C:\data\dir ",
        r"C:\data\CON",
        r"C:\data\nul.txt",
        r"C:\data\FOO~1.txt",
    ];
    for path in bad_paths {
        let flag = format!("--allow-fs=read@path:{path}");
        assert!(
            parse_cli_permission_flag(&flag, base).is_err(),
            "Windows path should be rejected: {path:?}"
        );
    }
}

#[test]
fn verbatim_canonical_base_is_stripped_before_validation() {
    // Windows `canonicalize` bases arrive as `\\?\C:\...`; every public
    // entry point taking a base must accept them after stripping, on any
    // host platform (this test runs on Linux too).
    for base in [
        Path::new(r"\\?\C:\work\proj"),
        Path::new("//?/C:/work/proj"),
    ] {
        let parsed = parse_cli_permission_flag("--allow-fs=read@tree:./src", base)
            .unwrap_or_else(|e| panic!("{base:?}: {e}"));
        assert_eq!(
            parsed.selector().unwrap().to_string(),
            "tree:C:/work/proj/src"
        );
    }
    // A verbatim UNC base strips to `\\server\share\...`, which stays
    // unsupported as a permission base.
    assert_eq!(
        parse_cli_permission_flag(
            "--allow-fs=read@tree:./src",
            Path::new(r"\\?\UNC\server\share\proj"),
        )
        .unwrap_err(),
        PermissionError::InvalidBase
    );
    // A verbatim guest selector is still rejected (stripping is only for
    // trusted host bases).
    assert!(
        parse_cli_permission_flag(r"--allow-fs=read@path:\\?\C:\data", Path::new(r"C:\work"))
            .is_err()
    );
    // Non-UNC verbatim spellings are stripped only for drive-absolute
    // remainders: these must not become Unix `/etc` or `/` bases.
    for bad_base in ["//?//etc", r"\\?\/etc", "//?//", r"\\?\/"] {
        assert_eq!(
            parse_cli_permission_flag("--allow-fs=read@tree:./src", Path::new(bad_base))
                .unwrap_err(),
            PermissionError::InvalidBase,
            "base should be rejected: {bad_base:?}"
        );
    }
}

#[test]
fn vfs_and_npm_namespaces_never_cross_match() {
    let base = host_base("/work");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-fs=read@tree:./src",
            "--allow-fs=read@vtree:/vfs/root",
            "--allow-fs=read@npm:@scope/pkg@1.0.0/exact.js",
            "--allow-fs=read@npm-tree:@scope/pkg@1.0.0/dist",
            "--allow-fs=read@npm-tree:@scope/pkg@1.0.0/lib",
        ],
    );

    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Virtual, "/vfs/root/a.txt")
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Virtual, "/vfs/root")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Virtual, "/vfs/rooted/a.txt")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/vfs/root/a.txt"))
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Virtual, "/work/src/main.ts")
    ));

    assert!(allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Npm,
            "@scope/pkg@1.0.0/lib/index.js"
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Npm,
            "@scope/pkg@1.0.0/lib2/index.js"
        )
    ));
    assert!(allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Npm,
            "@scope/pkg@1.0.0/dist/main.js"
        )
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Npm, "@scope/pkg@1.0.0/exact.js")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Npm,
            "@scope/pkg@1.0.0/exact.js/child"
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            "@scope/pkg@1.0.0/dist/main.js"
        )
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Npm, "/vfs/root/a.txt")
    ));

    for bad in [
        "vpath:relative",
        "vtree:relative",
        "vpath://double",
        "vtree:/a\\b",
    ] {
        assert!(
            parse_cli_permission_flag(&format!("--allow-fs=read@{bad}"), base).is_err(),
            "{bad}"
        );
    }
    for bad in ["npm:/leading", "npm:trailing/", "npm:a//b", "npm:a/../b"] {
        assert!(
            parse_cli_permission_flag(&format!("--allow-fs=read@{bad}"), base).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn env_selectors_case_glob_and_windows_ambiguity() {
    let base = host_base("/");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-env=read@glob:APP_*",
            "--deny-env=read@key:APP_PRIVATE",
            "--allow-env=write@key:*",
        ],
    );
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "APP_MODE")));
    assert!(allowed(&policy, env_ev(EnvVerb::List, "APP_MODE")));
    // Windows host env globs (`APP_*`) are ASCII case-insensitive.
    #[cfg(windows)]
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "app_mode")));
    #[cfg(not(windows))]
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "app_mode")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "APP_PRIVATE")));
    assert!(!allowed(&policy, env_ev(EnvVerb::List, "APP_PRIVATE")));
    assert!(allowed(&policy, env_ev(EnvVerb::Write, "*")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Write, "OTHER")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "*")));

    // `?` matches exactly one Unicode scalar.
    let q = EnvSelector::parse("glob:A?C").unwrap();
    assert!(q.matches_on("ABC", Platform::Unix).unwrap());
    assert!(!q.matches_on("AC", Platform::Unix).unwrap());
    assert!(!q.matches_on("ABBC", Platform::Unix).unwrap());
    let unicode = EnvSelector::parse_for_platform("glob:é*", Platform::Unix).unwrap();
    assert!(unicode.matches_on("éclair", Platform::Unix).unwrap());
    assert!(!unicode.matches_on("eclair", Platform::Unix).unwrap());

    // Windows: ASCII case-insensitive ordinal comparison; non-ASCII rejected.
    let win = EnvSelector::parse_for_platform("glob:app_*", Platform::Windows).unwrap();
    assert!(win.matches_on("APP_MODE", Platform::Windows).unwrap());
    assert!(!win.matches_on("other", Platform::Windows).unwrap());
    assert!(win.matches_on("ÄPP_MODE", Platform::Windows).is_err());
    assert_eq!(
        EnvSelector::parse_for_platform("key:APP_Ä", Platform::Windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        EnvSelector::parse_for_platform("glob:Ä*", Platform::Windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    // Unix permits non-ASCII.
    assert!(EnvSelector::parse_for_platform("key:Ä", Platform::Unix).is_ok());

    // Empty / `=` / NUL rejected.
    for bad in [
        "key:",
        "key:A=B",
        "key:A\0B",
        "glob:",
        "glob:A=B",
        "glob:A\0B",
    ] {
        assert!(EnvSelector::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn network_host_ip_cidr_wildcard_and_port_matching() {
    let base = host_base("/");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-net=dns@name:api.example.org",
            "--allow-net=connect@host:api.example.org:443",
            "--allow-net=listen,accept@host:[::1]:8080",
            "--allow-net=connect@cidr:192.168.1.5/24",
            "--allow-net=send@host:*.example.org:9000",
            "--allow-net=receive@host:*.example.org",
        ],
    );

    let public = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
    assert!(allowed(
        &policy,
        net_ev(NetVerb::Dns, Some("API.Example.org."), None, None, None)
    ));
    assert!(allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            Some("api.example.org"),
            Some(443),
            Some(public),
            None
        )
    ));
    assert!(!allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            Some("api.example.org"),
            Some(80),
            Some(public),
            None
        )
    ));
    assert!(!allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            Some("other.example.org"),
            Some(443),
            Some(public),
            None
        )
    ));

    // CIDR masking normalizes host bits and matches only the network.
    assert!(allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            None,
            Some(443),
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 99))),
            None
        )
    ));
    assert!(!allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            None,
            Some(443),
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 2, 1))),
            None
        )
    ));

    // Bracketed IPv6 listen/accept.
    let loopback = IpAddr::V6(Ipv6Addr::LOCALHOST);
    assert!(allowed(
        &policy,
        net_ev(
            NetVerb::Listen,
            Some("[::1]"),
            Some(8080),
            Some(loopback),
            None
        )
    ));
    assert!(allowed(
        &policy,
        net_ev(
            NetVerb::Accept,
            Some("[::1]"),
            Some(8080),
            Some(loopback),
            None
        )
    ));
    assert!(!allowed(
        &policy,
        net_ev(
            NetVerb::Connect,
            Some("[::1]"),
            Some(8080),
            Some(loopback),
            None
        )
    ));

    // Wildcard matches one nonempty label, never apex or multiple labels.
    assert!(allowed(
        &policy,
        net_ev(NetVerb::Send, Some("a.example.org"), Some(9000), None, None)
    ));
    assert!(!allowed(
        &policy,
        net_ev(NetVerb::Send, Some("example.org"), Some(9000), None, None)
    ));
    assert!(!allowed(
        &policy,
        net_ev(
            NetVerb::Send,
            Some("a.b.example.org"),
            Some(9000),
            None,
            None
        )
    ));
    assert!(!allowed(
        &policy,
        net_ev(NetVerb::Send, Some("a.example.org"), Some(9001), None, None)
    ));
    // Omitted port means all ports.
    assert!(allowed(
        &policy,
        net_ev(
            NetVerb::Receive,
            Some("x.example.org"),
            Some(1234),
            None,
            None
        )
    ));

    // A CIDR deny vetoes a hostname allow when the pinned IP matches.
    let deny_policy = policy_from_flags(
        base,
        &[
            "--allow-net=connect@host:internal.example.org:443",
            "--deny-net=connect@cidr:10.0.0.0/8",
        ],
    );
    assert!(!allowed(
        &deny_policy,
        net_ev(
            NetVerb::Connect,
            Some("internal.example.org"),
            Some(443),
            Some(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))),
            None
        )
    ));

    // Mapped IPv6 matches an IPv4 CIDR.
    let mapped: IpAddr = "::ffff:192.168.1.7".parse().unwrap();
    assert!(allowed(
        &policy,
        net_ev(NetVerb::Connect, None, Some(443), Some(mapped), None)
    ));

    // Port 0 is accepted only for explicit listen/accept grants.
    assert!(parse_cli_permission_flag("--allow-net=listen@host:127.0.0.1:0", base).is_ok());
    assert!(parse_cli_permission_flag("--allow-net=accept@host:[::1]:0", base).is_ok());
    assert!(parse_cli_permission_flag("--allow-net=connect@host:127.0.0.1:0", base).is_err());

    // IPC path exactness and validation.
    let ipc_policy = policy_from_flags(
        base,
        &[
            "--allow-net=ipc@ipc:/run/app.sock",
            r"--allow-net=ipc@ipc:\\.\pipe\vael-test",
        ],
    );
    assert!(allowed(
        &ipc_policy,
        net_ev(NetVerb::Ipc, None, None, None, Some("/run/app.sock"))
    ));
    assert!(!allowed(
        &ipc_policy,
        net_ev(NetVerb::Ipc, None, None, None, Some("/run/app.sock2"))
    ));
    assert!(allowed(
        &ipc_policy,
        net_ev(NetVerb::Ipc, None, None, None, Some(r"\\.\pipe\vael-test"))
    ));
}

#[test]
fn host_selector_validation_rejects_bad_forms() {
    for bad in [
        "host:",
        "host:[]",
        "host:[::1",
        "host:::1",
        "host:127.0.0.1:99999",
        "host:127.0.0.1:0",
        "host:1.2.3.999",
        "host:-bad.example",
        "host:bad-.example",
        "host:a..example",
        "host:*.example.*",
        "host:*",
        "host:*.example.org:0",
        "name:fe80::1%eth0",
        "cidr:192.0.2.0",
        "cidr:192.0.2.0/33",
        "cidr:10.0.0.0/08",
        "cidr:10.0.0.0/24:80",
        "ipc:",
        "ipc:relative",
        "ipc:/a//b",
    ] {
        assert!(
            NetSelector::parse(bad).is_err(),
            "selector should be rejected: {bad}"
        );
    }
    assert!(NetSelector::parse("host:[::1]").is_ok());
    assert_eq!(
        NetSelector::parse("cidr:192.168.1.77/24")
            .unwrap()
            .to_string(),
        "cidr:192.168.1.0/24"
    );
    assert_eq!(
        NetSelector::parse("host:API.Example.ORG.:443")
            .unwrap()
            .to_string(),
        "host:api.example.org:443"
    );
}

#[test]
fn run_ffi_native_and_sys_selectors_match_their_units() {
    let base = host_base("/work");
    let run_flag = format!("--allow-run=spawn,shell@bin:{}", host("/usr/bin/node"));
    let ffi_flag = format!("--allow-ffi=open,symbol,call@lib:{}", host("/work/liba.so"));
    let policy = policy_from_flags(
        base,
        &[
            &run_flag,
            "--allow-run=kill@pid:4242",
            "--allow-run=worker@entry:file",
            &ffi_flag,
            "--allow-ffi=memory@image:raw",
            "--allow-native=load@addon:./native/addon.node",
            "--allow-sys=read@resource:cpu",
            "--allow-sys=stdout,stderr@resource:stdio",
            "--allow-sys=vm@resource:context",
            "--allow-sys=host@op:vael:tasks#ping",
        ],
    );

    assert!(allowed(&policy, run_spawn(&host("/usr/bin/node"))));
    assert!(!allowed(&policy, run_spawn(&host("/usr/bin/other"))));
    assert!(allowed(&policy, run_kill(4242)));
    assert!(!allowed(&policy, run_kill(4243)));
    assert!(allowed(&policy, run_worker(EntryKind::File)));
    assert!(!allowed(&policy, run_worker(EntryKind::Eval)));

    assert!(allowed(
        &policy,
        ffi_ev(FfiVerb::Call, Image::Library, Some(&host("/work/liba.so")))
    ));
    assert!(!allowed(
        &policy,
        ffi_ev(FfiVerb::Call, Image::Library, Some(&host("/work/libb.so")))
    ));
    assert!(allowed(&policy, ffi_ev(FfiVerb::Memory, Image::Raw, None)));
    assert!(!allowed(
        &policy,
        ffi_ev(FfiVerb::Open, Image::SelfImage, None)
    ));

    assert!(allowed(
        &policy,
        native_ev(&host("/work/native/addon.node"))
    ));
    assert!(!allowed(
        &policy,
        native_ev(&host("/work/native/other.node"))
    ));

    assert!(allowed(&policy, sys_resource_ev(SysVerb::Read, "cpu")));
    assert!(!allowed(&policy, sys_resource_ev(SysVerb::Read, "memory")));
    assert!(allowed(&policy, sys_resource_ev(SysVerb::Stdout, "stdio")));
    assert!(!allowed(&policy, sys_resource_ev(SysVerb::Stdin, "stdio")));
    assert!(allowed(&policy, sys_resource_ev(SysVerb::Vm, "context")));
    assert!(allowed(&policy, sys_host_ev("vael:tasks", "ping")));
    assert!(!allowed(&policy, sys_host_ev("vael:tasks", "other")));
}

#[test]
fn deny_overrides_allow_in_every_permutation() {
    let base = host_base("/work");
    let flags = [
        "--allow-all",
        "--allow-env=write@key:OTHER",
        "--deny-env=read@key:SECRET",
        "--allow-fs=read@tree:./src",
        "--deny-fs=read@path:./src/secret.txt",
    ];
    let expected = |flag_order: &[usize]| {
        let mut ordered = Vec::new();
        for index in flag_order {
            ordered.push(flags[*index]);
        }
        policy_from_flags(base, &ordered)
    };
    let permutations: [[usize; 5]; 6] = [
        [0, 1, 2, 3, 4],
        [4, 3, 2, 1, 0],
        [2, 0, 4, 1, 3],
        [3, 4, 0, 2, 1],
        [1, 2, 3, 4, 0],
        [2, 4, 1, 3, 0],
    ];
    for order in permutations {
        let policy = expected(&order);
        assert!(!allowed(&policy, env_ev(EnvVerb::Read, "SECRET")));
        assert!(!allowed(&policy, env_ev(EnvVerb::List, "SECRET")));
        assert!(allowed(&policy, env_ev(EnvVerb::Write, "OTHER")));
        assert!(allowed(&policy, env_ev(EnvVerb::Write, "SECRET")));
        assert!(allowed(
            &policy,
            fs_ev(FsVerb::List, Namespace::Host, &host("/work/src/a"))
        ));
        assert!(!allowed(
            &policy,
            fs_ev(FsVerb::Read, Namespace::Host, &host("/work/src/secret.txt"))
        ));
        assert!(allowed(
            &policy,
            fs_ev(FsVerb::Read, Namespace::Host, &host("/work/src/a"))
        ));
    }

    // A deny-only invocation still starts closed.
    let deny_only = policy_from_flags(base, &["--deny-env=read@key:X"]);
    assert!(!allowed(&deny_only, env_ev(EnvVerb::Read, "Y")));
    assert!(!allowed(&deny_only, env_ev(EnvVerb::Write, "Y")));
    assert!(!allowed(
        &deny_only,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/x"))
    ));

    // Explicit `--deny-all` is an absolute veto even with allow rules.
    let deny_all = policy_from_flags(
        base,
        &["--allow-all", "--allow-env=write@key:X", "--deny-all"],
    );
    assert!(!allowed(&deny_all, env_ev(EnvVerb::Write, "X")));
    assert!(!allowed(
        &deny_all,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/x"))
    ));
}

#[test]
fn intersect_and_additional_denies_never_widen_authority() {
    let base = host_base("/work");
    let events = [
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/in/a.txt")),
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/in/sub/b.txt")),
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/out/c.txt")),
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/in/a.txt")),
        env_ev(EnvVerb::Read, "APP_MODE"),
        env_ev(EnvVerb::Read, "APP_PRIVATE"),
        env_ev(EnvVerb::List, "APP_MODE"),
        env_ev(EnvVerb::Write, "APP_MODE"),
        net_ev(
            NetVerb::Connect,
            Some("api.example.org"),
            Some(443),
            Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1))),
            None,
        ),
        run_spawn(&host("/usr/bin/node")),
    ];

    let allow_all = PermissionPolicy::allow_all();
    let closed_allowlist = policy_from_flags(
        base,
        &[
            "--allow-fs=read@tree:./in",
            "--allow-env=read@glob:APP_*",
            "--deny-env=read@key:APP_PRIVATE",
            "--allow-net=connect@host:api.example.org:443",
        ],
    );
    let intersected = allow_all
        .clone()
        .intersect(closed_allowlist.clone())
        .unwrap();

    // The coarse intersect narrows.
    assert!(allowed(&intersected, &events[0]));
    assert!(!allowed(&intersected, &events[2]));
    assert!(allowed(&intersected, &events[4]));
    assert!(!allowed(&intersected, &events[5]));
    assert!(allowed(&intersected, &events[8]));

    // Adding grants to an intersected policy cannot widen past its ceilings.
    let widened_attempt = intersected
        .clone()
        .with_rule(parse_cli_permission_flag("--allow-fs=read@tree:./out", base).unwrap())
        .unwrap();
    for event in &events {
        if allowed(&intersected, event) {
            assert!(
                !allowed(&widened_attempt, event) || allowed(&intersected, event),
                "intersection widened unexpectedly"
            );
        } else {
            assert!(
                !allowed(&widened_attempt, event),
                "adding a grant widened intersected policy for {:?}",
                event.verb()
            );
        }
    }

    // Adding a deny to any base only ever removes authority.
    let deny_rules = [
        "--deny-fs=read@path:./in/a.txt",
        "--deny-env=read@key:APP_MODE",
        "--deny-net=connect@host:api.example.org",
        "--deny-run",
    ];
    let bases = [
        allow_all,
        closed_allowlist,
        intersected,
        policy_from_flags(base, &["--allow-env=write@key:APP_MODE"]),
    ];
    for base_policy in &bases {
        let before: Vec<bool> = events.iter().map(|e| allowed(base_policy, e)).collect();
        for deny_flag in deny_rules {
            let narrowed = base_policy
                .clone()
                .with_rule(parse_cli_permission_flag(deny_flag, base).unwrap())
                .unwrap();
            for (index, event) in events.iter().enumerate() {
                if !before[index] {
                    assert!(
                        !allowed(&narrowed, event),
                        "adding deny {deny_flag} widened previously denied event #{index}"
                    );
                }
            }
        }
    }

    // Intersecting with an additional ceiling never widens either input.
    let ceiling = policy_from_flags(base, &["--allow-env=read@key:APP_MODE"]);
    for base_policy in &bases {
        let before: Vec<bool> = events.iter().map(|e| allowed(base_policy, e)).collect();
        let narrowed = base_policy.clone().intersect(ceiling.clone()).unwrap();
        for (index, event) in events.iter().enumerate() {
            if before[index] && !allowed(&ceiling, event) {
                assert!(
                    !allowed(&narrowed, event),
                    "ceiling intersection widened denied event #{index}"
                );
            }
            if !before[index] {
                assert!(
                    !allowed(&narrowed, event),
                    "ceiling intersection widened previously denied event #{index}"
                );
            }
        }
    }
}

#[test]
fn query_is_precise_for_exact_targets_and_conditional_for_scopes() {
    let base = host_base("/work");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-fs=read@tree:./in",
            "--allow-env=read@key:APP_MODE",
            "--allow-env=read@glob:APP_*",
            "--deny-env=read@key:APP_PRIVATE",
        ],
    );

    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some("path:./in/a.txt"),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some("path:./out/a.txt"),
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some("tree:./in"),
                base
            )
            .unwrap(),
        PermissionState::Conditional
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Read)),
                Some("key:APP_MODE"),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Read)),
                Some("key:APP_PRIVATE"),
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Read)),
                Some("glob:APP_*"),
                base
            )
            .unwrap(),
        PermissionState::Conditional
    );
    assert_eq!(
        PermissionPolicy::allow_all()
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some("tree:./in"),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );
    assert_eq!(
        PermissionPolicy::deny_all()
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Read)),
                Some("key:APP_MODE"),
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Write)),
                Some("key:APP_MODE"),
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    assert!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Env(EnvVerb::Read)),
                None,
                base
            )
            .is_err()
    );
}

#[test]
fn fast_path_is_sealed_and_revocation_opt_in_is_checked() {
    let allow_all = PermissionPolicy::allow_all();
    assert!(allow_all.is_unrestricted_fast_path());
    assert!(!PermissionPolicy::deny_all().is_unrestricted_fast_path());
    let with_deny = policy_from_flags(host_base("/"), &["--allow-all", "--deny-env"]);
    assert!(!with_deny.is_unrestricted_fast_path());

    let engine = PermissionEngine::new(PermissionPolicy::allow_all());
    assert!(engine.is_unrestricted_fast_path());
    assert!(engine.is_locked());
    assert!(engine.is_sealed());
    assert_eq!(engine.revision(), 0);
    assert!(engine.evaluate(&env_ev(EnvVerb::Read, "X")).is_ok());
    let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Read))
        .unwrap()
        .with_target("key:X");
    let error = engine.revoke(&descriptor, host_base("/")).unwrap_err();
    assert_eq!(error, PermissionError::Sealed);
    assert_eq!(error.code(), VAEL_PERMISSIONS_SEALED_CODE);
    assert_eq!(engine.revision(), 0);

    let revocable = PermissionEngine::builder(PermissionPolicy::allow_all())
        .with_revocation(true)
        .build();
    assert!(!revocable.is_unrestricted_fast_path());
    assert!(!revocable.is_sealed());
    assert!(revocable.is_locked());
    revocable.revoke(&descriptor, host_base("/")).unwrap();
    assert_eq!(revocable.revision(), 1);
    assert!(revocable.evaluate(&env_ev(EnvVerb::Read, "X")).is_err());
    let err = revocable.evaluate(&env_ev(EnvVerb::Read, "X")).unwrap_err();
    assert_eq!(err.by, DecisionBy::Revocation);
    assert_eq!(err.code(), VAEL_PERMISSION_DENIED_CODE);
}

#[test]
fn revocation_is_monotonic_bounded_idempotent_and_shared() {
    let base = host_base("/");
    let policy = policy_from_flags(base, &["--allow-all", "--deny-run"]);
    let engine = PermissionEngine::new(policy);
    assert!(!engine.is_unrestricted_fast_path());
    assert!(engine.is_locked());
    assert!(!engine.is_sealed());

    let read_a = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Read))
        .unwrap()
        .with_target("key:A");
    assert_eq!(
        engine.revoke(&read_a, base).unwrap(),
        PermissionState::Denied
    );
    assert_eq!(engine.revision(), 1);
    // env:read revocation also removes listing.
    assert!(engine.evaluate(&env_ev(EnvVerb::Read, "A")).is_err());
    assert!(engine.evaluate(&env_ev(EnvVerb::List, "A")).is_err());
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "A")).is_ok());

    // Identical revoke is idempotent and does not advance revision.
    engine.revoke(&read_a, base).unwrap();
    assert_eq!(engine.revision(), 1);

    // Clones share revocation state and revision.
    let clone = engine.clone();
    let write_b = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:B");
    clone.revoke(&write_b, base).unwrap();
    assert_eq!(engine.revision(), 2);
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "B")).is_err());

    // Lock is idempotent and revocation remains possible after lock.
    engine.lock();
    engine.lock();
    assert!(engine.is_locked());
    let write_c = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:C");
    engine.revoke(&write_c, base).unwrap();
    assert_eq!(engine.revision(), 3);

    // Up to the bounded revocation cap succeeds; the next fails without success.
    let mut last_revision = engine.revision();
    let mut revoked = 3usize;
    for index in 0..(MAX_REVOCATIONS + 5) {
        let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
            .with_verb(Verb::Env(EnvVerb::Write))
            .unwrap()
            .with_target(format!("key:R{index}"));
        match engine.revoke(&descriptor, base) {
            Ok(_) => {
                revoked += 1;
                last_revision = engine.revision();
            }
            Err(error) => {
                assert_eq!(error, PermissionError::LimitExceeded);
                assert_eq!(error.code(), VAEL_PERMISSION_LIMIT_CODE);
                assert_eq!(engine.revision(), last_revision);
                break;
            }
        }
    }
    assert!(revoked <= MAX_REVOCATIONS + 3, "revoked {revoked}");
    assert!(revoked > MAX_REVOCATIONS / 2);

    // Seal blocks further revocation and is idempotent.
    engine.seal();
    engine.seal();
    assert!(engine.is_sealed());
    assert!(engine.is_locked());
    let revision_before = engine.revision();
    let later = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:LATER");
    let error = engine.revoke(&later, base).unwrap_err();
    assert_eq!(error, PermissionError::Sealed);
    assert_eq!(error.code(), VAEL_PERMISSIONS_SEALED_CODE);
    assert_eq!(engine.revision(), revision_before);
    // Existing revocations still apply after seal.
    assert!(engine.evaluate(&env_ev(EnvVerb::Read, "A")).is_err());
}

#[test]
fn revocation_cap_is_exact_for_single_verb_descriptors() {
    let base = host_base("/");
    let engine = PermissionEngine::new(policy_from_flags(base, &["--allow-all", "--deny-run"]));
    for index in 0..MAX_REVOCATIONS {
        let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
            .with_verb(Verb::Env(EnvVerb::Write))
            .unwrap()
            .with_target(format!("key:CAP{index}"));
        engine.revoke(&descriptor, base).unwrap();
    }
    assert_eq!(engine.revision(), MAX_REVOCATIONS as u64);
    let overflow = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:OVERFLOW");
    assert_eq!(
        engine.revoke(&overflow, base).unwrap_err(),
        PermissionError::LimitExceeded
    );
    assert_eq!(engine.revision(), MAX_REVOCATIONS as u64);
}

#[test]
fn engine_query_accounts_for_revocations_hooks_and_observers() {
    let base = host_base("/");
    let policy = policy_from_flags(base, &["--allow-all", "--deny-run"]);
    let engine = PermissionEngine::new(policy);
    let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Read))
        .unwrap()
        .with_target("key:SECRET");
    assert_eq!(
        engine.status(&descriptor, base).unwrap(),
        PermissionState::Granted
    );
    engine.revoke(&descriptor, base).unwrap();
    assert_eq!(
        engine.status(&descriptor, base).unwrap(),
        PermissionState::Denied
    );
    let scope = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Read))
        .unwrap()
        .with_target("glob:APP_*");
    assert_eq!(
        engine.status(&scope, base).unwrap(),
        PermissionState::Conditional
    );

    let audits = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&audits);
    let hooked = PermissionEngine::builder(PermissionPolicy::allow_all())
        .with_hook(|event: &PermissionEvent| match &event.detail {
            PermissionDetail::Env { key, .. } if key == "BLOCK" => PermissionDecision::Deny {
                reason: Some("test-veto".to_owned()),
            },
            _ => PermissionDecision::Allow,
        })
        .with_observer(move |record: &PermissionAudit| {
            captured.lock().unwrap().push((record.allowed, record.by));
        })
        .build();
    assert!(!hooked.is_unrestricted_fast_path());
    assert!(!hooked.is_sealed());
    assert!(hooked.evaluate(&env_ev(EnvVerb::Read, "OK")).is_ok());
    let denied = hooked
        .evaluate(&env_ev(EnvVerb::Read, "BLOCK"))
        .unwrap_err();
    assert_eq!(denied.by, DecisionBy::Rust);
    let decision = hooked.decide(&env_ev(EnvVerb::Read, "BLOCK")).unwrap();
    assert_eq!(
        decision,
        PermissionDecision::Deny {
            reason: Some("test-veto".to_owned())
        }
    );
    // Query is side-effect free: hooks make granted exact queries conditional
    // but are never invoked during query.
    let query = hooked
        .query(
            PermissionDomain::Env,
            Some(Verb::Env(EnvVerb::Read)),
            Some("key:OK"),
            base,
        )
        .unwrap();
    assert_eq!(query, PermissionState::Conditional);
    let records = audits.lock().unwrap();
    assert!(
        records
            .iter()
            .any(|(allowed, by)| !allowed && *by == DecisionBy::Rust)
    );
    assert!(records.iter().any(|(allowed, _)| *allowed));

    // A panicking hook fails closed.
    let faulty = PermissionEngine::builder(PermissionPolicy::allow_all())
        .with_hook(|_event: &PermissionEvent| -> PermissionDecision { panic!("hook fault") })
        .build();
    let error = faulty.evaluate(&env_ev(EnvVerb::Read, "X")).unwrap_err();
    assert_eq!(error.by, DecisionBy::Fault);
}

#[test]
fn malformed_events_fail_closed() {
    let base = host_base("/");
    let policy = policy_from_flags(base, &["--allow-all"]);
    // Relative host path is malformed.
    assert!(
        policy
            .evaluate(&fs_ev(FsVerb::Read, Namespace::Host, "relative"))
            .is_err()
    );
    // Unknown sys resource is malformed against the closed vocabulary.
    assert!(
        policy
            .evaluate(&sys_resource_ev(SysVerb::Read, "not-a-resource"))
            .is_err()
    );
    // Invalid env key with `=` is malformed.
    assert!(policy.evaluate(&env_ev(EnvVerb::Read, "A=B")).is_err());
    // Native path must be a `.node` file.
    assert!(
        policy
            .evaluate(&native_ev(&host("/work/addon.so")))
            .is_err()
    );
    // Callback/memory FFI with a library image is a malformed combination.
    assert!(
        policy
            .evaluate(&ffi_ev(
                FfiVerb::Callback,
                Image::Library,
                Some(&host("/work/lib.so"))
            ))
            .is_err()
    );
}

fn env_policy(entries: &[(&str, &str)], base: &Path) -> PermissionPolicy {
    let env_config =
        parse_env_permissions(entries.iter().copied(), base).expect("valid env config");
    compose_cli_permissions(LauncherPermissionInputs {
        env_config,
        ..LauncherPermissionInputs::default()
    })
    .expect("valid composition")
    .policy
}

fn layer_from_flags(base: &Path, flags: &[&str]) -> PermissionLayer {
    let mut layer = PermissionLayer::closed();
    for flag in flags {
        let rule = parse_cli_permission_flag(flag, base).unwrap_or_else(|e| panic!("{flag}: {e}"));
        layer = layer
            .with_rule(rule)
            .unwrap_or_else(|e| panic!("{flag}: {e}"));
    }
    layer
}

#[test]
fn env_permission_variables_parse_all_documented_forms() {
    let base = host_base("/work");

    let empty = parse_env_permissions(Vec::<(&str, &str)>::new(), base).unwrap();
    assert!(!empty.has_any_rule);
    assert!(empty.layer.is_empty());
    assert_eq!(empty.policy_path, None);

    // VAELJS_ALLOW_ALL / VAELJS_DENY_ALL boolean forms.
    for value in ["1", "true", "TRUE", "True"] {
        let config = parse_env_permissions([("VAELJS_ALLOW_ALL", value)], base).unwrap();
        assert!(config.has_any_rule, "{value}");
        assert!(config.layer.has_allow_all(), "{value}");
        let policy = compose_cli_permissions(LauncherPermissionInputs {
            env_config: config,
            ..LauncherPermissionInputs::default()
        })
        .unwrap()
        .policy;
        assert!(policy.is_unrestricted_fast_path());
        assert!(allowed(&policy, env_ev(EnvVerb::Read, "ANY")));
    }
    for value in ["", "0", "false", "FALSE", "False"] {
        let config = parse_env_permissions([("VAELJS_ALLOW_ALL", value)], base).unwrap();
        assert!(!config.has_any_rule, "{value:?}");
        assert!(config.layer.is_empty(), "{value:?}");
    }
    for value in ["yes", "2", " true", "true ", "on", "-1"] {
        let error = parse_env_permissions([("VAELJS_ALLOW_ALL", value)], base).unwrap_err();
        assert_eq!(error.code(), VAEL_PERMISSION_INVALID_CODE, "{value:?}");
    }
    for value in ["1", "TRUE"] {
        let config = parse_env_permissions([("VAELJS_DENY_ALL", value)], base).unwrap();
        assert!(config.has_any_rule);
        assert!(config.layer.has_deny_all());
        let policy = compose_cli_permissions(LauncherPermissionInputs {
            env_config: config,
            ..LauncherPermissionInputs::default()
        })
        .unwrap()
        .policy;
        assert!(policy.evaluate(&env_ev(EnvVerb::Read, "ANY")).is_err());
    }
    for value in ["", "0", "false", "FALSE"] {
        let config = parse_env_permissions([("VAELJS_DENY_ALL", value)], base).unwrap();
        assert!(!config.has_any_rule, "{value:?}");
    }
    for value in ["maybe", " 1"] {
        let error = parse_env_permissions([("VAELJS_DENY_ALL", value)], base).unwrap_err();
        assert_eq!(error.code(), VAEL_PERMISSION_INVALID_CODE, "{value:?}");
    }

    // Per-domain booleans mean the bare domain (all verbs and targets).
    let config = parse_env_permissions(
        [("VAELJS_ALLOW_FS", "1"), ("VAELJS_DENY_ENV", "TRUE")],
        base,
    )
    .unwrap();
    assert!(config.has_any_rule);
    let policy = compose_cli_permissions(LauncherPermissionInputs {
        env_config: config,
        ..LauncherPermissionInputs::default()
    })
    .unwrap()
    .policy;
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/file"))
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/file"))
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Remove, Namespace::Host, &host("/work/file"))
    ));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "ANY")));

    for value in ["", "0", "false", "FALSE"] {
        for key in ["VAELJS_ALLOW_FS", "VAELJS_DENY_SYS"] {
            let config = parse_env_permissions([(key, value)], base).unwrap();
            assert!(!config.has_any_rule, "{key}={value:?}");
            assert!(config.layer.is_empty());
        }
    }
    for value in ["read,nope", "bogus", "read@", "1,read", "read,read"] {
        let error = parse_env_permissions([("VAELJS_ALLOW_FS", value)], base).unwrap_err();
        assert_eq!(error.code(), VAEL_PERMISSION_INVALID_CODE, "{value:?}");
    }

    // Verb lists and env:read -> read,list expansion.
    let policy = env_policy(&[("VAELJS_ALLOW_ENV", "read")], base);
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "APP")));
    assert!(allowed(&policy, env_ev(EnvVerb::List, "APP")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Write, "APP")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Remove, "APP")));

    // Semicolon-separated rule specs with selectors.
    let policy = env_policy(
        &[("VAELJS_ALLOW_ENV", "read@glob:APP_*;write@key:FOO")],
        base,
    );
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "APP_THING")));
    assert!(allowed(&policy, env_ev(EnvVerb::List, "APP_THING")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Read, "FOO")));
    assert!(allowed(&policy, env_ev(EnvVerb::Write, "FOO")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Write, "APP_THING")));
    assert!(!allowed(&policy, env_ev(EnvVerb::Remove, "FOO")));

    // Newline (and CRLF) separated rule specs.
    let policy = env_policy(
        &[(
            "VAELJS_ALLOW_FS",
            "read@tree:./in\nwrite@tree:./out\r\nremove@path:./gone.txt",
        )],
        base,
    );
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/in/a.txt"))
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/out/a.txt"))
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Remove, Namespace::Host, &host("/work/gone.txt"))
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/out/a.txt"))
    ));

    // VAELJS_PERMISSIONS carries complete CLI permission tokens.
    let policy = env_policy(
        &[(
            "VAELJS_PERMISSIONS",
            "--allow-fs=read@tree:./in --deny-fs=read@path:./in/secret.txt\n--allow-env=read@key:APP_OK",
        )],
        base,
    );
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/in/a.txt"))
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/in/secret.txt"))
    ));
    assert!(allowed(&policy, env_ev(EnvVerb::Read, "APP_OK")));
    for value in [
        "--allow-remote",
        "allow-fs=read",
        "--only-explicit",
        "--policy=/work/policy.vts",
        "--allow-fs=nope",
        "not-a-flag",
    ] {
        let error = parse_env_permissions([("VAELJS_PERMISSIONS", value)], base).unwrap_err();
        assert_eq!(error.code(), VAEL_PERMISSION_INVALID_CODE, "{value:?}");
    }

    // VAELJS_POLICY is an optional non-empty local path without control chars.
    let config = parse_env_permissions([("VAELJS_POLICY", "/work/policy.vts")], base).unwrap();
    assert_eq!(config.policy_path.as_deref(), Some("/work/policy.vts"));
    assert!(!config.has_any_rule);
    assert!(config.layer.is_empty());
    for value in ["", "   ", "/work/a\0b", "/work/a\nb", "/work/a\tb"] {
        let error = parse_env_permissions([("VAELJS_POLICY", value)], base).unwrap_err();
        assert_eq!(error.code(), VAEL_PERMISSION_INVALID_CODE, "{value:?}");
    }

    // Unrecognized keys are ignored.
    let config = parse_env_permissions(
        [("VAELJS_ALLOW_REMOTE", "1"), ("UNRELATED", "anything")],
        base,
    )
    .unwrap();
    assert!(!config.has_any_rule);
    assert!(config.layer.is_empty());
}

#[test]
fn env_permission_variables_enforce_layer_bounds() {
    let base = host_base("/work");

    let flags: Vec<String> = (0..=MAX_RULES_PER_LAYER)
        .map(|index| format!("--allow-env=write@key:K{index}"))
        .collect();
    let joined = flags.join(" ");
    let error = parse_env_permissions([("VAELJS_PERMISSIONS", joined.as_str())], base).unwrap_err();
    assert_eq!(error, PermissionError::LimitExceeded);
    assert_eq!(error.code(), VAEL_PERMISSION_LIMIT_CODE);

    let oversized_selector = format!("write@key:{}", "A".repeat(MAX_SELECTOR_BYTES));
    let error = parse_env_permissions([("VAELJS_ALLOW_ENV", oversized_selector.as_str())], base)
        .unwrap_err();
    assert_eq!(error, PermissionError::LimitExceeded);

    let long_segment = "a".repeat(3900);
    let flags: Vec<String> = (0..70)
        .map(|index| {
            format!(
                "--allow-fs=read@tree:{}/{index}{long_segment}",
                host("/work")
            )
        })
        .collect();
    let joined = flags.join(" ");
    let error = parse_env_permissions([("VAELJS_PERMISSIONS", joined.as_str())], base).unwrap_err();
    assert_eq!(error, PermissionError::LimitExceeded);
}

#[test]
fn only_explicit_ignores_env_manifest_and_env_policy() {
    let base = host_base("/work");
    let env_config = parse_env_permissions(
        [
            ("VAELJS_ALLOW_ALL", "1"),
            ("VAELJS_ALLOW_FS", "read,write"),
            ("VAELJS_POLICY", "/work/env-policy.vts"),
        ],
        base,
    )
    .unwrap();
    let manifest_layer = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &[
                "--allow-fs=read@tree:./inputs",
                "--allow-env=read@key:APP_MODE",
            ],
        )),
        PermissionLayer::closed(),
    );

    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        only_explicit: true,
        env_config: env_config.clone(),
        manifest_mode: ManifestPermissionMode::CeilingOnly,
        manifest_layers: vec![manifest_layer.clone()],
        cli_layer: PermissionLayer::closed(),
        cli_policy: None,
    })
    .unwrap();
    assert_eq!(resolved.policy_path, None);
    assert!(resolved.only_explicit);
    assert!(
        resolved
            .policy
            .evaluate(&env_ev(EnvVerb::Read, "APP_MODE"))
            .is_err()
    );
    assert!(
        resolved
            .policy
            .evaluate(&fs_ev(
                FsVerb::Read,
                Namespace::Host,
                &host("/work/inputs/a.txt")
            ))
            .is_err()
    );
    assert!(
        resolved
            .policy
            .evaluate(&run_spawn(&host("/bin/sh")))
            .is_err()
    );

    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        only_explicit: true,
        env_config,
        manifest_mode: ManifestPermissionMode::CeilingOnly,
        manifest_layers: vec![manifest_layer],
        cli_layer: PermissionLayer::closed(),
        cli_policy: Some("/work/cli-policy.vts".to_owned()),
    })
    .unwrap();
    assert_eq!(
        resolved.policy_path.as_deref(),
        Some("/work/cli-policy.vts")
    );
}

#[test]
fn only_explicit_fs_write_read_allows_those_verbs_and_denies_remove() {
    let base = host_base("/work");
    let env_config = parse_env_permissions(
        [
            ("VAELJS_ALLOW_ALL", "1"),
            ("VAELJS_POLICY", "/work/env-policy.vts"),
        ],
        base,
    )
    .unwrap();
    // A manifest deny must also be ignored under --only-explicit.
    let manifest_layer =
        ManifestPermissionLayer::new(None, layer_from_flags(base, &["--deny-fs=read"]));

    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        only_explicit: true,
        env_config,
        manifest_mode: ManifestPermissionMode::CeilingOnly,
        manifest_layers: vec![manifest_layer],
        cli_layer: layer_from_flags(base, &["--allow-fs=write,read"]),
        cli_policy: None,
    })
    .unwrap();
    let policy = &resolved.policy;

    assert!(allowed(
        policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/file.txt"))
    ));
    assert!(allowed(
        policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/file.txt"))
    ));
    assert!(!allowed(
        policy,
        fs_ev(FsVerb::Remove, Namespace::Host, &host("/work/file.txt"))
    ));
    assert!(!allowed(policy, env_ev(EnvVerb::Read, "APP")));

    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some(&format!("path:{}", host("/work/file.txt"))),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Write)),
                Some(&format!("path:{}", host("/work/file.txt"))),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Remove)),
                Some(&format!("path:{}", host("/work/file.txt"))),
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    assert_eq!(
        policy
            .query(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Remove)),
                None,
                base
            )
            .unwrap(),
        PermissionState::Denied
    );
    // Hooks and engine evaluation observe granted write/read and denied remove.
    let engine = PermissionEngine::builder(policy.clone())
        .with_hook(|event: &PermissionEvent| match event.verb() {
            Verb::Fs(FsVerb::Read | FsVerb::Write | FsVerb::Remove) => PermissionDecision::Deny {
                reason: Some("hook-saw-fs".to_owned()),
            },
            _ => PermissionDecision::Allow,
        })
        .build();
    let denied = engine
        .evaluate(&fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/file.txt"),
        ))
        .unwrap_err();
    assert_eq!(denied.by, DecisionBy::Rust);
    let denied = engine
        .evaluate(&fs_ev(
            FsVerb::Remove,
            Namespace::Host,
            &host("/work/file.txt"),
        ))
        .unwrap_err();
    assert_eq!(denied.by, DecisionBy::Rules);
}

#[test]
fn active_manifest_env_and_cli_combine_with_strict_deny_overrides() {
    let base = host_base("/work");
    let manifest = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &[
                "--allow-fs=read@tree:./inputs",
                "--allow-env=read@key:APP_MODE",
            ],
        )),
        PermissionLayer::closed(),
    );
    let inputs = |manifest_mode: ManifestPermissionMode,
                  env_config: EnvPermissionConfig,
                  manifest_layers: Vec<ManifestPermissionLayer>,
                  cli_layer: PermissionLayer,
                  cli_policy: Option<String>| LauncherPermissionInputs {
        only_explicit: false,
        env_config,
        manifest_mode,
        manifest_layers,
        cli_layer,
        cli_policy,
    };

    // Default CeilingOnly: manifest allow is an intersection ceiling. With no
    // CLI/env grants nothing is allowed through the ceiling.
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::default(),
        EnvPermissionConfig::default(),
        vec![manifest.clone()],
        PermissionLayer::closed(),
        None,
    ))
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    // CeilingOnly with CLI grants narrower than the ceiling keeps only the
    // intersection.
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::CeilingOnly,
        EnvPermissionConfig::default(),
        vec![manifest.clone()],
        layer_from_flags(
            base,
            &[
                "--allow-fs=read@tree:./inputs",
                "--allow-fs=write@tree:./inputs",
            ],
        ),
        None,
    ))
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // ActiveLocal: manifest allow grants for local project runs with no
    // CLI/env grants.
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::ActiveLocal,
        EnvPermissionConfig::default(),
        vec![manifest.clone()],
        PermissionLayer::closed(),
        None,
    ))
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(allowed(&resolved.policy, env_ev(EnvVerb::Read, "APP_MODE")));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // An explicit launcher allow (`VAELJS_ALLOW_NET`) intersects with the
    // active manifest allows: the manifest can never widen the launcher
    // ceiling (fs/env are not granted), and the launcher grant outside the
    // manifest ceiling (net) is likewise narrowed away.
    let env_config = parse_env_permissions(
        [("VAELJS_ALLOW_NET", "connect@host:api.example.org:443")],
        base,
    )
    .unwrap();
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::ActiveLocal,
        env_config,
        vec![manifest.clone()],
        PermissionLayer::closed(),
        None,
    ))
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        net_ev(
            NetVerb::Connect,
            Some("api.example.org"),
            Some(443),
            None,
            None
        )
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // CLI --deny-* overrides an active manifest allow.
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::ActiveLocal,
        EnvPermissionConfig::default(),
        vec![manifest.clone()],
        layer_from_flags(
            base,
            &[&format!(
                "--deny-fs=read@path:{}",
                host("/work/inputs/a.txt")
            )],
        ),
        None,
    ))
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // Env --deny-* overrides both a manifest allow and a CLI allow.
    let env_config = parse_env_permissions([("VAELJS_DENY_FS", "read")], base).unwrap();
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::ActiveLocal,
        env_config,
        vec![manifest.clone()],
        layer_from_flags(base, &["--allow-fs=read"]),
        None,
    ))
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // Manifest deny overrides CLI and env allows.
    let manifest_deny = ManifestPermissionLayer::new(
        None,
        layer_from_flags(base, &["--deny-env=read@key:APP_MODE"]),
    );
    let env_config = parse_env_permissions([("VAELJS_ALLOW_ENV", "read")], base).unwrap();
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::ActiveLocal,
        env_config,
        vec![manifest_deny],
        layer_from_flags(base, &["--allow-env=read"]),
        None,
    ))
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        env_ev(EnvVerb::Read, "APP_MODE")
    ));

    // CLI --policy overrides VAELJS_POLICY when not using --only-explicit.
    let env_config =
        parse_env_permissions([("VAELJS_POLICY", "/work/env-policy.vts")], base).unwrap();
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::CeilingOnly,
        env_config.clone(),
        Vec::new(),
        PermissionLayer::closed(),
        None,
    ))
    .unwrap();
    assert_eq!(
        resolved.policy_path.as_deref(),
        Some("/work/env-policy.vts")
    );
    let resolved = compose_cli_permissions(inputs(
        ManifestPermissionMode::CeilingOnly,
        env_config,
        Vec::new(),
        PermissionLayer::closed(),
        Some("/work/cli-policy.vts".to_owned()),
    ))
    .unwrap();
    assert_eq!(
        resolved.policy_path.as_deref(),
        Some("/work/cli-policy.vts")
    );
}

#[test]
fn windows_paths_and_pipes_match_ascii_case_insensitively() {
    let base = Path::new(r"C:\work");
    let policy = policy_from_flags_on(
        Platform::Windows,
        base,
        &[
            "--allow-all",
            r"--deny-fs=read@tree:C:\Secret",
            r"--deny-fs=read@path:C:\Secret\Exact.txt",
            r"--deny-net=ipc@ipc:\\.\pipe\MyPipe",
        ],
    );

    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\Secret\file.txt")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\secret\file.txt")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"c:\SECRET\sub\FILE.TXT")
    ));
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\secret\EXACT.TXT")
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\Public\file.txt")
    ));

    assert!(!allowed(
        &policy,
        net_ev(NetVerb::Ipc, None, None, None, Some(r"\\.\pipe\mypipe"))
    ));
    assert!(!allowed(
        &policy,
        net_ev(NetVerb::Ipc, None, None, None, Some(r"\\.\PIPE\MYPIPE"))
    ));
    assert!(allowed(
        &policy,
        net_ev(NetVerb::Ipc, None, None, None, Some(r"\\.\pipe\Other"))
    ));

    // Allow matching is equally case-insensitive for Windows paths/pipes.
    let allow_policy = policy_from_flags_on(
        Platform::Windows,
        base,
        &[
            r"--allow-fs=read@tree:C:\Public",
            r"--allow-net=ipc@ipc:\\.\pipe\MyPipe",
        ],
    );
    assert!(allowed(
        &allow_policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\public\FILE.txt")
    ));
    assert!(allowed(
        &allow_policy,
        net_ev(NetVerb::Ipc, None, None, None, Some(r"\\.\pipe\mypipe"))
    ));

    // Ambiguous non-ASCII Windows paths and pipe names are rejected cleanly.
    assert!(
        parse_cli_permission_flag("--allow-fs=read@path:C:\\data\\caf\u{00e9}.txt", base).is_err()
    );
    assert!(
        parse_cli_permission_flag("--allow-net=ipc@ipc:\\\\.\\pipe\\caf\u{00e9}", base).is_err()
    );
}

#[test]
fn net_endpoint_phase_invariants_are_enforced() {
    let base = host_base("/");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-net=connect,listen,accept,send,receive@host:example.com:443",
            "--allow-net=listen@host:127.0.0.1:0",
        ],
    );
    let public = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));

    let mut use_event = net_ev(NetVerb::Connect, Some("example.com"), Some(443), None, None);
    use_event.phase = Phase::Use;
    let error = policy.evaluate(&use_event).unwrap_err();
    assert_eq!(error.by, DecisionBy::Rules);

    let engine = PermissionEngine::new(policy.clone());
    assert_eq!(
        engine.decide(&use_event).unwrap_err(),
        PermissionError::InvalidEvent
    );

    // Missing port on Resolved/Use is invalid.
    let mut no_port = net_ev(
        NetVerb::Connect,
        Some("example.com"),
        None,
        Some(public),
        None,
    );
    no_port.phase = Phase::Resolved;
    assert_eq!(
        engine.decide(&no_port).unwrap_err(),
        PermissionError::InvalidEvent
    );

    // Nonzero port and pinned IP are accepted on Resolved and Use.
    let mut resolved = net_ev(
        NetVerb::Connect,
        Some("example.com"),
        Some(443),
        Some(public),
        None,
    );
    resolved.phase = Phase::Resolved;
    assert!(allowed(&policy, &resolved));
    let mut used = resolved.clone();
    used.phase = Phase::Use;
    assert!(allowed(&policy, &used));

    // Port 0 is invalid for non-listen endpoint verbs and for listen in
    // Use/Resolved, but allowed for request-phase ephemeral listen binds.
    let mut connect_zero = net_ev(
        NetVerb::Connect,
        Some("example.com"),
        Some(0),
        Some(public),
        None,
    );
    assert_eq!(
        engine.decide(&connect_zero).unwrap_err(),
        PermissionError::InvalidEvent
    );
    connect_zero.phase = Phase::Use;
    assert_eq!(
        engine.decide(&connect_zero).unwrap_err(),
        PermissionError::InvalidEvent
    );
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let ephemeral = net_ev(
        NetVerb::Listen,
        Some("127.0.0.1"),
        Some(0),
        Some(loopback),
        None,
    );
    assert!(allowed(&policy, &ephemeral));
    let mut listen_use = ephemeral.clone();
    listen_use.phase = Phase::Use;
    assert_eq!(
        engine.decide(&listen_use).unwrap_err(),
        PermissionError::InvalidEvent
    );

    // Conflicting literal host and pinned IP is InvalidEvent.
    let mut conflict = net_ev(
        NetVerb::Connect,
        Some("203.0.113.10"),
        Some(443),
        Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 11))),
        None,
    );
    conflict.phase = Phase::Use;
    assert_eq!(
        engine.decide(&conflict).unwrap_err(),
        PermissionError::InvalidEvent
    );
    let mut mapped_match = net_ev(
        NetVerb::Connect,
        Some("::ffff:203.0.113.10"),
        Some(443),
        Some(public),
        None,
    );
    mapped_match.phase = Phase::Use;
    let validator = PermissionEngine::allow_all();
    assert_eq!(
        validator.decide(&mapped_match).unwrap(),
        PermissionDecision::Allow
    );
}

#[test]
fn querying_hostname_with_ip_or_cidr_deny_is_conditional() {
    let base = host_base("/");
    let allowed_only = policy_from_flags(base, &["--allow-net=connect@host:example.com:443"]);
    assert_eq!(
        allowed_only
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:example.com:443"),
                base
            )
            .unwrap(),
        PermissionState::Granted
    );

    let cidr_deny = policy_from_flags(
        base,
        &[
            "--allow-net=connect@host:example.com:443",
            "--deny-net=connect@cidr:10.0.0.0/8",
        ],
    );
    assert_eq!(
        cidr_deny
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:example.com:443"),
                base
            )
            .unwrap(),
        PermissionState::Conditional
    );

    let ip_deny = policy_from_flags(
        base,
        &[
            "--allow-net=connect@host:example.com:443",
            "--deny-net=connect@host:10.0.0.1:443",
        ],
    );
    assert_eq!(
        ip_deny
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:example.com:443"),
                base
            )
            .unwrap(),
        PermissionState::Conditional
    );

    let engine = PermissionEngine::new(cidr_deny);
    assert_eq!(
        engine
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:example.com:443"),
                base
            )
            .unwrap(),
        PermissionState::Conditional
    );
}

#[test]
fn ipv6_cidrs_match_ipv4_candidates_through_mapped_form() {
    let base = host_base("/");
    let target = IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3));
    let other = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7));

    let deny_all = policy_from_flags(base, &["--allow-all", "--deny-net=connect@cidr:::/0"]);
    assert!(!allowed(
        &deny_all,
        net_ev(NetVerb::Connect, None, Some(443), Some(target), None)
    ));

    let deny_mapped_80 = policy_from_flags(
        base,
        &["--allow-all", "--deny-net=connect@cidr:::ffff:0:0/80"],
    );
    assert!(!allowed(
        &deny_mapped_80,
        net_ev(NetVerb::Connect, None, Some(443), Some(target), None)
    ));

    let deny_mapped_104 = policy_from_flags(
        base,
        &["--allow-all", "--deny-net=connect@cidr:::ffff:10.0.0.0/104"],
    );
    assert!(!allowed(
        &deny_mapped_104,
        net_ev(NetVerb::Connect, None, Some(443), Some(target), None)
    ));
    assert!(allowed(
        &deny_mapped_104,
        net_ev(NetVerb::Connect, None, Some(443), Some(other), None)
    ));
}

#[test]
fn decide_validates_event_invariants_on_unrestricted_fast_path() {
    let engine = PermissionEngine::allow_all();
    assert!(engine.is_unrestricted_fast_path());
    let malformed = fs_ev(FsVerb::Read, Namespace::Host, "relative/path");
    assert_eq!(
        engine.decide(&malformed).unwrap_err(),
        PermissionError::InvalidEvent
    );
    assert!(engine.evaluate(&malformed).is_err());
    assert_eq!(
        engine.decide(&env_ev(EnvVerb::Read, "VALID")).unwrap(),
        PermissionDecision::Allow
    );
    let long_key = "A".repeat(MAX_SELECTOR_BYTES + 1);
    assert_eq!(
        engine
            .decide(&env_ev(EnvVerb::Read, &long_key))
            .unwrap_err(),
        PermissionError::InvalidEvent
    );
}

#[test]
fn lock_and_seal_are_irreversible_across_clones_and_late_mutation_fails() {
    let base = host_base("/");
    let engine = PermissionEngine::builder(PermissionPolicy::allow_all())
        .with_revocation(true)
        .build();
    let clone = engine.clone();
    assert!(engine.is_locked());
    assert!(!engine.is_sealed());

    // Construction-only mutators refuse to mutate an already-locked engine
    // and cannot unseal or add hooks/observers through another clone.
    assert_eq!(
        engine.clone().try_with_revocation(true).unwrap_err(),
        PermissionError::locked()
    );
    assert_eq!(
        engine
            .clone()
            .try_with_hook(|_event: &PermissionEvent| PermissionDecision::Allow)
            .unwrap_err(),
        PermissionError::locked()
    );
    assert_eq!(
        engine
            .clone()
            .try_with_observer(|_record: &PermissionAudit| {})
            .unwrap_err(),
        PermissionError::locked()
    );
    assert_eq!(
        PermissionError::locked().code(),
        VAEL_PERMISSIONS_LOCKED_CODE
    );

    clone.seal();
    assert!(engine.is_sealed());
    assert!(clone.is_sealed());
    let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:LATE");
    let error = engine.revoke(&descriptor, base).unwrap_err();
    assert_eq!(error, PermissionError::Sealed);
    assert_eq!(error.code(), VAEL_PERMISSIONS_SEALED_CODE);
    assert_eq!(
        clone.clone().try_with_revocation(true).unwrap_err(),
        PermissionError::locked()
    );
    assert!(clone.is_sealed());
    assert!(engine.is_sealed());
    assert_eq!(engine.revision(), 0);
}

#[test]
fn seal_and_revoke_are_serialized_with_no_post_seal_revocation() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let base = host_base("/");
    for _round in 0..8 {
        let engine = PermissionEngine::builder(PermissionPolicy::allow_all())
            .with_revocation(true)
            .build();
        let sealed = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        for index in 0..8 {
            let engine = engine.clone();
            let sealed = Arc::clone(&sealed);
            handles.push(std::thread::spawn(move || {
                let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
                    .with_verb(Verb::Env(EnvVerb::Write))
                    .unwrap()
                    .with_target(format!("key:T{index}"));
                let was_sealed = sealed.load(Ordering::Acquire);
                let result = engine.revoke(&descriptor, base);
                if was_sealed {
                    assert_eq!(result.as_ref().unwrap_err(), &PermissionError::Sealed);
                }
                (index, result.is_ok())
            }));
        }
        let sealer = engine.clone();
        let sealed_flag = Arc::clone(&sealed);
        let seal_handle = std::thread::spawn(move || {
            sealer.seal();
            sealed_flag.store(true, Ordering::Release);
        });
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.join().unwrap());
        }
        seal_handle.join().unwrap();
        let ok_count = results.iter().filter(|(_, ok)| *ok).count() as u64;
        assert_eq!(engine.revision(), ok_count);
        assert!(engine.is_sealed());
        let later = PermissionDescriptor::domain(PermissionDomain::Env)
            .with_verb(Verb::Env(EnvVerb::Write))
            .unwrap()
            .with_target("key:AFTER");
        assert_eq!(
            engine.revoke(&later, base).unwrap_err(),
            PermissionError::Sealed
        );
        for (index, ok) in results {
            let outcome = engine.evaluate(&env_ev(EnvVerb::Write, &format!("T{index}")));
            assert_eq!(outcome.is_err(), ok, "index {index}");
        }
        // No revocation landed after seal.
        assert!(engine.evaluate(&env_ev(EnvVerb::Write, "AFTER")).is_ok());
    }
}

#[test]
fn revocation_cap_failure_is_atomic_and_preserves_existing_revocations() {
    let base = host_base("/");
    let engine = PermissionEngine::new(policy_from_flags(base, &["--allow-all", "--deny-run"]));
    for index in 0..(MAX_REVOCATIONS - 1) {
        let descriptor = PermissionDescriptor::domain(PermissionDomain::Env)
            .with_verb(Verb::Env(EnvVerb::Write))
            .unwrap()
            .with_target(format!("key:CAP{index}"));
        engine.revoke(&descriptor, base).unwrap();
    }
    let revision_before = engine.revision();

    // A domain-wide descriptor would need more than the one remaining slot;
    // the whole revocation fails atomically without partial additions.
    let whole_domain = PermissionDescriptor::domain(PermissionDomain::Env);
    assert_eq!(
        engine.revoke(&whole_domain, base).unwrap_err(),
        PermissionError::LimitExceeded
    );
    assert_eq!(engine.revision(), revision_before);
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "CAP0")).is_err());
    assert!(engine.evaluate(&env_ev(EnvVerb::Read, "CAP0")).is_ok());

    // The final slot still works, then any new revocation fails closed.
    let last = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:LAST");
    engine.revoke(&last, base).unwrap();
    assert_eq!(engine.revision(), MAX_REVOCATIONS as u64);
    let overflow = PermissionDescriptor::domain(PermissionDomain::Env)
        .with_verb(Verb::Env(EnvVerb::Write))
        .unwrap()
        .with_target("key:OVERFLOW");
    assert_eq!(
        engine.revoke(&overflow, base).unwrap_err(),
        PermissionError::LimitExceeded
    );
    assert_eq!(engine.revision(), MAX_REVOCATIONS as u64);
    // Existing revocations remain intact after failed overflow attempts.
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "CAP0")).is_err());
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "LAST")).is_err());
    assert!(engine.evaluate(&env_ev(EnvVerb::Write, "OVERFLOW")).is_ok());
}

#[test]
fn manifest_modes_preserve_omitted_vs_empty_allow_and_deny_overrides() {
    let base = host_base("/work");
    assert_eq!(
        ManifestPermissionMode::default(),
        ManifestPermissionMode::CeilingOnly
    );

    // Omitted allow: no ceiling, adds only denies.
    let deny_only = ManifestPermissionLayer::new(
        None,
        layer_from_flags(base, &["--deny-fs=write@tree:./inputs"]),
    );
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::CeilingOnly,
        manifest_layers: vec![deny_only.clone()],
        cli_layer: layer_from_flags(base, &["--allow-all"]),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // Explicit empty allow caps at none in both modes, even with --allow-all.
    let empty_cap =
        ManifestPermissionLayer::new(Some(PermissionLayer::closed()), PermissionLayer::closed());
    for mode in [
        ManifestPermissionMode::CeilingOnly,
        ManifestPermissionMode::ActiveLocal,
    ] {
        let resolved = compose_cli_permissions(LauncherPermissionInputs {
            manifest_mode: mode,
            manifest_layers: vec![empty_cap.clone()],
            cli_layer: layer_from_flags(base, &["--allow-all"]),
            ..LauncherPermissionInputs::default()
        })
        .unwrap();
        assert!(!allowed(
            &resolved.policy,
            fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
        ));
        assert!(!allowed(&resolved.policy, env_ev(EnvVerb::Read, "ANY")));
    }

    // ActiveLocal with an explicit CLI allow intersects with the manifest
    // ceiling: the manifest cannot widen the CLI grant (read is not
    // granted), and the CLI grant cannot widen the manifest ceiling
    // (write is not granted). Denies still override in every mode.
    let active_allow = ManifestPermissionLayer::new(
        Some(layer_from_flags(base, &["--allow-fs=read@tree:./inputs"])),
        PermissionLayer::closed(),
    );
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![active_allow.clone()],
        cli_layer: layer_from_flags(base, &["--allow-fs=write"]),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/other.txt"))
    ));

    // The intersection that both layers grant survives.
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![active_allow],
        cli_layer: layer_from_flags(base, &["--allow-fs=read,write"]),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/outside/a.txt"))
    ));

    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![ManifestPermissionLayer::new(
            Some(layer_from_flags(base, &["--allow-fs=read@tree:./inputs"])),
            layer_from_flags(base, &["--deny-fs=read@path:./inputs/a.txt"]),
        )],
        cli_layer: PermissionLayer::closed(),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/b.txt"))
    ));

    // CeilingOnly intersects a CLI grant with a manifest ceiling.
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::CeilingOnly,
        manifest_layers: vec![ManifestPermissionLayer::new(
            Some(layer_from_flags(base, &["--allow-fs=read@tree:./inputs"])),
            PermissionLayer::closed(),
        )],
        cli_layer: layer_from_flags(base, &["--allow-fs=read,write"]),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/outside.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
}

#[test]
fn active_local_workspace_member_cannot_widen_root_and_explicit_allow_intersects() {
    let base = host_base("/work");
    // Workspace root grants fs:read tree + env:read; the member manifest
    // tries to additionally grant fs:write and drop the env grant. The
    // layers intersect, so write and env stay denied even with no
    // explicit launcher allow at all.
    let root = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &[
                "--allow-fs=read@tree:./inputs",
                "--allow-env=read@key:APP_MODE",
            ],
        )),
        PermissionLayer::closed(),
    );
    let member = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &["--allow-fs=read,write@tree:./inputs"],
        )),
        PermissionLayer::closed(),
    );
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![root, member],
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        env_ev(EnvVerb::Read, "APP_MODE")
    ));

    // Explicit `--allow-env=read` cannot be widened by a manifest granting
    // fs: the fs grant never appears, and the intersection (env only where
    // the manifest also grants it) is empty here.
    let manifest = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &["--allow-fs=read,write@tree:./inputs"],
        )),
        PermissionLayer::closed(),
    );
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![manifest],
        cli_layer: layer_from_flags(base, &["--allow-env=read"]),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(FsVerb::Write, Namespace::Host, &host("/work/inputs/a.txt"))
    ));

    // A pure deny-only launcher layer is not an allow ceiling: active
    // manifest allows still grant underneath it, minus the deny.
    let manifest = ManifestPermissionLayer::new(
        Some(layer_from_flags(
            base,
            &[
                "--allow-fs=read@tree:./inputs",
                "--allow-env=read@key:APP_MODE",
            ],
        )),
        PermissionLayer::closed(),
    );
    let resolved = compose_cli_permissions(LauncherPermissionInputs {
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers: vec![manifest],
        cli_layer: layer_from_flags(
            base,
            &[&format!(
                "--deny-fs=read@path:{}",
                host("/work/inputs/secret.txt")
            )],
        ),
        ..LauncherPermissionInputs::default()
    })
    .unwrap();
    assert!(allowed(
        &resolved.policy,
        fs_ev(FsVerb::Read, Namespace::Host, &host("/work/inputs/a.txt"))
    ));
    assert!(!allowed(
        &resolved.policy,
        fs_ev(
            FsVerb::Read,
            Namespace::Host,
            &host("/work/inputs/secret.txt")
        )
    ));
    assert!(allowed(&resolved.policy, env_ev(EnvVerb::Read, "APP_MODE")));
}

#[test]
fn child_worker_overlay_parent_revocation_blocks_child_without_reverse_effect() {
    let base = host_base("/work");
    let policy = policy_from_flags(
        base,
        &[
            "--allow-env=read@key:APP_X",
            "--allow-env=read@key:APP_Y",
            "--allow-env=read@key:APP_Z",
            "--allow-fs=read@tree:./in",
        ],
    );
    let parent = Arc::new(
        PermissionEngine::builder(policy)
            .with_revocation(true)
            .build(),
    );
    let child = parent.child_overlay();
    let sibling = parent.child_overlay();

    // Both overlays start from the parent's grants.
    assert!(child.evaluate(&env_ev(EnvVerb::Read, "APP_X")).is_ok());
    assert!(sibling.evaluate(&env_ev(EnvVerb::Read, "APP_X")).is_ok());
    assert!(!child.is_unrestricted_fast_path());

    // (b) A child revocation never denies the parent or siblings.
    child
        .revoke_scope(
            PermissionDomain::Env,
            Some(Verb::Env(EnvVerb::Read)),
            Some("key:APP_X"),
            base,
        )
        .unwrap();
    assert!(child.evaluate(&env_ev(EnvVerb::Read, "APP_X")).is_err());
    assert!(parent.evaluate(&env_ev(EnvVerb::Read, "APP_X")).is_ok());
    assert!(sibling.evaluate(&env_ev(EnvVerb::Read, "APP_X")).is_ok());

    // (a) A parent revocation immediately denies the child (and advances
    // the composite revision), including through query.
    let child_revision_before = child.revision();
    parent
        .revoke_scope(
            PermissionDomain::Env,
            Some(Verb::Env(EnvVerb::Read)),
            Some("key:APP_Y"),
            base,
        )
        .unwrap();
    assert!(child.revision() > child_revision_before);
    assert!(child.evaluate(&env_ev(EnvVerb::Read, "APP_Y")).is_err());
    assert_eq!(
        child
            .query(
                PermissionDomain::Env,
                Some(Verb::Env(EnvVerb::Read)),
                Some("key:APP_Y"),
                base,
            )
            .unwrap(),
        PermissionState::Denied
    );

    // (c) Sealing the child never prevents a later parent revocation.
    child.seal();
    assert!(child.is_sealed());
    assert!(!parent.is_sealed());
    parent
        .revoke_scope(
            PermissionDomain::Env,
            Some(Verb::Env(EnvVerb::Read)),
            Some("key:APP_Z"),
            base,
        )
        .unwrap();
    assert!(child.evaluate(&env_ev(EnvVerb::Read, "APP_Z")).is_err());
    assert!(parent.evaluate(&env_ev(EnvVerb::Read, "APP_Z")).is_err());

    // An overlay of the sealed allow-all fast path stays on the fast path.
    let fast_parent = Arc::new(PermissionEngine::allow_all());
    let fast_child = fast_parent.child_overlay();
    assert!(fast_child.is_unrestricted_fast_path());
    assert!(fast_child.evaluate(&env_ev(EnvVerb::Read, "ANY")).is_ok());
}

#[test]
fn env_permissions_reject_duplicates_budget_and_preserve_trailing_whitespace() {
    let base = host_base("/work");
    let duplicate = parse_env_permissions(
        [("VAELJS_ALLOW_ENV", "read"), ("VAELJS_ALLOW_ENV", "write")],
        base,
    )
    .unwrap_err();
    assert_eq!(duplicate, PermissionError::InvalidCombination);

    let huge = "x".repeat(MAX_RULE_TEXT_BYTES + 1);
    let budget = parse_env_permissions([("VAELJS_PERMISSIONS", huge.as_str())], base).unwrap_err();
    assert_eq!(budget, PermissionError::LimitExceeded);

    // Trailing whitespace after '@' is part of the selector payload on Unix;
    // Windows rejects trailing spaces in path components.
    let trailing_space_flag = format!("read@path:{}", host("/work/file "));
    #[cfg(not(windows))]
    {
        let config =
            parse_env_permissions([("VAELJS_ALLOW_FS", trailing_space_flag.as_str())], base)
                .unwrap();
        let policy = compose_cli_permissions(LauncherPermissionInputs {
            env_config: config,
            ..LauncherPermissionInputs::default()
        })
        .unwrap()
        .policy;
        assert!(allowed(
            &policy,
            fs_ev(FsVerb::Read, Namespace::Host, &host("/work/file "))
        ));
        assert!(!allowed(
            &policy,
            fs_ev(FsVerb::Read, Namespace::Host, &host("/work/file"))
        ));
    }
    #[cfg(windows)]
    {
        assert_eq!(
            parse_env_permissions([("VAELJS_ALLOW_FS", trailing_space_flag.as_str())], base)
                .unwrap_err(),
            PermissionError::InvalidTarget
        );
    }
}

#[test]
fn host_path_selector_flavor_must_match_base_and_platform() {
    let windows = Path::new(r"C:\work");
    let unix = Path::new("/work");

    // Slash-rooted Unix paths cannot be anchored to a Windows base; rejecting
    // them prevents deny rules from silently parsing as inert Unix selectors.
    for flag in [
        "--allow-fs=read@path:/secret",
        "--allow-fs=read@tree:/secret",
        "--deny-fs=read@path:/secret",
        "--deny-fs=read@tree:/secret",
        "--allow-run=spawn@bin:/bin/sh",
        "--allow-ffi=open@lib:/lib/libfoo.so",
        "--allow-native=load@addon:/secret/evil.node",
    ] {
        assert_eq!(
            parse_cli_permission_flag(flag, windows).unwrap_err(),
            PermissionError::InvalidTarget,
            "{flag}"
        );
    }
    assert_eq!(
        FsSelector::parse("path:/secret", windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        FsSelector::parse("tree:/secret", windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        RunSelector::parse("bin:/bin/sh", windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        FfiSelector::parse("lib:/lib/libfoo.so", windows).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        NativeSelector::parse("addon:/secret/evil.node", windows).unwrap_err(),
        PermissionError::InvalidTarget
    );

    // A valid Windows deny rule still applies to Windows host events.
    let policy = policy_from_flags_on(
        Platform::Windows,
        windows,
        &["--allow-all", r"--deny-fs=read@tree:C:\work\secret"],
    );
    assert!(!allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\work\secret\file.txt")
    ));
    assert!(allowed(
        &policy,
        fs_ev(FsVerb::Read, Namespace::Host, r"C:\work\public\file.txt")
    ));

    // Policy construction validates flavor consistency against a platform.
    assert_eq!(
        policy.validate_for_platform(Platform::Unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        policy.clone().with_platform(Platform::Unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert!(policy.with_platform(Platform::Windows).is_ok());

    // The inverse mismatch is rejected against a Unix base as well.
    for flag in [
        r"--allow-fs=read@path:C:\secret",
        r"--deny-fs=read@tree:C:\secret",
        r"--allow-run=spawn@bin:C:\sh.exe",
        r"--allow-ffi=open@lib:C:\x.dll",
        r"--allow-native=load@addon:C:\x.node",
    ] {
        assert_eq!(
            parse_cli_permission_flag(flag, unix).unwrap_err(),
            PermissionError::InvalidTarget,
            "{flag}"
        );
    }
    assert_eq!(
        FsSelector::parse(r"tree:C:\secret", unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        RunSelector::parse(r"bin:C:\sh.exe", unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        FfiSelector::parse(r"lib:C:\x.dll", unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(
        NativeSelector::parse(r"addon:C:\x.node", unix).unwrap_err(),
        PermissionError::InvalidTarget
    );
}

#[test]
fn with_rule_rejects_cross_flavor_rule_for_policy_platform() {
    let unix_base = Path::new("/work");
    let windows_base = Path::new(r"C:\work");

    // A Unix-flavored rule cannot be added to a Windows policy.
    for flag in [
        "--allow-fs=read@path:/secret",
        "--deny-fs=read@tree:/secret",
        "--allow-run=spawn@bin:/bin/sh",
        "--allow-ffi=open@lib:/lib/libfoo.so",
        "--allow-native=load@addon:/secret/evil.node",
    ] {
        let rule = parse_cli_permission_flag(flag, unix_base).unwrap();
        let policy = PermissionPolicy::deny_all()
            .with_platform(Platform::Windows)
            .unwrap();
        assert_eq!(
            policy.with_rule(rule).unwrap_err(),
            PermissionError::InvalidTarget,
            "{flag}"
        );
    }

    // A Windows-flavored rule cannot be added to a Unix policy.
    for flag in [
        r"--allow-fs=read@path:C:\secret",
        r"--deny-fs=read@tree:C:\secret",
        r"--allow-run=spawn@bin:C:\sh.exe",
        r"--allow-ffi=open@lib:C:\x.dll",
        r"--allow-native=load@addon:C:\x.node",
    ] {
        let rule = parse_cli_permission_flag(flag, windows_base).unwrap();
        let policy = PermissionPolicy::deny_all()
            .with_platform(Platform::Unix)
            .unwrap();
        assert_eq!(
            policy.with_rule(rule).unwrap_err(),
            PermissionError::InvalidTarget,
            "{flag}"
        );
    }

    // Matching flavors still succeed on each policy platform.
    let windows_policy = PermissionPolicy::deny_all()
        .with_platform(Platform::Windows)
        .unwrap()
        .with_rule(
            parse_cli_permission_flag(r"--deny-fs=read@tree:C:\secret", windows_base).unwrap(),
        )
        .unwrap();
    assert_eq!(windows_policy.platform(), Platform::Windows);
    let unix_policy = PermissionPolicy::deny_all()
        .with_platform(Platform::Unix)
        .unwrap()
        .with_rule(parse_cli_permission_flag("--deny-fs=read@tree:/secret", unix_base).unwrap())
        .unwrap();
    assert_eq!(unix_policy.platform(), Platform::Unix);
}

#[test]
fn engine_construction_rejects_cross_flavor_selectors() {
    let unix_base = Path::new("/work");
    let windows_base = Path::new(r"C:\work");

    // Unix-flavored selector built for a Unix policy rejected by a Windows
    // engine fails closed with InvalidTarget instead of becoming an inert rule.
    let unix_selector_policy =
        policy_from_flags_on(Platform::Unix, unix_base, &["--deny-fs=read@tree:/secret"]);
    assert_eq!(unix_selector_policy.platform(), Platform::Unix);
    assert_eq!(
        PermissionEngine::builder(unix_selector_policy.clone())
            .with_platform(Platform::Windows)
            .try_build()
            .unwrap_err(),
        PermissionError::InvalidTarget
    );

    // Windows-flavored selector built for a Windows policy rejected by a Unix
    // engine fails closed too.
    let windows_selector_policy = policy_from_flags_on(
        Platform::Windows,
        windows_base,
        &[r"--deny-fs=read@tree:C:\secret"],
    );
    assert_eq!(windows_selector_policy.platform(), Platform::Windows);
    assert_eq!(
        PermissionEngine::builder(windows_selector_policy.clone())
            .with_platform(Platform::Unix)
            .try_build()
            .unwrap_err(),
        PermissionError::InvalidTarget
    );

    // Infallible construction fails closed to a denying engine rather than
    // retaining the mismatched rules.
    let fallback_engine = PermissionEngine::builder(policy_from_flags_on(
        Platform::Unix,
        unix_base,
        &["--allow-all", "--deny-fs=read@tree:/secret"],
    ))
    .with_platform(Platform::Windows)
    .build();
    assert!(
        fallback_engine
            .evaluate(&env_ev(EnvVerb::Read, "X"))
            .is_err()
    );
}

#[test]
fn revoke_rejects_cross_flavor_selector_for_engine_platform() {
    let unix_base = Path::new("/work");
    let windows_base = Path::new(r"C:\work");
    let windows_engine = PermissionEngine::builder(
        PermissionPolicy::allow_all()
            .with_platform(Platform::Windows)
            .unwrap(),
    )
    .with_platform(Platform::Windows)
    .with_revocation(true)
    .try_build()
    .unwrap();

    for target in ["path:/secret", "path:secret"] {
        let descriptor = PermissionDescriptor::domain(PermissionDomain::Fs)
            .with_verb(Verb::Fs(FsVerb::Read))
            .unwrap()
            .with_target(target);
        assert_eq!(
            windows_engine.revoke(&descriptor, unix_base).unwrap_err(),
            PermissionError::InvalidTarget,
            "{target}"
        );
    }
    assert_eq!(
        windows_engine
            .revoke_scope(
                PermissionDomain::Fs,
                Some(Verb::Fs(FsVerb::Read)),
                Some("path:/secret"),
                unix_base,
            )
            .unwrap_err(),
        PermissionError::InvalidTarget
    );
    assert_eq!(windows_engine.revision(), 0);

    // A Windows-flavored revocation on the same engine still succeeds.
    let windows_descriptor = PermissionDescriptor::domain(PermissionDomain::Fs)
        .with_verb(Verb::Fs(FsVerb::Read))
        .unwrap()
        .with_target(r"path:C:\secret");
    assert_eq!(
        windows_engine
            .revoke(&windows_descriptor, windows_base)
            .unwrap(),
        PermissionState::Denied
    );
    assert_eq!(windows_engine.revision(), 1);
}

#[test]
fn engine_hostname_query_is_conditional_when_ip_or_cidr_revocation_exists() {
    let base = host_base("/");
    let query_hostname = |engine: &PermissionEngine| {
        engine
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:example.com:443"),
                base,
            )
            .unwrap()
    };

    let allow_all = PermissionEngine::builder(PermissionPolicy::allow_all())
        .with_revocation(true)
        .build();
    assert_eq!(query_hostname(&allow_all), PermissionState::Granted);
    allow_all
        .revoke_scope(
            PermissionDomain::Net,
            Some(Verb::Net(NetVerb::Connect)),
            Some("host:127.0.0.1:443"),
            base,
        )
        .unwrap();
    assert_eq!(query_hostname(&allow_all), PermissionState::Conditional);
    assert_eq!(
        allow_all
            .query(
                PermissionDomain::Net,
                Some(Verb::Net(NetVerb::Connect)),
                Some("host:127.0.0.1:443"),
                base,
            )
            .unwrap(),
        PermissionState::Denied
    );

    let hostname_allowed = PermissionEngine::new(policy_from_flags(
        base,
        &["--allow-net=connect@host:example.com:443"],
    ));
    assert_eq!(query_hostname(&hostname_allowed), PermissionState::Granted);
    hostname_allowed
        .revoke_scope(
            PermissionDomain::Net,
            Some(Verb::Net(NetVerb::Connect)),
            Some("cidr:10.0.0.0/8"),
            base,
        )
        .unwrap();
    assert_eq!(
        query_hostname(&hostname_allowed),
        PermissionState::Conditional
    );
}
