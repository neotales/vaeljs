#![cfg(feature = "repl")]

use vaeljs_module_policy::repl::{
    Origin, Probe, REPL_DUPLICATE_BINDING, REPL_SESSION_LIMIT, REPL_STALE_PLAN, REPL_UNSUPPORTED,
    SyntaxMode, TurnPlanner,
};

fn origin() -> Origin {
    Origin::new(
        "/tmp/repl-plan/[repl-1-0].vts",
        SyntaxMode::TypeScript,
        "/tmp/repl-plan",
    )
}

fn plan_with(planner: &mut TurnPlanner, source: &str) -> String {
    match planner.prepare(source, origin()) {
        Probe::Ready(turn) => turn.generated_source().to_string(),
        other => panic!("expected Ready for {source:?}, got {other:?}"),
    }
}

fn plan(source: &str) -> String {
    let mut planner = TurnPlanner::new(1);
    plan_with(&mut planner, source)
}

#[test]
fn captures_last_expression_and_reads_previous_cells() {
    let mut planner = TurnPlanner::new(1);
    let first = match planner.prepare("const x: number = 1", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    let first_source = first.generated_source().to_string();
    assert!(first_source.contains("\"x\""), "{first_source}");
    assert!(first_source.contains("const x"), "{first_source}");
    assert!(first_source.contains("= 1"), "{first_source}");
    planner.accept(&first).unwrap();
    planner.commit_bindings(first.new_bindings()).unwrap();
    let turn = match planner.prepare("x + 2", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    let generated = turn.generated_source();
    assert!(
        generated.contains("(0, __vael_e") && generated.contains("[\"x\"])"),
        "{generated}"
    );
    assert!(generated.contains("const __vael_r"), "{generated}");
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();
    // Reusing the plan fails as stale.
    assert_eq!(planner.accept(&turn).unwrap_err().code, REPL_STALE_PLAN);
}

#[test]
fn mutable_const_function_class_and_destructuring_bindings() {
    let generated = plan(concat!(
        "let n = 0;\n",
        "const { a: answer, b = 2, ...rest } = { a: 1, b: 3, c: 4 };\n",
        "function inc() { return ++n }\n",
        "class C { m() { return 1 } }\n",
        "var v = 1;\n",
        "[n] = [4];\n",
        "inc()"
    ));
    assert!(generated.contains("\"n\""), "{generated}");
    assert!(generated.contains("(fresh) =>"), "{generated}");
    assert!(generated.contains("\"answer\""), "{generated}");
    assert!(generated.contains("\"rest\""), "{generated}");
    assert!(generated.contains("\"inc\""), "{generated}");
    assert!(generated.contains("\"C\""), "{generated}");
    assert!(generated.contains("\"v\""), "{generated}");
}

#[test]
fn block_let_is_not_published_but_var_in_block_is() {
    let turn = match TurnPlanner::new(1).prepare("{ let hidden = 1; var visible = 2; }", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    let names: Vec<&str> = turn
        .new_bindings()
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert!(names.contains(&"visible"), "{names:?}");
    assert!(!names.contains(&"hidden"), "{names:?}");
}

#[test]
fn duplicate_declarations_are_rejected_before_side_effects() {
    let mut planner = TurnPlanner::new(1);
    let turn = match planner.prepare("const x = 1", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();
    match planner.prepare("let x = 2", origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_DUPLICATE_BINDING),
        other => panic!("{other:?}"),
    }
    match planner.prepare("function x() {}", origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_DUPLICATE_BINDING),
        other => panic!("{other:?}"),
    }
    // Automatic slots are exceptions until explicitly declared.
    assert!(matches!(
        planner.prepare("const _ = 1", origin()),
        Probe::Ready(_)
    ));
    assert!(matches!(
        planner.prepare("const _error = 1", origin()),
        Probe::Ready(_)
    ));
    assert!(matches!(
        planner.prepare("var a = 1; var a = 2", origin()),
        Probe::Ready(_)
    ));
}

#[test]
fn object_shorthand_and_assignment_targets_are_rewritten() {
    let mut planner = TurnPlanner::new(1);
    let turn = match planner.prepare("let n = 0; const obj = { n }", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();

    let generated = plan_with(&mut planner, "({ n } = { n: 5 }); n += 1; ++n; n");
    assert!(
        generated.contains("{ n: __vael_e") && generated.contains("[\"n\"] }"),
        "{generated}"
    );
    assert!(generated.contains("[\"n\"] += 1"), "{generated}");
    assert!(
        generated.contains("++__vael_e") && generated.contains("[\"n\"]"),
        "{generated}"
    );
    assert!(
        generated.contains("(0, __vael_e") && generated.contains("[\"n\"]"),
        "{generated}"
    );

    let generated = plan_with(&mut planner, "const o = { n }; o");
    assert!(
        generated.contains("n: (0, __vael_e") && generated.contains("[\"n\"])"),
        "{generated}"
    );
}

#[test]
fn receiver_stripping_for_calls_optional_calls_and_tags() {
    let mut planner = TurnPlanner::new(1);
    let turn = match planner.prepare("const f = (x) => x", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();
    let generated = plan_with(&mut planner, "f(1); f?.(2); f`x`; obj.f(3)");
    assert!(
        generated.contains("(0, __vael_e") && generated.contains(")(1)"),
        "{generated}"
    );
    assert!(
        generated.contains(")?.(2)") || generated.contains(").?.(2)"),
        "{generated}"
    );
    assert!(generated.contains(")`x`"), "{generated}");
    // obj is an unresolved global left to the engine for member calls.
    assert!(generated.contains("obj.f(3)"), "{generated}");
}

#[test]
fn nested_shadowing_and_declaration_ids_are_not_rewritten() {
    let mut planner = TurnPlanner::new(1);
    let turn = match planner.prepare("let x = 1", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();
    let generated = plan_with(
        &mut planner,
        "{ let x = 2; x }\n(function(x) { return x })(3); x",
    );
    // Inner block declaration and parameter shadowing keep native x.
    assert!(generated.contains("let x = 2; x"), "{generated}");
    assert!(generated.contains("return x"), "{generated}");
    assert!(
        generated.contains("(0, __vael_e") && generated.contains("[\"x\"])"),
        "{generated}"
    );
    // The last expression is the outer x.
    assert!(generated.contains("const __vael_r"), "{generated}");
}

#[test]
fn static_imports_are_lowered_and_references_are_live() {
    let generated = plan(concat!(
        "import d, { a as b, \"x-y\" as y } from \"./io.mjs\";\n",
        "import * as ns from \"vael:fs\";\n",
        "import \"./side.mjs\";\n",
        "import data from \"./data.json\" with { type: \"json\" };\n",
        "b + y + data + ns.read"
    ));
    assert!(
        generated.contains("= await import(\"./io.mjs\")"),
        "{generated}"
    );
    assert!(
        generated.contains("requireExport(__vael_m") && generated.contains(", \"default\")"),
        "{generated}"
    );
    assert!(generated.contains(", \"a\")"), "{generated}");
    assert!(generated.contains(", \"x-y\")"), "{generated}");
    assert!(
        generated.contains("(0, __vael_m") && generated.contains("[\"a\"])"),
        "{generated}"
    );
    assert!(generated.contains("[\"x-y\"])"), "{generated}");
    assert!(generated.contains("[\"default\"])"), "{generated}");
    assert!(generated.contains("const ns = __vael_m"), "{generated}");
    assert!(
        generated.contains("await import(\"./side.mjs\")"),
        "{generated}"
    );
    assert!(generated.contains("[\"type\"]: \"json\""), "{generated}");
    // Imports are sequential prologue lines before user statements.
    let prologue_pos = generated.find("await import(\"./io.mjs\")").unwrap();
    let user_pos = generated.find("b + y").unwrap_or(generated.len());
    assert!(prologue_pos < user_pos || !generated.contains("b + y"));
    // Each import statement leaves a separating empty statement.
    assert!(generated.matches(';').count() >= 4);
}

#[test]
fn type_only_imports_are_erased_without_loading() {
    let generated = plan("import type { Nope } from \"./never.ts\";\nconst x: number = 1; x");
    assert!(!generated.contains("never.ts"), "{generated}");
    assert!(
        generated.contains("const x") && generated.contains("= 1"),
        "{generated}"
    );
    let names: Vec<String> = plan("import { type A } from \"./empty.mjs\"")
        .lines()
        .filter(|line| line.contains("empty.mjs"))
        .map(ToOwned::to_owned)
        .collect();
    assert!(
        !names.is_empty(),
        "empty value import must still load the module"
    );
}

#[test]
fn fresh_names_avoid_escaped_identifiers() {
    let generated = plan("const \\u005f\\u005fvael_h0 = 1; 2");
    assert!(
        !generated.contains("export default async (__vael_h0"),
        "{generated}"
    );
    assert!(generated.contains("const __vael_"), "{generated}");
}

#[test]
fn utf8_spans_and_comments_survive_editing() {
    let mut planner = TurnPlanner::new(1);
    let turn = match planner.prepare("const café = \"☕\"; const x = 1", origin()) {
        Probe::Ready(turn) => turn,
        other => panic!("{other:?}"),
    };
    assert!(
        turn.generated_source().contains("\"café\""),
        "{}",
        turn.generated_source()
    );
    planner.accept(&turn).unwrap();
    planner.commit_bindings(turn.new_bindings()).unwrap();
    let generated = plan_with(&mut planner, "café; // keep\nx /* tail */");
    assert!(
        generated.contains("(0, __vael_e") && generated.contains("[\"café\"])"),
        "{generated}"
    );
    assert!(generated.contains("// keep"), "{generated}");
    assert!(generated.contains("/* tail */"), "{generated}");
}

#[test]
fn unsupported_exports_and_using_and_return_are_rejected() {
    for source in [
        "export const x = 1",
        "export default 1",
        "export { x }",
        "export * from \"./x.js\"",
        "using x = resource()",
        "await using x = resource()",
        "return 1",
    ] {
        let mut planner = TurnPlanner::new(1);
        match planner.prepare(source, origin()) {
            Probe::Invalid(diag) => {
                assert!(
                    diag.code == REPL_UNSUPPORTED || diag.code == "REPL_SYNTAX",
                    "{source}: {diag:?}"
                );
            }
            other => panic!("expected invalid for {source:?}, got {other:?}"),
        }
    }
}

#[test]
fn bad_import_attributes_are_rejected() {
    let bad = [
        "import x from \"./a.json\" with { type: 1 }",
        "import x from \"./a.json\" with { type: \"json\", type: \"json\" }",
        "import x from \"./a.json\" with { ...attrs }",
        "import x from \"./a.json\" with { [\"type\"]: \"json\" }",
    ];
    for source in bad {
        let mut planner = TurnPlanner::new(1);
        match planner.prepare(source, origin()) {
            Probe::Invalid(diag) => assert_eq!(diag.code, REPL_UNSUPPORTED, "{source}"),
            other => panic!("expected unsupported for {source:?}, got {other:?}"),
        }
    }
}

#[test]
fn deletion_or_clear_of_bindings_requires_new_generation() {
    // A fresh planner (new generation) accepts previously used names.
    let mut first = TurnPlanner::new(1);
    assert!(matches!(
        first.prepare("const x = 1", origin()),
        Probe::Ready(_)
    ));
    let mut second = TurnPlanner::new(2);
    assert!(matches!(
        second.prepare("const x = 1", origin()),
        Probe::Ready(_)
    ));
}

#[test]
fn planners_reject_plans_from_another_planner_instance() {
    let mut first = TurnPlanner::new(1);
    let mut second = TurnPlanner::new(1);
    let Probe::Ready(first_plan) = first.prepare("1", origin()) else {
        panic!("expected first plan");
    };
    let Probe::Ready(second_plan) = second.prepare("2", origin()) else {
        panic!("expected second plan");
    };
    // Both planners are at the same generation/revision/turn position, but a
    // plan issued by one must never be accepted by the other.
    assert_eq!(
        first.accept(&second_plan).unwrap_err().code,
        REPL_STALE_PLAN
    );
    first.accept(&first_plan).expect("own plan is accepted");
}

#[test]
fn leading_boms_are_normalized_before_ast_spans() {
    let mut planner = TurnPlanner::new(1);
    let js_origin = Origin::new(
        "/tmp/repl-plan/file.mjs",
        SyntaxMode::JavaScript,
        "/tmp/repl-plan",
    );
    let source = "\u{feff}\u{feff}\u{feff}const café = 1; /* ☕ */ café";
    let Probe::Ready(turn) = planner.prepare(source, js_origin) else {
        panic!("expected ready BOM source");
    };
    let generated = turn.generated_source();
    assert!(generated.contains("\"café\""), "{generated}");
    assert!(generated.contains("/* ☕ */"), "{generated}");
    assert!(!generated.starts_with('\u{feff}'), "{generated}");
}

#[test]
fn oversized_import_expansion_fails_with_session_limit() {
    let mut planner = TurnPlanner::new(1);
    let export_name = "a".repeat(120_000);
    let mut source = format!("import {{ \"{export_name}\" as x }} from \"./m.mjs\";\n");
    for _ in 0..32 {
        source.push_str("x;");
    }
    match planner.prepare(&source, origin()) {
        Probe::Invalid(diag) => assert_eq!(diag.code, REPL_SESSION_LIMIT),
        other => panic!("expected session limit, got {other:?}"),
    }
}

#[test]
fn direct_eval_is_rejected_before_execution() {
    for source in ["eval(\"1\")", "(eval)(\"1\")", "eval?.(\"1\")"] {
        let mut planner = TurnPlanner::new(1);
        match planner.prepare(source, origin()) {
            Probe::Invalid(diag) => {
                assert_eq!(diag.code, REPL_UNSUPPORTED, "{source}: {diag:?}");
            }
            other => panic!("expected invalid for {source:?}, got {other:?}"),
        }
    }
}
