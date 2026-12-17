#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_std::html::{HtmlStore, ParseOptions};

fuzz_target!(|data: &[u8]| {
    let Ok(html) = std::str::from_utf8(data) else {
        return;
    };

    let mut store = HtmlStore::with_max_documents(8);
    let opts = ParseOptions {
        base_url: Some("https://example.com/root/index.html".to_owned()),
        max_bytes: Some(64 * 1024),
        ..ParseOptions::default()
    };

    for is_fragment in [false, true] {
        let parsed = if is_fragment {
            store.parse_fragment(html, opts.clone())
        } else {
            store.parse(html, opts.clone())
        };
        if let Ok(doc) = parsed {
            let _ = store.title(doc);
            let _ = store.base_uri(doc);
            let _ = store.doc_outer_html(doc);
            if let Ok(nodes) = store.query_selector_all(doc, None, "a, div, p") {
                for node in nodes.into_iter().take(4) {
                    let _ = store.outer_html(doc, node);
                    let _ = store.resolve_url(doc, node, None);
                    let _ = store.set_attribute(doc, node, "data-fuzz", "1");
                    let _ = store.class_list_add(doc, node, &["fuzz"]);
                    let _ = store.class_list_replace(doc, node, "fuzz", "next");
                }
            }
            let _ = store.dispose(doc);
        }
    }
});
