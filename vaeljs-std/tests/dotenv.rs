use vaeljs_std::dotenv::{
    DotenvDocument, DotenvNode, DotenvQuoteStyle, parse, parse_document, stringify_document,
    stringify_pairs,
};

#[test]
fn parse_and_stringify_roundtrip_and_preserve_structure() {
    let raw = "# header\n\nexport NAME='Neo Env' # inline\nPORT=8080\n";
    let pairs = parse(raw);
    assert_eq!(
        pairs,
        vec![
            ("NAME".to_owned(), "Neo Env".to_owned()),
            ("PORT".to_owned(), "8080".to_owned()),
        ]
    );

    let mut doc = parse_document(raw);
    assert_eq!(doc.source(), raw);
    assert_eq!(doc.len(), 4);
    assert_eq!(doc.keys(), vec!["NAME", "PORT"]);
    assert_eq!(doc.comments(), vec!["header", "inline"]);
    assert!(doc.has("NAME"));
    assert_eq!(doc.get("NAME"), Some("Neo Env"));
    assert_eq!(doc.first_invalid(), None);

    assert!(matches!(doc.at(0), Some(DotenvNode::Comment { .. })));
    assert!(matches!(doc.at(1), Some(DotenvNode::Blank { .. })));
    assert!(matches!(
        doc.at(2),
        Some(DotenvNode::Assignment {
            exported: true,
            quote: DotenvQuoteStyle::Single,
            ..
        })
    ));

    // Edit in place preserves comment & quote style.
    doc.set("NAME", "Updated").expect("valid key");
    assert_eq!(doc.get("NAME"), Some("Updated"));
    assert_eq!(doc.source(), raw);

    // Remove preserves surrounding comments & blank lines.
    assert!(doc.remove("NAME"));
    assert!(!doc.remove("MISSING"));
    assert!(!doc.has("NAME"));
    assert_eq!(doc.source(), raw);
    assert_eq!(stringify_document(&doc), "# header\n\nPORT=8080\n");

    let serialized = stringify_pairs(&[
        ("A".to_owned(), "plain".to_owned()),
        ("B".to_owned(), "has space # hash".to_owned()),
    ]);
    assert_eq!(serialized, "A=plain\nB=\"has space # hash\"");
}

#[test]
fn document_builders_merge_and_invalid_reporting() {
    let mut doc = DotenvDocument::new();
    doc.add_comment("generated");
    doc.add_blank();
    doc.add_variable("HOST", "localhost").expect("valid key");
    doc.add_inline_comment("local host");
    doc.add_exported_variable("TOKEN", "a b # c")
        .expect("valid key");
    assert_eq!(
        doc.to_string(),
        "# generated\n\nHOST=localhost # local host\nexport TOKEN=\"a b # c\""
    );
    assert_eq!(
        doc.to_exports(),
        "# generated\n\nexport HOST=localhost # local host\nexport TOKEN=\"a b # c\""
    );

    let mut extra = DotenvDocument::new();
    extra.add_variable("HOST", "127.0.0.1").expect("valid key");
    extra.add_variable("PORT", "3000").expect("valid key");
    doc.merge(&extra);
    assert_eq!(doc.get("HOST"), Some("127.0.0.1"));
    assert_eq!(doc.get("PORT"), Some("3000"));

    let mut ordered = DotenvDocument::new();
    ordered.add_variable("KEEP", "old").expect("valid key");
    let mut dupes = DotenvDocument::new();
    dupes.add_variable("A", "1").expect("valid key");
    dupes.add_variable("B", "2").expect("valid key");
    dupes.add_variable("A", "3").expect("valid key");
    ordered.merge(&dupes);
    assert_eq!(ordered.get("A"), Some("3"));
    assert_eq!(ordered.get("KEEP"), Some("old"));
    assert_eq!(
        ordered.keys(),
        vec!["KEEP".to_owned(), "A".to_owned(), "B".to_owned()]
    );

    let bad = parse_document("OK=1\nbroken line\n");
    let inv = bad.first_invalid().expect("first_invalid present");
    assert_eq!(inv.span.line, 2);
}

#[test]
fn remove_preserves_multiline_comments_and_trailing_newline_on_sole_assignment() {
    let mut doc = DotenvDocument::new();
    doc.add_comment("a\nB=2");
    doc.add_variable("A", "1").expect("valid key");
    assert!(doc.remove("A"));
    assert!(!doc.has("A"));
    assert!(!doc.has("B"));
    assert_eq!(doc.to_pairs(), Vec::<(String, String)>::new());
    assert_eq!(doc.to_string(), "# a\n# B=2");

    // Removing the sole assignment from a trailing-newline document yields empty string
    // while keeping trailing_newline intact for subsequent additions.
    let mut sole = parse_document("SOLE=only\n");
    assert!(sole.remove("SOLE"));
    assert!(sole.is_empty());
    assert_eq!(sole.to_string(), "");
    sole.add_variable("NEXT", "two").expect("valid key");
    assert_eq!(sole.to_string(), "NEXT=two\n");
}

