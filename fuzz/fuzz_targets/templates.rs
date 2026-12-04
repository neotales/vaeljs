#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::json;
use vaeljs_std::template::{CompiledTemplate, TemplateOptions, TemplateSet, escape_html};

fuzz_target!(|data: &[u8]| {
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };

    let _ = escape_html(src);
    let payload = json!({
        "user": "<script>alert(1)</script>",
        "url": "javascript:alert(1)",
    });

    for html_escape in [false, true] {
        let opts = TemplateOptions {
            html_escape,
            ..TemplateOptions::default()
        };
        if let Ok(compiled) = CompiledTemplate::compile(src, &opts) {
            let _ = compiled.render(&payload);
        }
        let mut set = TemplateSet::new(opts);
        if set.add("entry", src).is_ok() {
            let _ = set.render("entry", &payload);
        }
    }
});
