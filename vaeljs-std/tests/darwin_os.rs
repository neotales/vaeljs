use std::collections::BTreeMap;

use vaeljs_std::darwin::{
    DarwinError, DarwinErrorCode, PlistValue, keychain, launchd, parse_plist, read_file,
    write_binary_file, write_xml_file,
};

#[test]
fn darwin_plist_file_roundtrip_and_codec() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let xml_path = tmp.path().join("test.plist");
    let bin_path = tmp.path().join("test.bplist");

    let mut dict = BTreeMap::new();
    dict.insert(
        "Label".to_owned(),
        PlistValue::String("com.vael.test".to_owned()),
    );
    dict.insert("RunAtLoad".to_owned(), PlistValue::Boolean(true));
    let val = PlistValue::Dict(dict);

    write_xml_file(&xml_path, &val).expect("write_xml_file");
    let read_xml = read_file(&xml_path).expect("read xml");
    assert_eq!(read_xml, val);

    write_binary_file(&bin_path, &val).expect("write_binary_file");
    let read_bin = read_file(&bin_path).expect("read binary");
    assert_eq!(read_bin, val);
}

#[test]
fn darwin_launchd_parsers_and_render_plist() {
    let list_out = "\
PID\tStatus\tLabel\n\
-\t0\tcom.apple.Finder\n\
1234\t0\tcom.vael.daemon\n\
-\t78\tcom.vael.failed\n";
    let jobs = launchd::parse_launchctl_list(list_out);
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0].pid, None);
    assert_eq!(jobs[1].pid, Some(1234));
    assert_eq!(jobs[1].label, "com.vael.daemon");
    assert_eq!(jobs[2].status, 78);

    let domain_print_out = "\
system = {\n\
\ttype = system\n\
\tservices = {\n\
\t\t       0      - \tcom.apple.diagnosticd\n\
\t\t     512      - \tcom.vael.daemon\n\
\t\t       0     78 \tcom.vael.failed\n\
\t\t       -      0 \tcom.apple.Finder\n\
\t}\n\
\tendpoints = {\n\
\t\t0x1234 M A com.apple.ignored\n\
\t}\n\
}\n";
    let dom_jobs = launchd::parse_launchctl_domain_services(domain_print_out);
    assert_eq!(dom_jobs.len(), 4);
    assert_eq!(dom_jobs[0].pid, None);
    assert_eq!(dom_jobs[0].status, 0);
    assert_eq!(dom_jobs[0].label, "com.apple.diagnosticd");
    assert_eq!(dom_jobs[1].pid, Some(512));
    assert_eq!(dom_jobs[1].status, 0);
    assert_eq!(dom_jobs[1].label, "com.vael.daemon");
    assert_eq!(dom_jobs[2].pid, None);
    assert_eq!(dom_jobs[2].status, 78);
    assert_eq!(dom_jobs[2].label, "com.vael.failed");
    assert_eq!(dom_jobs[3].pid, None);
    assert_eq!(dom_jobs[3].status, 0);
    assert_eq!(dom_jobs[3].label, "com.apple.Finder");

    let print_out = "\
gui/501/com.vael.daemon = {\n\
\tactive count = 1\n\
\tpath = /Users/dev/Library/LaunchAgents/com.vael.daemon.plist\n\
\tstate = running\n\
\tprogram = /usr/local/bin/vael\n\
\tpid = 1234\n\
\tlast exit code = 0\n\
}\n";
    let st = launchd::parse_launchctl_print("com.vael.daemon", print_out);
    assert_eq!(st.state, "running");
    assert_eq!(st.pid, Some(1234));
    assert_eq!(st.last_exit_code, Some(0));
    assert_eq!(st.program.as_deref(), Some("/usr/local/bin/vael"));

    let mut env_vars = BTreeMap::new();
    env_vars.insert("VAEL_ENV".to_owned(), "prod".to_owned());
    let spec = launchd::LaunchdPlistSpec {
        label: "com.vael.worker".to_owned(),
        program_arguments: vec!["/usr/local/bin/vjs".to_owned(), "serve".to_owned()],
        working_directory: Some("/var/lib/vael".to_owned()),
        environment_variables: env_vars,
        run_at_load: Some(true),
        keep_alive: Some(true),
        standard_out_path: Some("/tmp/vael.out.log".to_owned()),
        standard_error_path: None,
        user_name: None,
        group_name: None,
    };
    let rendered = launchd::render_plist(&spec).expect("render_plist");
    let parsed = parse_plist(&rendered).expect("parse rendered plist");
    let root = parsed.as_dict().expect("dict");
    assert_eq!(
        root.get("Label").and_then(PlistValue::as_str),
        Some("com.vael.worker")
    );
    assert_eq!(
        root.get("RunAtLoad").and_then(PlistValue::as_bool),
        Some(true)
    );

    for bad in ["", "-bad", ".hidden", "a..b", "a/b", "a;b", "a\0b"] {
        assert!(matches!(
            launchd::validate_label(bad),
            Err(DarwinError::InvalidInput(_))
        ));
    }
}

#[test]
fn darwin_non_macos_reports_unsupported() {
    assert_eq!(keychain::is_available(), cfg!(target_os = "macos"));
    assert_eq!(launchd::is_available(), cfg!(target_os = "macos"));

    if !cfg!(target_os = "macos") {
        let err = keychain::get_secret("svc", "acct", None).unwrap_err();
        assert_eq!(err.code(), DarwinErrorCode::UnsupportedPlatform);
        let lerr = launchd::list(None).unwrap_err();
        assert_eq!(lerr.code(), DarwinErrorCode::UnsupportedPlatform);
    }
}
