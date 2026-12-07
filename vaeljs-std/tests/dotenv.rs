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
    doc.set("NAME", "Updated");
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
    doc.add_variable("HOST", "localhost");
    doc.add_inline_comment("local host");
    doc.add_exported_variable("TOKEN", "a b # c");
    assert_eq!(
        doc.to_string(),
        "# generated\n\nHOST=localhost # local host\nexport TOKEN=\"a b # c\""
    );
    assert_eq!(
        doc.to_exports(),
        "# generated\n\nexport HOST=localhost # local host\nexport TOKEN=\"a b # c\""
    );

    let mut extra = DotenvDocument::new();
    extra.add_variable("HOST", "127.0.0.1");
    extra.add_variable("PORT", "3000");
    doc.merge(&extra);
    assert_eq!(doc.get("HOST"), Some("127.0.0.1"));
    assert_eq!(doc.get("PORT"), Some("3000"));

    let bad = parse_document("OK=1\nbroken line\n");
    let inv = bad.first_invalid().expect("first_invalid present");
    assert_eq!(inv.span.line, 2);
}

#[test]
fn remove_preserves_multiline_comments_and_trailing_newline_on_sole_assignment() {
    let mut doc = DotenvDocument::new();
    doc.add_comment("a\nB=2");
    doc.add_variable("A", "1");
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
    sole.add_variable("NEXT", "two");
    assert_eq!(sole.to_string(), "NEXT=two\n");
}
