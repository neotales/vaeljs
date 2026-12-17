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
    )
    .expect("parse_rcvar");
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

#[test]
fn freebsd_jails_empty_root_and_object_addresses() {
    // Empty root object parses as an empty list (FREEBSD-11).
    assert_eq!(jails::parse_jls_json("{}").expect("empty root").len(), 0);
    // Object-form addresses are extracted and nested raw values are
    // compact JSON, never "[object]" (FREEBSD-08).
    let parsed = jails::parse_jls_json(
        r#"{"jail-information":{"jail":[{"jid":1,"name":"db","ip4.addr":[{"addr":"10.0.0.1","netmask":"255.255.255.0"}]}]}}"#,
    )
    .expect("object-form ip parses");
    assert_eq!(parsed[0].ipv4, vec!["10.0.0.1"]);
    let raw_ip = &parsed[0].raw["ip4.addr"];
    assert!(
        raw_ip.contains("10.0.0.1"),
        "raw preserves nested ip: {raw_ip}"
    );
    assert!(
        !raw_ip.contains("[object]"),
        "raw must not collapse objects: {raw_ip}"
    );
}

#[test]
fn freebsd_jails_json_rejects_malformed_numbers() {
    // RFC 8259 grammar: no leading zeros, bare minus, trailing dot, or
    // malformed exponents.
    for bad in ["01", "00", "-01", "1.", "-", "1e+", "1e", "1e++1", "--1"] {
        let fixture =
            format!(r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"x","extra":{bad}}}]}}}}"#);
        assert!(
            matches!(
                jails::parse_jls_json(&fixture),
                Err(FreeBsdError::InvalidFormat(_))
            ),
            "number {bad:?} must be rejected"
        );
    }
    for good in ["0", "-0", "123", "-12.5", "1e10", "1E+10", "0.5e-2"] {
        let fixture =
            format!(r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"x","extra":{good}}}]}}}}"#);
        let parsed = jails::parse_jls_json(&fixture).expect("valid number parses");
        assert_eq!(parsed[0].raw["extra"], good);
    }
}

#[test]
fn freebsd_jails_json_rejects_non_hex_unicode_escape() {
    // `"\u+041"` must be rejected: `+` is not an ASCII hex digit even
    // though `u16::from_str_radix` would accept a leading `+`.
    for bad in [r"\u+041", r"\uXXXX", r"\u12G4", r"\u 123"] {
        let fixture =
            format!(r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"x{bad}y"}}]}}}}"#);
        assert!(
            matches!(
                jails::parse_jls_json(&fixture),
                Err(FreeBsdError::InvalidFormat(_))
            ),
            "escape {bad:?} must be rejected"
        );
    }
}

#[test]
fn freebsd_jails_json_enforces_max_fields() {
    let jail_with_fields = |count: usize| {
        let mut fields = String::from(r#"{"jid":1,"name":"x""#);
        for i in 0..count {
            fields.push_str(&format!(r#","f{i}":0"#));
        }
        fields.push('}');
        format!(r#"{{"jail-information":{{"jail":[{fields}]}}}}"#)
    };
    // jid+name + (MAX-2) filler = exactly MAX fields: accepted.
    let at_cap = jail_with_fields(jails::MAX_JAIL_FIELDS - 2);
    let parsed = jails::parse_jls_json(&at_cap).expect("at-cap object parses");
    assert_eq!(parsed[0].raw.len(), jails::MAX_JAIL_FIELDS);
    // One more field exceeds the cap.
    let over_cap = jail_with_fields(jails::MAX_JAIL_FIELDS - 1);
    assert!(matches!(
        jails::parse_jls_json(&over_cap),
        Err(FreeBsdError::LimitExceeded(_))
    ));
}

#[test]
fn freebsd_rcvar_record_cap_and_ip_expansion_cap() {
    // One record over MAX_RCVAR_RECORDS fails closed.
    let mut many = String::new();
    for i in 0..=rc::MAX_RCVAR_RECORDS {
        many.push_str(&format!("k{i}=v{i}\n"));
    }
    assert!(matches!(
        rc::parse_rcvar(&many),
        Err(FreeBsdError::LimitExceeded(_))
    ));
    let at_cap = rc::parse_rcvar(
        &many
            .lines()
            .take(rc::MAX_RCVAR_RECORDS)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .expect("at-cap rcvar parses");
    assert_eq!(at_cap.len(), rc::MAX_RCVAR_RECORDS);

    // A single comma-delimited ip4.addr field cannot expand past the
    // per-jail IP budget, and the combined families share it.
    let ips: Vec<String> = (0..jails::MAX_IP_ENTRIES_PER_JAIL + 1)
        .map(|i| format!("10.0.0.{i}"))
        .collect();
    let fixture = format!(
        r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"x","ip4.addr":"{}"}}]}}}}"#,
        ips.join(",")
    );
    assert!(matches!(
        jails::parse_jls_json(&fixture),
        Err(FreeBsdError::LimitExceeded(_))
    ));
    // Array-form entries count every comma element too.
    let fixture_arr = format!(
        r#"{{"jail-information":{{"jail":[{{"jid":1,"name":"x","ip6.addr":["{}"]}}]}}}}"#,
        ips.join(",")
    );
    assert!(matches!(
        jails::parse_jls_json(&fixture_arr),
        Err(FreeBsdError::LimitExceeded(_))
    ));
}

#[test]
fn freebsd_rc_status_exit_code_distinguishes_probe_failure() {
    let stopped = rc::parse_service_status("sshd", 1, "sshd is not running.\n", "");
    assert!(!stopped.running);
    assert_eq!(stopped.exit_code, Some(1));
    let running = rc::parse_service_status("sshd", 0, "sshd is running as pid 7.\n", "");
    assert!(running.running);
    assert_eq!(running.exit_code, Some(0));
}
