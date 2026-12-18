use vaeljs_std::html::{
    DEFAULT_MAX_HTML_BYTES, HtmlError, HtmlErrorCode, HtmlStore, MAX_ALLOWED_HTML_BYTES,
    MAX_OPEN_DOCUMENTS, ParseOptions,
};

const VPACK_RELEASES_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>  vpack   Releases — vjs  </title>
    <base href="/packages/vpack/releases/" />
  </head>
  <body>
    <main id="releases-app" class="container theme-dark">
      <h1>vpack <span>releases</span></h1>
      <table id="release-table" data-pkg-name="vpack" data-release-channel="stable" data-build-1="ok">
        <thead>
          <tr><th>Version</th><th>Artifact</th><th>SHA-256</th></tr>
        </thead>
        <tbody>
          <tr class="release-row latest" data-version-tag="v0.4.2" data-is-prerelease="false">
            <td class="version">0.4.2 <span class="badge">latest</span></td>
            <td><a class="dl-link" href="v0.4.2/vpack-linux-x64.tar.zst">linux-x64</a></td>
            <td><code>abcdef0123456789</code></td>
          </tr>
          <tr class="release-row" data-version-tag="v0.4.1" data-is-prerelease="false">
            <td class="version">0.4.1 <span class="badge">archived</span></td>
            <td><a class="dl-link" href="https://cdn.example.com/vpack-0.4.1.tar.zst">linux-x64</a></td>
            <td><code>9876543210fedcba</code></td>
          </tr>
          <tr class="release-row prerelease" data-version-tag="v0.5.0-rc.1" data-is-prerelease="true">
            <td class="version">0.5.0-rc.1 <span class="badge">rc</span></td>
            <td><a class="dl-link" data-mirror-url="../mirrors/v0.5.0-rc.1.tar.zst">mirror-only</a></td>
            <td><code>1111222233334444</code></td>
          </tr>
        </tbody>
      </table>
    </main>
  </body>
</html>
"#;

