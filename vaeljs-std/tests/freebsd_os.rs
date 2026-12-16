use vaeljs_std::freebsd::{FreeBsdError, FreeBsdErrorCode, jails, rc};

#[test]
fn freebsd_jails_json_parser_and_validation() {
    let fixture = r#"{
  "jail-information": {
    "jail": [
      {
        "jid": 3,
        "name": "web01",
        "host.hostname": "web01.internal",
        "path": "/jails/web01",
        "ip4.addr": "10.0.0.10",
        "ip6.addr": ["fd00::10", "fd00::11"],
        "state": "ACTIVE"
      }
    ]
  }
}"#;
    let parsed = jails::parse_jls_json(fixture).expect("parse_jls_json");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].jid, 3);
    assert_eq!(parsed[0].name, "web01");
    assert_eq!(parsed[0].host_hostname.as_deref(), Some("web01.internal"));
    assert_eq!(parsed[0].path.as_deref(), Some("/jails/web01"));
    assert_eq!(parsed[0].ipv4, vec!["10.0.0.10"]);
    assert_eq!(parsed[0].ipv6, vec!["fd00::10", "fd00::11"]);
    assert_eq!(parsed[0].state.as_deref(), Some("ACTIVE"));

    for bad in ["", "-bad", ".hidden", "a..b", "a/b", "a;b", "a\0b"] {
        assert!(matches!(
            jails::validate_jail_identifier(bad),
            Err(FreeBsdError::InvalidInput(_))
        ));
    }
}

#[test]
fn freebsd_jails_json_parser_large_string_is_linear_time() {
    let long = "a".repeat(512 * 1024);
    let fixture =
        format!(r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"web","path":"{long}"}}]}}}}"#);
    let started = std::time::Instant::now();
    let parsed = jails::parse_jls_json(&fixture).expect("large string parses");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].path.as_deref(), Some(long.as_str()));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "large JSON string took {:?}",
        started.elapsed()
    );
}

#[test]
fn freebsd_rc_parsers_and_validation() {
    let list = rc::parse_service_list("sshd\npf\n# comment\nnginx\n");
    assert_eq!(list, vec!["sshd", "pf", "nginx"]);

    let running = rc::parse_service_status("sshd", 0, "sshd is running as pid 4812.\n", "");
    assert!(running.running);
    assert_eq!(running.pid, Some(4812));

    let stopped = rc::parse_service_status("sshd", 1, "sshd is not running.\n", "");
    assert!(!stopped.running);
    assert_eq!(stopped.pid, None);

    let rcvars = rc::parse_rcvar(
        "# sshd\n#\nsshd_enable=\"YES\"\n#   (default: \"NO\")\nsshd_flags=\"-4\"\n",
    );
    assert_eq!(rcvars.len(), 2);
    assert_eq!(rcvars[0].name, "sshd_enable");
    assert_eq!(rcvars[0].value, "YES");
    assert_eq!(rcvars[0].default_value.as_deref(), Some("NO"));
    assert_eq!(rcvars[1].name, "sshd_flags");
    assert_eq!(rcvars[1].value, "-4");

    for bad in ["", "-bad", "a.b", "a/b", "a;b", "a\0b"] {
        assert!(matches!(
            rc::validate_service_name(bad),
            Err(FreeBsdError::InvalidInput(_))
        ));
    }
}

#[test]
fn freebsd_non_freebsd_reports_unsupported() {
    assert_eq!(jails::is_available(), cfg!(target_os = "freebsd"));
    assert_eq!(rc::is_available(), cfg!(target_os = "freebsd"));

    if !cfg!(target_os = "freebsd") {
        assert_eq!(
            jails::is_jailed().unwrap_err().code(),
            FreeBsdErrorCode::UnsupportedPlatform
        );
        assert_eq!(
            rc::list().unwrap_err().code(),
            FreeBsdErrorCode::UnsupportedPlatform
        );
    }
}