#[test]
fn unquoted_hash_is_literal_unless_preceded_by_whitespace() {
    let pairs = parse("A=p#ss\nURL=http://x/#f # trailing\n");
    assert_eq!(
        pairs,
        vec![
            ("A".to_owned(), "p#ss".to_owned()),
            ("URL".to_owned(), "http://x/#f".to_owned()),
        ]
    );
    let doc = parse_document("URL=http://x/#f # trailing\n");
    assert_eq!(
        doc.comments(),
        vec!["trailing".to_owned()],
        "only whitespace-preceded # starts a comment"
    );
}

#[test]
fn bom_is_ignored_for_the_first_key() {
    let doc = parse_document("\u{FEFF}A=1\n");
    assert_eq!(doc.keys(), vec!["A"]);
    assert_eq!(doc.get("A"), Some("1"));
    assert_eq!(
        parse("\u{FEFF}A=1\n"),
        vec![("A".to_owned(), "1".to_owned())]
    );
}

#[test]
fn invalid_keys_are_rejected_and_never_injected() {
    let mut doc = DotenvDocument::new();
    assert!(doc.add_variable("A\nEVIL", "1").is_err());
    assert!(doc.set("BAD KEY", "1").is_err());
    assert!(doc.add_exported_variable("", "1").is_err());
    assert!(doc.to_string().is_empty());

    let serialized = stringify_pairs(&[
        ("OK".to_owned(), "1".to_owned()),
        ("A\nEVIL".to_owned(), "2".to_owned()),
        ("BAD KEY".to_owned(), "3".to_owned()),
    ]);
    assert_eq!(serialized, "OK=1");
    assert!(!serialized.contains("EVIL"));
}

#[test]
fn spans_use_an_exclusive_end_column_and_rendering_normalizes_crlf() {
    let doc = parse_document("A=1\n");
    let node = doc.at(0).expect("assignment");
    match node {
        DotenvNode::Assignment { span, .. } => {
            assert_eq!(span.line, 1);
            assert_eq!(span.column, 1);
            assert_eq!(span.end_line, 1);
            assert_eq!(span.end_column, 4, "exclusive end for a 3-character line");
        }
        other => panic!("unexpected node: {other:?}"),
    }
    let crlf = parse_document("A=1\r\nB=2\r\n");
    assert_eq!(crlf.source(), "A=1\r\nB=2\r\n");
    assert_eq!(crlf.to_string(), "A=1\nB=2\n");
}

#[test]
fn backtick_values_round_trip_instead_of_becoming_raw_quotes() {
    let value = "`hello`";
    let serialized = stringify_pairs(&[("TOKEN".to_owned(), value.to_owned())]);
    assert!(
        !serialized.contains("=`"),
        "unquoted backticks would reparse as raw syntax: {serialized}"
    );
    let parsed = parse(&serialized);
    assert_eq!(parsed, vec![("TOKEN".to_owned(), value.to_owned())]);

    let mut doc = DotenvDocument::new();
    doc.set("TOKEN", value).expect("valid key");
    let rendered = doc.to_string();
    let again = parse_document(&rendered);
    assert_eq!(again.get("TOKEN"), Some(value));
}

#[test]
fn merge_estimate_covers_power_of_two_node_and_index_growth() {
    let mut src = DotenvDocument::new();
    for i in 0..40 {
        src.add_variable(&format!("K{i}"), "v").expect("valid key");
    }
    let mut dst = DotenvDocument::new();
    let estimate = dst.estimate_merge_bytes(&src);
    let final_len = 40usize;
    let proj_nodes = final_len.next_power_of_two().max(4);
    let proj_index = final_len.saturating_mul(2).next_power_of_two().max(7);
    let node_bytes = proj_nodes * std::mem::size_of::<DotenvNode>();
    let index_overhead = std::mem::size_of::<(String, Vec<usize>)>() * 8 / 7 + 1;
    let floor = node_bytes + proj_index * index_overhead;
    assert!(
        estimate >= floor,
        "estimate {estimate} is below realloc floor {floor}"
    );
    assert_eq!(
        dst.estimate_append_bytes("A", "b"),
        dst.estimate_set_bytes("A", "b")
    );
    dst.merge(&src);
    assert_eq!(dst.len(), 40);
    assert_eq!(dst.get("K0"), Some("v"));
    assert_eq!(dst.get("K39"), Some("v"));
    // A second merge of the same keys must not invent nodes.
    dst.merge(&src);
    assert_eq!(dst.len(), 40);
}
