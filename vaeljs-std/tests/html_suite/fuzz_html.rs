//! Deterministic property and fuzz tests for `vael:html` DOM parsing, querying, and mutation budgets.

use vaeljs_std::html::{HtmlError, HtmlStore, ParseOptions};

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        let upper_u64 = u64::try_from(upper).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % upper_u64).unwrap_or(0)
    }

    fn next_byte(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }
}

const HTML_SEEDS: &[&str] = &[
    "<!DOCTYPE html><html><head><title>Test</title><base href=\"/sub/\"></head><body><div id=\"app\" class=\"a b\" data-foo-bar=\"1\"><a href=\"rel.html\">link</a></div></body></html>",
    "<section class=\"card\"><p>hello</p><!-- comment --><svg><circle r=\"5\"/></svg></section>",
    "<div><span><b><i>deeply</i></b></span></div>",
    "<table><tr><td>cell</td></tr></table>",
    "<script>const x = '<div>';</script><style>.a > .b { color: red; }</style>",
    "<a href=\"https://example.com/?a=1&amp;b=2\" title='\"quoted\"'>🚀 café</a>",
    "<<<broken><tag attr=\"unterminated>",
];

const TOKENS: &[&str] = &[
    "<div>",
    "</div>",
    "<span>",
    "</span>",
    "<a href=\"x\">",
    "</a>",
    "<base href=\"/x/\">",
    "<script>",
    "</script>",
    "class=\"",
    "data-x=\"",
    "id=\"a\"",
    "<!--",
    "-->",
    "=",
    "\"",
    "'",
    "<",
    ">",
    "&quot;",
    "\0",
];

fn mutate_html(rng: &mut SplitMix64, base: &str) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !bytes.is_empty() => {
                let idx = rng.gen_range(bytes.len());
                bytes[idx] = rng.next_byte();
            }
            1 => {
                let idx = rng.gen_range(bytes.len() + 1);
                let tok = TOKENS[rng.gen_range(TOKENS.len())].as_bytes();
                bytes.splice(idx..idx, tok.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(12)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                for _ in 0..rng.gen_range(16) {
                    bytes.push(rng.next_byte());
                }
            }
        }
        if bytes.len() > 2048 {
            bytes.truncate(2048);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn fuzz_html_parser_and_mutation_budgets_no_panic() {
    let mut store = HtmlStore::new();

    // Verify attribute and classList mutation byte budgets fail closed.
    let doc = store
        .parse(
            "<div id=\"x\" class=\"a\"></div>",
            ParseOptions {
                base_url: None,
                max_bytes: Some(128),
                ..ParseOptions::default()
            },
        )
        .expect("parse");
    let el = store.get_element_by_id(doc, "x").unwrap().unwrap();
    let big_val = "v".repeat(200);
    assert!(matches!(
        store.set_attribute(doc, el, "data-big", &big_val),
        Err(HtmlError::TooLarge { .. })
    ));
    let big_tok = "t".repeat(200);
    assert!(matches!(
        store.class_list_add(doc, el, &[&big_tok]),
        Err(HtmlError::TooLarge { .. })
    ));
    assert!(matches!(
        store.class_list_replace(doc, el, "a", &big_tok),
        Err(HtmlError::TooLarge { .. })
    ));
    assert!(store.dispose(doc));

    let opts = ParseOptions {
        base_url: Some("https://example.com/root/index.html".to_owned()),
        max_bytes: Some(8192),
        ..ParseOptions::default()
    };
    let mut rng = SplitMix64::new(0x4854_4d4c_5f30_3501);
    for i in 0..2_500 {
        let base = HTML_SEEDS[rng.gen_range(HTML_SEEDS.len())];
        let html = mutate_html(&mut rng, base);

        let parsed = if i % 2 == 0 {
            store.parse(&html, opts.clone())
        } else {
            store.parse_fragment(&html, opts.clone())
        };
        if let Ok(doc_id) = parsed {
            let _ = store.title(doc_id);
            let _ = store.base_uri(doc_id);
            let _ = store.doc_outer_html(doc_id);
            if let Ok(nodes) = store.query_selector_all(doc_id, None, "a, div, p, span") {
                for node in nodes.into_iter().take(4) {
                    let _ = store.outer_html(doc_id, node);
                    let _ = store.inner_html(doc_id, node);
                    let _ = store.text_content(doc_id, node);
                    let _ = store.resolve_url(doc_id, node, None);
                    let _ = store.set_attribute(doc_id, node, "data-fuzz", "ok");
                    let _ = store.class_list_add(doc_id, node, &["fuzz"]);
                    let _ = store.class_list_replace(doc_id, node, "fuzz", "fuzzed");
                }
            }
            assert!(store.dispose(doc_id));
        }
    }
    assert!(store.is_empty());
}