#[test]
fn scrape_vpack_release_table_end_to_end() {
    let mut store = HtmlStore::new();
    let doc = store
        .parse(
            VPACK_RELEASES_HTML,
            ParseOptions {
                base_url: Some("https://registry.vaeljs.dev/index.html".to_owned()),
                max_bytes: None,
                ..ParseOptions::default()
            },
        )
        .unwrap();

    assert_eq!(store.len(), 1);
    assert!(!store.is_empty());

    // Document properties + HTML-standard baseURI resolution (<base href> over base_url).
    assert_eq!(store.title(doc).unwrap(), "vpack Releases — vjs");
    assert_eq!(
        store.base_uri(doc).unwrap().as_deref(),
        Some("https://registry.vaeljs.dev/packages/vpack/releases/")
    );
    assert!(store.head(doc).unwrap().is_some());
    assert!(store.body(doc).unwrap().is_some());
    let doc_el = store.document_element(doc).unwrap().unwrap();
    assert_eq!(store.tag_name(doc, doc_el).unwrap(), "HTML");
    assert_eq!(store.local_name(doc, doc_el).unwrap(), "html");
    assert_eq!(store.parent_element(doc, doc_el).unwrap(), None);

    // Query release rows inside the table.
    let table = store
        .get_element_by_id(doc, "release-table")
        .unwrap()
        .unwrap();
    let rows = store
        .query_selector_all(doc, Some(table), "tbody > tr.release-row")
        .unwrap();
    assert_eq!(rows.len(), 3);

    // Extract version, ownText vs textContent, and resolved download URLs.
    let first_version_td = store
        .query_selector(doc, Some(rows[0]), "td.version")
        .unwrap()
        .unwrap();
    assert_eq!(
        store.own_text(doc, first_version_td).unwrap().trim(),
        "0.4.2"
    );
    assert_eq!(
        store.text_content(doc, first_version_td).unwrap().trim(),
        "0.4.2 latest"
    );

    let link0 = store
        .query_selector(doc, Some(rows[0]), "a.dl-link")
        .unwrap()
        .unwrap();
    assert_eq!(
        store.resolve_url(doc, link0, None).unwrap().as_deref(),
        Some("https://registry.vaeljs.dev/packages/vpack/releases/v0.4.2/vpack-linux-x64.tar.zst")
    );

    let link1 = store
        .query_selector(doc, Some(rows[1]), "a.dl-link")
        .unwrap()
        .unwrap();
    assert_eq!(
        store.resolve_url(doc, link1, None).unwrap().as_deref(),
        Some("https://cdn.example.com/vpack-0.4.1.tar.zst")
    );

    // Custom attribute in resolve_url + missing default href returns None.
    let link2 = store
        .query_selector(doc, Some(rows[2]), "a.dl-link")
        .unwrap()
        .unwrap();
    assert_eq!(store.resolve_url(doc, link2, None).unwrap(), None);
    assert_eq!(
        store
            .resolve_url(doc, link2, Some("data-mirror-url"))
            .unwrap()
            .as_deref(),
        Some("https://registry.vaeljs.dev/packages/vpack/mirrors/v0.5.0-rc.1.tar.zst")
    );

    // closest() and matches().
    assert!(store.matches(doc, link0, "a.dl-link[href]").unwrap());
    assert!(!store.matches(doc, link0, "tr.latest").unwrap());
    assert_eq!(
        store.closest(doc, link0, "tr.release-row").unwrap(),
        Some(rows[0])
    );
    assert_eq!(store.closest(doc, link0, "a.dl-link").unwrap(), Some(link0));
    assert_eq!(store.closest(doc, link0, ".nonexistent").unwrap(), None);

    // dataset conversion (data-foo-bar <-> fooBar).
    let table_ds = store.dataset(doc, table).unwrap();
    assert_eq!(
        table_ds,
        vec![
            ("pkgName".to_owned(), "vpack".to_owned()),
            ("releaseChannel".to_owned(), "stable".to_owned()),
            ("build-1".to_owned(), "ok".to_owned()),
        ]
    );
    store
        .set_dataset(doc, table, "minVjsVersion", "0.0.0-alpha.8")
        .unwrap();
    assert_eq!(
        store
            .get_attribute(doc, table, "data-min-vjs-version")
            .unwrap()
            .as_deref(),
        Some("0.0.0-alpha.8")
    );
    store.remove_dataset(doc, table, "build-1").unwrap();
    assert!(!store.has_attribute(doc, table, "data-build-1").unwrap());
}

