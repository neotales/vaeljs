#![cfg(feature = "repl")]

use vaeljs_module_policy::repl::{
    JoinMode, Origin, Probe, REPL_MAX_SOURCE_BYTES, REPL_SESSION_LIMIT, SyntaxMode, TurnPlanner,
};

fn origin() -> Origin {
    Origin::new(
        "/tmp/repl-probe/[repl-1-0].vts",
        SyntaxMode::TypeScript,
        "/tmp/repl-probe",
    )
}

fn probe(source: &str) -> Probe {
    let mut planner = TurnPlanner::new(1);
    planner.prepare(source, origin())
}

fn assert_more(source: &str) {
    match probe(source) {
        Probe::More(_) => {}
        other => panic!("expected More for {source:?}, got {other:?}"),
    }
}

fn assert_invalid(source: &str) {
    match probe(source) {
        Probe::Invalid(diag) => assert_ne!(diag.code, ""),
        other => panic!("expected Invalid for {source:?}, got {other:?}"),
    }
}

fn assert_ready(source: &str) -> String {
    match probe(source) {
        Probe::Ready(turn) => turn.generated_source().to_string(),
        other => panic!("expected Ready for {source:?}, got {other:?}"),
    }
}

#[test]
fn empty_and_comment_only_inputs_are_empty() {
    for source in ["", "   \n\t", "// comment\n", "/* block */\n/* two */"] {
        assert!(matches!(probe(source), Probe::Empty), "{source:?}");
    }
}

#[test]
fn incomplete_constructs_continue() {
    let cases = [
        "{",
        "function f() {",
        "if (x) {",
        "foo(",
        "const arr = [1, 2",
        "/* unterminated",
        "\"unterminated",
        "'unterminated",
        "`unterminated",
        "`a ${1 + 2",
        "const f = (x) =>",
        "1 +",
        "foo.",
        "foo?.",
        "await",
        "const x: number",
        "const x: number =",
        "const x",
        "import",
        "import { a } from",
        "import { a",
        "function f(a =",
        "1 + // trailing comment",
        "function f()",
        "const o = { a: 1,",
    ];
    for source in cases {
        assert_more(source);
    }
}

#[test]
fn escaped_and_lexical_string_continuations_use_the_right_join_mode() {
    match probe("\"abc") {
        Probe::More(cont) => assert_eq!(cont.join, JoinMode::WithoutNewline),
        other => panic!("{other:?}"),
    }
    match probe("'abc\\") {
        Probe::More(cont) => assert_eq!(cont.join, JoinMode::WithNewline),
        other => panic!("{other:?}"),
    }
    // A physical newline inside a pasted quote is invalid.
    assert_invalid("\"ab\ncd");
}

#[test]
fn complete_syntax_wins_over_suffix_heuristics() {
    for source in [
        "1 + 2",
        "i++",
        "1.",
        "`hello`",
        "const r = /[{}]/;",
        "const r = /[}]/g;",
        "a / b",
        "let a = 1\nlet b = 2",
        "\u{feff}1 + 2",
        "const x = 1; // trailing",
        "({ a: 1 }).a",
    ] {
        let generated = assert_ready(source);
        assert!(generated.contains("export default async"), "{source}");
    }
}

#[test]
fn object_and_block_disambiguation() {
    for source in [
        "{}",
        "{ a: 1 }",
        "{ a: 1, b: 2 };",
        "{ a: 1 } satisfies unknown",
    ] {
        let generated = assert_ready(source);
        assert!(
            generated.contains("const __vael_r") || generated.contains("const "),
            "{source}"
        );
        // The object interpretation wraps the expression in parentheses.
        assert!(generated.contains("({"), "{source}: {generated}");
    }
    // A block with statements is not mistaken for an object literal.
    let block = assert_ready("{ let a = 1; }");
    assert!(block.contains("let a = 1"), "{block}");
    let block_label = assert_ready("{ a: 1; }");
    assert!(block_label.contains("a: 1"), "{block_label}");
    // Unfinished object-shaped input continues.
    assert_more("{ a: 1,");
}

