//! Public shell option/help contract tests for the native REPL module.

use std::ffi::OsString;
use std::path::PathBuf;

use vaeljs_std::repl::{
    HelpCapabilities, HistoryChoice, RunOptions, ShellFlags, consume_shell_option, shell_help,
};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn shell_options_parse_attached_separate_and_idempotent_forms() {
    let mut flags = ShellFlags::default();
    let list = args(&["--no-color", "--no-color", "--no-history", "--no-history"]);
    assert_eq!(consume_shell_option(&list, 0, &mut flags), Ok(Some(1)));
    assert_eq!(consume_shell_option(&list, 1, &mut flags), Ok(Some(1)));
    assert_eq!(consume_shell_option(&list, 2, &mut flags), Ok(Some(1)));
    assert_eq!(consume_shell_option(&list, 3, &mut flags), Ok(Some(1)));
    assert!(flags.no_color);
    assert!(flags.no_history);
    assert_eq!(
        consume_shell_option(&args(&["--help"]), 0, &mut flags),
        Ok(None)
    );

    let mut flags = ShellFlags::default();
    let list = args(&["--history-file=/tmp/example.hist"]);
    assert_eq!(consume_shell_option(&list, 0, &mut flags), Ok(Some(1)));
    assert_eq!(flags.history_file, Some(PathBuf::from("/tmp/example.hist")));
    let duplicate = args(&["--history-file", "other.hist"]);
    assert!(consume_shell_option(&duplicate, 0, &mut flags).is_err());
    let conflict = args(&["--no-history"]);
    assert!(consume_shell_option(&conflict, 0, &mut flags).is_err());
    let empty = args(&["--history-file="]);
    let mut fresh = ShellFlags::default();
    assert!(consume_shell_option(&empty, 0, &mut fresh).is_err());
    let switch = args(&["--history-file", "--no-color"]);
    assert!(consume_shell_option(&switch, 0, &mut fresh).is_err());
    let value_switch = args(&["--no-color=1"]);
    assert!(consume_shell_option(&value_switch, 0, &mut fresh).is_err());
}

#[test]
fn help_text_lists_only_available_capabilities_and_contracts() {
    let full = shell_help(
        "vjs",
        HelpCapabilities {
            remote: true,
            npm: true,
            native_addons: true,
        },
    );
    for expected in [
        "--history-file <path>",
        "--no-history",
        "--no-color",
        "--allow-remote",
        "--no-npm",
        "--allow-native",
        "--no-node-compat",
        "Ctrl+C",
        "Ctrl+D",
        "VAEL_REPL_HISTORY",
        "plaintext",
        "source transcript",
    ] {
        assert!(full.contains(expected), "missing {expected:?}: {full}");
    }
    let minimal = shell_help(
        "vjs-lite",
        HelpCapabilities {
            remote: false,
            npm: false,
            native_addons: false,
        },
    );
    assert!(!minimal.contains("--allow-remote"), "{minimal}");
    assert!(!minimal.contains("--no-npm"), "{minimal}");
    assert!(!minimal.contains("--allow-native"), "{minimal}");
    assert!(minimal.contains("vjs-lite repl [options]"), "{minimal}");
}

#[test]
fn run_options_builder_keeps_history_and_color_preferences() {
    let options = RunOptions::new(
        "vjs",
        PathBuf::from("/work"),
        vec!["vjs".into(), "[repl]".into()],
    )
    .with_no_color(true)
    .with_history_file("custom.hist");
    assert!(options.no_color);
    assert_eq!(
        options.history,
        HistoryChoice::Explicit(PathBuf::from("custom.hist"))
    );
    assert_eq!(options.argv, vec!["vjs".to_string(), "[repl]".to_string()]);
    let disabled = options.clone().with_no_history();
    assert_eq!(disabled.history, HistoryChoice::Disabled);
    assert_eq!(options.prog_name, "vjs");
    assert_eq!(options.cwd, PathBuf::from("/work"));
}