#[test]
fn traversal_attributes_and_class_list_operations() {
    let mut store = HtmlStore::new();
    let doc = store
        .parse(
            r#"<div id="root.box" class="alpha beta alpha" data-x="1">
                text before
                <span id="first">A</span>
                <!-- comment -->
                <em id="second" class="mid">B</em>
                <strong id="third">C</strong>
                text after
            </div>"#,
            ParseOptions::default(),
        )
        .unwrap();

    // getElementById handles special CSS characters like `.` safely.
    let root_box = store.get_element_by_id(doc, "root.box").unwrap().unwrap();
    assert_eq!(store.id(doc, root_box).unwrap(), "root.box");
    assert_eq!(store.get_element_by_id(doc, "").unwrap(), None);

    // Element traversal.
    let children = store.children(doc, root_box).unwrap();
    assert_eq!(children.len(), 3);
    assert_eq!(
        store.first_element_child(doc, root_box).unwrap(),
        Some(children[0])
    );
    assert_eq!(
        store.last_element_child(doc, root_box).unwrap(),
        Some(children[2])
    );
    assert_eq!(
        store.next_element_sibling(doc, children[0]).unwrap(),
        Some(children[1])
    );
    assert_eq!(
        store.previous_element_sibling(doc, children[2]).unwrap(),
        Some(children[1])
    );
    assert_eq!(
        store.previous_element_sibling(doc, children[0]).unwrap(),
        None
    );
    assert_eq!(store.next_element_sibling(doc, children[2]).unwrap(), None);
    assert_eq!(
        store.parent_element(doc, children[1]).unwrap(),
        Some(root_box)
    );

    // Tag and class queries.
    let all_elems = store
        .get_elements_by_tag_name(doc, Some(root_box), "*")
        .unwrap();
    assert_eq!(all_elems, children);
    let spans = store.get_elements_by_tag_name(doc, None, "SPAN").unwrap();
    assert_eq!(spans, vec![children[0]]);
    let betas = store
        .get_elements_by_class_name(doc, None, "beta alpha")
        .unwrap();
    assert_eq!(betas, vec![root_box]);
    assert!(
        store
            .get_elements_by_class_name(doc, None, "   ")
            .unwrap()
            .is_empty()
    );

    // classList ops.
    assert_eq!(
        store.class_list(doc, root_box).unwrap(),
        vec!["alpha", "beta"]
    );
    assert!(store.class_list_contains(doc, root_box, "alpha").unwrap());
    assert!(!store.class_list_contains(doc, root_box, "gamma").unwrap());

    store
        .class_list_add(doc, root_box, &["gamma", "alpha"])
        .unwrap();
    assert_eq!(
        store.class_list(doc, root_box).unwrap(),
        vec!["alpha", "beta", "gamma"]
    );
    assert!(
        store
            .class_list_replace(doc, root_box, "beta", "delta")
            .unwrap()
    );
    assert!(
        !store
            .class_list_replace(doc, root_box, "missing", "x")
            .unwrap()
    );
    assert_eq!(
        store.class_list(doc, root_box).unwrap(),
        vec!["alpha", "delta", "gamma"]
    );
    assert!(
        !store
            .class_list_toggle(doc, root_box, "alpha", None)
            .unwrap()
    );
    assert!(
        store
            .class_list_toggle(doc, root_box, "alpha", Some(true))
            .unwrap()
    );
    assert!(
        !store
            .class_list_toggle(doc, root_box, "alpha", Some(false))
            .unwrap()
    );
    store.class_list_remove(doc, root_box, &["gamma"]).unwrap();
    assert_eq!(store.class_name(doc, root_box).unwrap(), "delta");

    // Attributes (case-insensitive on HTML elements).
    store
        .set_attribute(doc, root_box, "DATA-Role", "panel")
        .unwrap();
    assert_eq!(
        store
            .get_attribute(doc, root_box, "data-role")
            .unwrap()
            .as_deref(),
        Some("panel")
    );
    assert!(store.has_attribute(doc, root_box, "DATA-ROLE").unwrap());
    assert_eq!(
        store.get_attribute_names(doc, root_box).unwrap(),
        vec!["id", "class", "data-x", "data-role"]
    );
    store.remove_attribute(doc, root_box, "DATA-X").unwrap();
    assert!(!store.has_attribute(doc, root_box, "data-x").unwrap());

    let bad_attr = store
        .set_attribute(doc, root_box, "bad name", "1")
        .unwrap_err();
    assert_eq!(bad_attr.code(), HtmlErrorCode::InvalidAttribute);
}

