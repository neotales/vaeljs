//! Deterministic property and fuzz tests for Go templates and HTML5 contextual auto-escaping.

use serde_json::json;
use vaeljs_template_core::{CompiledTemplate, TemplateOptions, TemplateSet, escape_html, render};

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

const TEMPLATE_SEEDS: &[&str] = &[
    "<p>{{ .user }}</p>",
    "<a href=\"{{ .url }}\">{{ .label }}</a>",
    "<a href={{ .url }}>link</a>",
    "<div title='{{ .attr }}' data-x={{ .unquoted }}>{{ .body }}</div>",
    "<script>const x = {{ .val }}; const s = \"{{ .str }}\";</script>",
    "<style>.c { color: {{ .color }}; }</style>",
    "<!-- {{ .comment }} --><div>{{ .body }}</div>",
    "<button onclick=\"run('{{ .arg }}')\">go</button>",
    "{{if .ok}}<span>{{.user}}</span>{{else}}<em>guest</em>{{end}}",
    "{{range .items}}<li>{{.}}</li>{{end}}",
    "{{define \"p\"}}<b>{{.user}}</b>{{end}}{{template \"p\" .}}",
    "{{block \"b\" .}}<i>{{.user}}</i>{{end}}",
    "{{- /* comment */ -}}café🚀{{ .user }}",
];

const TOKENS: &[&str] = &[
    "{{",
    "}}",
    "{{-",
    "-}}",
    "/*",
    "*/",
    ".user",
    ".url",
    ".val",
    "| upper",
    "| safeHtml",
    "if ",
    "else",
    "range ",
    "with ",
    "define \"a\"",
    "template \"a\" .",
    "block \"b\" .",
    "end",
    "<script>",
    "</script>",
    "<style>",
    "</style>",
    "<!--",
    "-->",
    "href=\"",
    "href=",
    "onclick=\"",
    "'",
    "\"",
    "`",
    "&quot;",
    "café",
    "🚀",
    "\0",
];

fn mutate_template(rng: &mut SplitMix64, base: &str) -> String {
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
                let end = (start + 1 + rng.gen_range(10)).min(bytes.len());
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
fn fuzz_templates_and_html_scanner_no_panic() {
    let mut rng = SplitMix64::new(0x5445_4d50_4c5f_3038);
    let plain_opts = TemplateOptions::default();
    let html_opts = TemplateOptions {
        html_escape: true,
        ..TemplateOptions::default()
    };

    let data = json!({
        "user": "<script>alert(1)</script>\" onclick=\"x",
        "url": "javascript:alert(1)",
        "label": "<b>click</b>",
        "attr": "' onmouseover='alert(1)",
        "unquoted": "x onmouseover=alert(1)",
        "body": "hello café 🚀",
        "val": "</script><script>alert(1)</script>",
        "str": "\";alert(1);//",
        "color": "red; background:url(javascript:alert(1))",
        "comment": "--> <script>alert(1)</script>",
        "arg": "');alert(1);//",
        "ok": true,
        "items": ["<a>", "<b>"],
    });

    // Fail-closed contextual HTML5 auto-escaping invariants on structured templates.
    for &tmpl in TEMPLATE_SEEDS {
        let out = render(tmpl, &data, &html_opts).expect("seed template must render");
        assert!(
            !out.contains("<script>alert(1)</script>"),
            "HTML escape failed closed on template `{tmpl}` -> `{out}`"
        );
        assert!(
            !out.to_ascii_lowercase().contains("href=\"javascript:"),
            "URL attribute failed closed on template `{tmpl}` -> `{out}`"
        );
    }

    for i in 0..2_500 {
        let base = TEMPLATE_SEEDS[rng.gen_range(TEMPLATE_SEEDS.len())];
        let src = mutate_template(&mut rng, base);

        let _ = escape_html(&src);
        let opts = if i % 2 == 0 { &html_opts } else { &plain_opts };
        if let Ok(compiled) = CompiledTemplate::compile(&src, opts) {
            let _ = compiled.render(&data);
        }

        if i % 8 == 0 {
            let mut set = TemplateSet::new(opts.clone());
            if set.add("entry", &src).is_ok() {
                let _ = set.render("entry", &data);
            }
        }
    }
}