#[test]
fn negative_controls_are_immediately_invalid() {
    for source in [
        "const = {",
        "const x = ;",
        "let x = ;",
        "1 + )",
        "([)]",
        "throw\n1",
        "\"\\xZ\"",
        "/unterminated",
        "enum Color { Red }",
        "this is not js ((",
        "const x;",
    ] {
        assert_invalid(source);
    }
}

#[test]
fn javascript_mode_skips_type_erasure() {
    let mut planner = TurnPlanner::new(1);
    let js_origin = Origin::new(
        "/tmp/repl-probe/file.js",
        SyntaxMode::JavaScript,
        "/tmp/repl-probe",
    );
    assert!(matches!(
        planner.prepare("const x: number = 1", js_origin.clone()),
        Probe::Invalid(_)
    ));
    assert!(matches!(
        planner.prepare("await 1", js_origin),
        Probe::Ready(_)
    ));
}

#[test]
fn input_budgets_are_checked_before_parsing() {
    let mut planner = TurnPlanner::new(1);
    let exact = " ".repeat(REPL_MAX_SOURCE_BYTES);
    assert!(matches!(planner.prepare(&exact, origin()), Probe::Empty));
    let over = " ".repeat(REPL_MAX_SOURCE_BYTES + 1);
    match planner.prepare(&over, origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_SESSION_LIMIT),
        other => panic!("{other:?}"),
    }
    let too_many_lines = "\n".repeat(4095);
    assert!(matches!(
        planner.prepare(&too_many_lines, origin()),
        Probe::Empty
    ));
    let too_many_lines_over = "\n".repeat(4096);
    match planner.prepare(&too_many_lines_over, origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_SESSION_LIMIT),
        other => panic!("{other:?}"),
    }
    let deep = format!("{}1{}", "(".repeat(100), ")".repeat(100));
    assert!(matches!(planner.prepare(&deep, origin()), Probe::Ready(_)));
    let too_deep = format!("{}1{}", "(".repeat(300), ")".repeat(300));
    match planner.prepare(&too_deep, origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_SESSION_LIMIT),
        other => panic!("{other:?}"),
    }
}

#[test]
fn type_only_input_and_erased_imports_are_ready() {
    let generated = assert_ready("interface Box { value: number }");
    assert!(generated.contains("const __vael_r") || generated.contains("= void 0"));
    let generated = assert_ready("import type { Nope } from \"./does-not-exist.ts\"");
    assert!(!generated.contains("does-not-exist"), "{generated}");
}

#[test]
fn budgets_include_declaration_limit() {
    let mut source = String::new();
    for index in 0..1025 {
        source.push_str(&format!("const v{index} = {index};\n"));
    }
    match probe(&source) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_SESSION_LIMIT),
        other => panic!("expected limit error, got {other:?}"),
    }
}

#[test]
fn incomplete_diagnostic_reports_incomplete_code() {
    let origin = origin();
    let cont = match probe("{") {
        Probe::More(cont) => cont,
        other => panic!("{other:?}"),
    };
    let diag = vaeljs_module_policy::repl::probe::incomplete_diagnostic(&origin, &cont);
    assert_eq!(diag.code, vaeljs_module_policy::repl::REPL_INCOMPLETE);
}

#[test]
fn repeated_leading_boms_are_stripped_in_js_mode() {
    let mut planner = TurnPlanner::new(1);
    let js_origin = Origin::new(
        "/tmp/repl-probe/file.js",
        SyntaxMode::JavaScript,
        "/tmp/repl-probe",
    );
    let source = "\u{feff}\u{feff}const x = 1; x";
    match planner.prepare(source, js_origin) {
        Probe::Ready(turn) => {
            assert!(turn.generated_source().contains("const x = 1"));
            assert!(!turn.generated_source().contains('\u{feff}'));
        }
        other => panic!("expected ready, got {other:?}"),
    }
}