#[test]
fn dom_mutations_and_fragment_parsing() {
    let mut store = HtmlStore::new();
    let frag = store
        .parse_fragment(
            r#"<ul class="list"><li class="a">one</li><li class="b">two</li></ul>"#,
            ParseOptions::default(),
        )
        .unwrap();

    // Fragment metadata.
    assert_eq!(store.head(frag).unwrap(), None);
    assert_eq!(store.body(frag).unwrap(), None);
    assert_eq!(store.document_element(frag).unwrap(), None);
    assert_eq!(store.query_selector(frag, None, "html").unwrap(), None);

    let ul = store
        .query_selector(frag, None, "ul.list")
        .unwrap()
        .unwrap();
    assert_eq!(store.parent_element(frag, ul).unwrap(), None);
    assert_eq!(store.closest(frag, ul, "html").unwrap(), None);

    let li_a = store
        .query_selector(frag, Some(ul), "li.a")
        .unwrap()
        .unwrap();
    let li_b = store
        .query_selector(frag, Some(ul), "li.b")
        .unwrap()
        .unwrap();

    store
        .prepend(frag, ul, r#"<li class="zero">zero</li>"#)
        .unwrap();
    store
        .append(frag, ul, r#"<li class="c">three</li>"#)
        .unwrap();
    store
        .replace_with(frag, li_a, r#"<li class="a-new">ONE</li>"#)
        .unwrap();
    store.remove(frag, li_b).unwrap();

    assert_eq!(
        store.inner_html(frag, ul).unwrap(),
        r#"<li class="zero">zero</li><li class="a-new">ONE</li><li class="c">three</li>"#
    );
    assert_eq!(
        store.outer_html(frag, ul).unwrap(),
        r#"<ul class="list"><li class="zero">zero</li><li class="a-new">ONE</li><li class="c">three</li></ul>"#
    );
    assert_eq!(
        store.doc_outer_html(frag).unwrap(),
        r#"<ul class="list"><li class="zero">zero</li><li class="a-new">ONE</li><li class="c">three</li></ul>"#
    );
    assert_eq!(store.doc_text_content(frag).unwrap(), "zeroONEthree");

    // Replacing with empty string detaches the node cleanly.
    let li_c = store
        .query_selector(frag, Some(ul), "li.c")
        .unwrap()
        .unwrap();
    store.replace_with(frag, li_c, "").unwrap();
    assert_eq!(store.query_selector(frag, Some(ul), "li.c").unwrap(), None);
}

#[test]
fn resolve_url_and_base_uri_edge_cases() {
    let mut store = HtmlStore::new();

    // 1. No baseUrl, no <base> -> absolute URLs work, relative URLs return None.
    let d1 = store
        .parse(
            r#"<a id="abs" href="https://vaeljs.com/docs">docs</a><a id="rel" href="/guide">g</a>"#,
            ParseOptions::default(),
        )
        .unwrap();
    assert_eq!(store.base_uri(d1).unwrap(), None);
    let abs = store.get_element_by_id(d1, "abs").unwrap().unwrap();
    let rel = store.get_element_by_id(d1, "rel").unwrap().unwrap();
    assert_eq!(
        store.resolve_url(d1, abs, None).unwrap().as_deref(),
        Some("https://vaeljs.com/docs")
    );
    assert_eq!(store.resolve_url(d1, rel, None).unwrap(), None);

    // 2. Absolute <base href> overrides missing baseUrl.
    let d2 = store
        .parse(
            r#"<head><base href="https://cdn.vaeljs.com/assets/"></head><body><img id="i" src="logo.png"></body>"#,
            ParseOptions::default(),
        )
        .unwrap();
    assert_eq!(
        store.base_uri(d2).unwrap().as_deref(),
        Some("https://cdn.vaeljs.com/assets/")
    );
    let img = store.get_element_by_id(d2, "i").unwrap().unwrap();
    assert_eq!(
        store.resolve_url(d2, img, Some("src")).unwrap().as_deref(),
        Some("https://cdn.vaeljs.com/assets/logo.png")
    );

    // 3. Invalid baseUrl rejected at parse time.
    let err = store
        .parse(
            "<p>x</p>",
            ParseOptions {
                base_url: Some("not a valid url".to_owned()),
                max_bytes: None,
                ..ParseOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(err.code(), HtmlErrorCode::InvalidUrl);
}

#[test]
fn limits_invalid_selectors_malformed_html_and_disposal() {
    let mut store = HtmlStore::new();

    // Constants match documented bounds.
    assert_eq!(DEFAULT_MAX_HTML_BYTES, 16 * 1024 * 1024);
    assert_eq!(MAX_ALLOWED_HTML_BYTES, 64 * 1024 * 1024);
    assert_eq!(MAX_OPEN_DOCUMENTS, 4096);

    // maxBytes limits.
    let err_zero = store
        .parse(
            "<p>hi</p>",
            ParseOptions {
                base_url: None,
                max_bytes: Some(0),
                ..ParseOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(err_zero.code(), HtmlErrorCode::InvalidOption);

    let err_above_cap = store
        .parse(
            "<p>hi</p>",
            ParseOptions {
                base_url: None,
                max_bytes: Some(MAX_ALLOWED_HTML_BYTES + 1),
                ..ParseOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(err_above_cap.code(), HtmlErrorCode::InvalidOption);

    let err_too_large = store
        .parse(
            "<div>hello world</div>",
            ParseOptions {
                base_url: None,
                max_bytes: Some(10),
                ..ParseOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(err_too_large.code(), HtmlErrorCode::TooLarge);

    // Open document limit.
    let mut small_store = HtmlStore::with_max_documents(2);
    let a = small_store
        .parse("<p>1</p>", ParseOptions::default())
        .unwrap();
    let _b = small_store
        .parse("<p>2</p>", ParseOptions::default())
        .unwrap();
    let err_full = small_store
        .parse("<p>3</p>", ParseOptions::default())
        .unwrap_err();
    assert_eq!(err_full.code(), HtmlErrorCode::TooManyDocuments);
    assert!(small_store.dispose(a));
    assert!(!small_store.dispose(a)); // idempotent
    let _c = small_store
        .parse("<p>4</p>", ParseOptions::default())
        .unwrap();

    // Invalid CSS selectors never panic.
    let doc = store
        .parse(
            "<div class='ok'><span>hi</span></div>",
            ParseOptions::default(),
        )
        .unwrap();
    let div = store.query_selector(doc, None, "div.ok").unwrap().unwrap();
    for bad_sel in [
        "",
        "   ",
        "div[",
        "::unknown-pseudo",
        ">>>",
        "div:nth-child(bad)",
    ] {
        let e1 = store.query_selector(doc, None, bad_sel).unwrap_err();
        assert_eq!(e1.code(), HtmlErrorCode::InvalidSelector);
        let e2 = store.query_selector_all(doc, None, bad_sel).unwrap_err();
        assert_eq!(e2.code(), HtmlErrorCode::InvalidSelector);
        let e3 = store.closest(doc, div, bad_sel).unwrap_err();
        assert_eq!(e3.code(), HtmlErrorCode::InvalidSelector);
        let e4 = store.matches(doc, div, bad_sel).unwrap_err();
        assert_eq!(e4.code(), HtmlErrorCode::InvalidSelector);
    }

    // Deeply nested malformed HTML parses cleanly without panicking.
    let mut nested = String::new();
    for _ in 0..1024 {
        nested.push_str("<div><b><i>");
    }
    nested.push_str("deep-leaf");
    for _ in 0..500 {
        nested.push_str("</div>");
    }
    let deep_doc = store.parse(&nested, ParseOptions::default()).unwrap();
    assert!(
        store
            .doc_text_content(deep_doc)
            .unwrap()
            .contains("deep-leaf")
    );

    // Post-dispose errors return HtmlError::Disposed ("VAEL_HTML_DISPOSED").
    assert!(store.dispose(doc));
    assert!(store.is_disposed(doc));
    assert!(!store.dispose(doc));

    let err_disposed = store.title(doc).unwrap_err();
    assert_eq!(err_disposed, HtmlError::Disposed);
    assert_eq!(err_disposed.code(), HtmlErrorCode::Disposed);
    assert_eq!(err_disposed.code().as_str(), "VAEL_HTML_DISPOSED");

    assert_eq!(
        store.query_selector(doc, None, "div").unwrap_err().code(),
        HtmlErrorCode::Disposed
    );
    assert_eq!(
        store.text_content(doc, div).unwrap_err().code(),
        HtmlErrorCode::Disposed
    );
    assert_eq!(
        store.remove(doc, div).unwrap_err().code(),
        HtmlErrorCode::Disposed
    );
}

#[test]
fn svg_case_error_variants_and_mutation_byte_limits() {
    let mut store = HtmlStore::new();
    let doc = store
        .parse(
            r#"<head><base href="/rel/"><title>Doc</title></head><body><svg><foreignObject id="fo"><div id="inner">hi</div></foreignObject></svg></body>"#,
            ParseOptions {
                base_url: None,
                max_bytes: Some(256),
                            ..ParseOptions::default()
            },
        )
        .unwrap();

    // Relative <base href> without base_url cannot resolve.
    assert_eq!(store.base_uri(doc).unwrap(), None);
    assert!(
        store
            .doc_outer_html(doc)
            .unwrap()
            .contains("<foreignObject")
    );
    assert!(store.doc_text_content(doc).unwrap().contains("hi"));

    // SVG namespace preserves camelCase localName / tagName.
    let fo = store.get_element_by_id(doc, "fo").unwrap().unwrap();
    assert_eq!(store.local_name(doc, fo).unwrap(), "foreignObject");
    assert_eq!(store.tag_name(doc, fo).unwrap(), "foreignObject");

    // set_id & set_class_name helpers.
    let inner = store.get_element_by_id(doc, "inner").unwrap().unwrap();
    store.set_id(doc, inner, "updated").unwrap();
    store.set_class_name(doc, inner, "one two").unwrap();
    assert_eq!(store.id(doc, inner).unwrap(), "updated");
    assert_eq!(store.class_name(doc, inner).unwrap(), "one two");

    // Validation errors on classList and dataset.
    assert_eq!(
        store.class_list_add(doc, inner, &[""]).unwrap_err().code(),
        HtmlErrorCode::InvalidOption
    );
    assert_eq!(
        store
            .class_list_remove(doc, inner, &["bad token"])
            .unwrap_err()
            .code(),
        HtmlErrorCode::InvalidOption
    );
    assert_eq!(
        store
            .set_dataset(doc, inner, "bad-key", "1")
            .unwrap_err()
            .code(),
        HtmlErrorCode::InvalidAttribute
    );

    // Unknown doc_id and node_id errors.
    assert_eq!(
        store.title(999_999).unwrap_err().code(),
        HtmlErrorCode::InvalidDocument
    );
    assert_eq!(
        store.tag_name(doc, 999_999).unwrap_err().code(),
        HtmlErrorCode::InvalidNode
    );

    // Mutation byte-limit enforcement.
    let oversized = "x".repeat(300);
    assert_eq!(
        store.append(doc, inner, &oversized).unwrap_err().code(),
        HtmlErrorCode::TooLarge
    );
    assert_eq!(
        store.prepend(doc, inner, &oversized).unwrap_err().code(),
        HtmlErrorCode::TooLarge
    );
    assert_eq!(
        store
            .replace_with(doc, inner, &oversized)
            .unwrap_err()
            .code(),
        HtmlErrorCode::TooLarge
    );
}

#[test]
fn cumulative_mutation_budget_selector_preview_and_prefixed_svg_attrs() {
    let mut store = HtmlStore::new();

    // 1. Cumulative byte budget across repeated append / prepend / replace_with.
    let initial = "<div><p>seed</p></div>";
    let doc = store
        .parse(
            initial,
            ParseOptions {
                base_url: None,
                max_bytes: Some(100),
                ..ParseOptions::default()
            },
        )
        .unwrap();
    let div = store.query_selector(doc, None, "div").unwrap().unwrap();
    // Limit is 2 * 100 = 200 cumulative bytes; initial is 22 bytes, leaving 178 bytes.
    let chunk = "<span>01234567890123456789012345678901234567</span>"; // 51 bytes <= 100
    store.append(doc, div, chunk).unwrap(); // 73 bytes
    store.prepend(doc, div, chunk).unwrap(); // 124 bytes
    let first_span = store
        .query_selector(doc, Some(div), "span")
        .unwrap()
        .unwrap();
    store.replace_with(doc, first_span, chunk).unwrap(); // 175 bytes
    // Fourth 51-byte mutation would reach 226 > 200 -> rejected as TooLarge.
    let err_cum = store.append(doc, div, chunk).unwrap_err();
    assert_eq!(err_cum.code(), HtmlErrorCode::TooLarge);
    // Smaller mutation within remaining budget (25 bytes) still succeeds.
    store.append(doc, div, "<em>ok</em>").unwrap(); // 184 <= 200

    // 2. Oversized invalid selector preview truncation & human-readable reason.
    let long_selector = format!("{}{}", "div.é".repeat(45), "[");
    let sel_err = store.query_selector(doc, None, &long_selector).unwrap_err();
    assert_eq!(sel_err.code(), HtmlErrorCode::InvalidSelector);
    if let HtmlError::InvalidSelector { selector, reason } = sel_err {
        assert!(selector.ends_with("..."));
        assert_eq!(selector.chars().count(), 128 + 3);
        assert!(!reason.contains("ParseError"));
        assert!(!reason.contains("Custom("));
        assert!(!reason.contains("Basic("));
        assert!(!reason.is_empty());
    } else {
        panic!("expected HtmlError::InvalidSelector");
    }

    // 3. Foreign SVG/MathML prefixed attributes preserved in get_attribute_names.
    let svg_doc = store
        .parse(
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><use id="u" xlink:href="#icon" href="#fallback"/></svg>"##,
            ParseOptions::default(),
        )
        .unwrap();
    let use_el = store.get_element_by_id(svg_doc, "u").unwrap().unwrap();
    assert_eq!(
        store.get_attribute_names(svg_doc, use_el).unwrap(),
        vec!["id", "xlink:href", "href"]
    );
    assert_eq!(
        store
            .get_attribute(svg_doc, use_el, "xlink:href")
            .unwrap()
            .as_deref(),
        Some("#icon")
    );
    assert!(store.has_attribute(svg_doc, use_el, "xlink:href").unwrap());
    store
        .remove_attribute(svg_doc, use_el, "xlink:href")
        .unwrap();
    assert!(!store.has_attribute(svg_doc, use_el, "xlink:href").unwrap());
    assert_eq!(
        store.get_attribute_names(svg_doc, use_el).unwrap(),
        vec!["id", "href"]
    );

    // 4. Prefixed SVG attribute set_attribute: adding unprefixed `href` preserves
    //    `xlink:href`, and updating `xlink:href` updates in place without duplicates.
    let svg_set_doc = store
        .parse(
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><use xlink:href="#icon"></use></svg>"##,
            ParseOptions::default(),
        )
        .unwrap();
    let use2 = store
        .query_selector(svg_set_doc, None, "use")
        .unwrap()
        .unwrap();
    store
        .set_attribute(svg_set_doc, use2, "href", "#other")
        .unwrap();
    assert_eq!(
        store
            .get_attribute(svg_set_doc, use2, "xlink:href")
            .unwrap()
            .as_deref(),
        Some("#icon")
    );
    assert_eq!(
        store
            .get_attribute(svg_set_doc, use2, "href")
            .unwrap()
            .as_deref(),
        Some("#other")
    );
    assert_eq!(
        store.get_attribute_names(svg_set_doc, use2).unwrap(),
        vec!["xlink:href", "href"]
    );
    store
        .set_attribute(svg_set_doc, use2, "xlink:href", "#updated")
        .unwrap();
    assert_eq!(
        store
            .get_attribute(svg_set_doc, use2, "xlink:href")
            .unwrap()
            .as_deref(),
        Some("#updated")
    );
    assert_eq!(
        store
            .get_attribute(svg_set_doc, use2, "href")
            .unwrap()
            .as_deref(),
        Some("#other")
    );
    assert_eq!(
        store.get_attribute_names(svg_set_doc, use2).unwrap(),
        vec!["xlink:href", "href"]
    );
}

#[test]
fn audit_batch_2a_html_context_budget_and_safe_url() {
    let mut store = HtmlStore::new();
    let doc = store
        .parse(
            "<table id=\"t\"></table><svg id=\"s\"></svg><template id=\"tpl\"><p>x</p></template><a id=\"js\" href=\"javascript:alert(1)\"></a><a id=\"ok\" href=\"https://example.com/a\"></a><div id=\"c\" class=\"a b a\"></div>",
            ParseOptions::default(),
        )
        .unwrap();

    let table = store.get_element_by_id(doc, "t").unwrap().unwrap();
    store.append(doc, table, "<tr><td>cell</td></tr>").unwrap();
    let html = store.outer_html(doc, table).unwrap();
    assert!(
        html.contains("<tr>") && html.contains("<td>"),
        "table append must keep row markup, got {html}"
    );
    assert!(!html.contains("data-vael-html-sentinel"));

    let svg = store.get_element_by_id(doc, "s").unwrap().unwrap();
    store.append(doc, svg, "<circle r=\"5\"/>").unwrap();
    let svg_html = store.outer_html(doc, svg).unwrap();
    assert!(
        svg_html.to_ascii_lowercase().contains("circle"),
        "svg append must keep circle, got {svg_html}"
    );

    let tpl = store.get_element_by_id(doc, "tpl").unwrap().unwrap();
    let inner = store.inner_html(doc, tpl).unwrap();
    assert!(
        inner.contains("<p>"),
        "template innerHTML must include contents, got {inner}"
    );

    let js = store.get_element_by_id(doc, "js").unwrap().unwrap();
    assert!(store.resolve_url(doc, js, None).unwrap().is_some());
    assert!(store.resolve_safe_url(doc, js, None).unwrap().is_none());
    let ok = store.get_element_by_id(doc, "ok").unwrap().unwrap();
    assert!(
        store
            .resolve_safe_url(doc, ok, None)
            .unwrap()
            .unwrap()
            .starts_with("https://")
    );

    let div = store.get_element_by_id(doc, "c").unwrap().unwrap();
    assert_eq!(store.class_list(doc, div).unwrap(), vec!["a", "b"]);

    let text = store
        .parse("<p id=\"p\"></p>", ParseOptions::default())
        .unwrap();
    let p = store.get_element_by_id(text, "p").unwrap().unwrap();
    store.append_text(text, p, "<b>safe</b>").unwrap();
    let rendered = store.inner_html(text, p).unwrap();
    assert!(
        rendered.contains("&lt;b&gt;"),
        "append_text must not parse markup, got {rendered}"
    );

    let too_deep = format!("<div>{}</div>", "<div>".repeat(8) + &"</div>".repeat(8));
    let err = store
        .parse(
            &too_deep,
            ParseOptions {
                max_depth: Some(2),
                ..ParseOptions::default()
            },
        )
        .unwrap_err();
    assert!(matches!(err, HtmlError::TooLarge { .. }), "{err:?}");
}

#[test]
fn detached_append_rejects_depth_without_mutating() {
    let mut store = HtmlStore::new();
    let doc = store
        .parse(
            "<div id=\"host\"><span id=\"inner\">x</span></div>",
            ParseOptions {
                max_depth: Some(6),
                ..ParseOptions::default()
            },
        )
        .unwrap();
    let inner = store.get_element_by_id(doc, "inner").unwrap().unwrap();
    let before = store.outer_html(doc, inner).unwrap();
    store.remove(doc, inner).unwrap();
    let doc_before = store.doc_outer_html(doc).unwrap();
    let deep = format!("<div>{}</div>", "<div>".repeat(6) + &"</div>".repeat(6));
    let err = store.append(doc, inner, &deep).unwrap_err();
    assert!(matches!(err, HtmlError::TooLarge { .. }), "{err:?}");
    assert_eq!(err.code().as_str(), "VAEL_HTML_TOO_LARGE");
    assert_eq!(store.outer_html(doc, inner).unwrap(), before);
    assert_eq!(store.doc_outer_html(doc).unwrap(), doc_before);
    let err = store.prepend(doc, inner, &deep).unwrap_err();
    assert!(matches!(err, HtmlError::TooLarge { .. }), "{err:?}");
    assert_eq!(err.code().as_str(), "VAEL_HTML_TOO_LARGE");
    assert_eq!(store.outer_html(doc, inner).unwrap(), before);
    store.append(doc, inner, "<b>ok</b>").unwrap();
    assert!(
        store.outer_html(doc, inner).unwrap().contains("<b>"),
        "a depth that still fits must mutate the detached node"
    );
}
