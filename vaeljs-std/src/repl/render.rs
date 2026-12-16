//! Sanitized single-row rendering for the interactive line editor.

use unicode_width::UnicodeWidthStr;

use super::editor::{EditMode, Editor};

/// Terminal columns fallback when dimensions are unavailable.
pub(crate) const DEFAULT_COLUMNS: usize = 80;
/// Maximum accepted terminal columns.
pub(crate) const MAX_COLUMNS: usize = 1024;

/// Clamps a terminal width into the supported range.
pub(crate) fn clamp_columns(columns: usize) -> usize {
    if columns == 0 {
        DEFAULT_COLUMNS
    } else {
        columns.clamp(1, MAX_COLUMNS)
    }
}

/// Environment inputs that veto shell styling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ColorEnv {
    /// True when `NO_COLOR` is present, even if empty.
    pub(crate) no_color_var: bool,
    /// True when `TERM=dumb`.
    pub(crate) term_dumb: bool,
    /// True when `FORCE_COLOR` is `0` or `false`.
    pub(crate) force_color_off: bool,
}

impl ColorEnv {
    /// Reads the process environment once.
    pub(crate) fn from_process() -> Self {
        let no_color_var = std::env::var_os("NO_COLOR").is_some();
        let term_dumb = std::env::var_os("TERM").is_some_and(|value| value == "dumb");
        let force_color_off = std::env::var_os("FORCE_COLOR")
            .is_some_and(|value| value == "0" || value.eq_ignore_ascii_case("false"));
        Self {
            no_color_var,
            term_dumb,
            force_color_off,
        }
    }
}

/// Returns whether shell styling is allowed for a destination.
pub(crate) fn style_enabled(
    flags_no_color: bool,
    full_mode: bool,
    ui_is_tty: bool,
    env: &ColorEnv,
) -> bool {
    full_mode
        && ui_is_tty
        && !flags_no_color
        && !env.no_color_var
        && !env.term_dumb
        && !env.force_color_off
}

/// Removes the allowlisted SGR wrappers the engine helper may add.
pub(crate) fn strip_allowlisted_sgr(text: &str) -> String {
    const CODES: [&str; 5] = ["\x1b[32m", "\x1b[33m", "\x1b[35m", "\x1b[90m", "\x1b[39m"];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('\x1b') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        if let Some(code) = CODES.iter().find(|code| tail.starts_with(**code)) {
            rest = &tail[code.len()..];
        } else {
            out.push('\x1b');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Escapes control, C1, and bidirectional characters in untrusted terminal
/// diagnostic fields and bounds their length.
#[must_use]
pub fn sanitize_terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(4096) + 16);
    for (count, ch) in text.chars().enumerate() {
        if count >= 4096 {
            out.push_str("...[truncated]");
            break;
        }
        let code = ch as u32;
        if ch == '\n' {
            out.push_str("\\n");
        } else if ch == '\r' {
            out.push_str("\\r");
        } else if ch == '\t' {
            out.push_str("\\t");
        } else if code < 0x20 || code == 0x7f {
            out.push_str(&format!("\\x{code:02x}"));
        } else if (0x80..=0x9f).contains(&code) || is_bidi_control(ch) {
            out.push_str(&format!("\\u{{{code:04x}}}"));
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

struct Piece {
    text: String,
    width: usize,
    start_cell: usize,
    byte_start: usize,
}

/// Renders a single sanitized display cell stream plus cursor cell.
pub(crate) fn render_line(
    editor: &Editor,
    columns: usize,
    prompt_styled: &str,
    prompt_plain: &str,
) -> (String, usize) {
    let columns = clamp_columns(columns);
    let (line_start, line_end) = active_line_range(editor);
    let line = &editor.text[line_start..line_end];
    let cursor_bytes = editor.cursor.saturating_sub(line_start);

    let mut pieces = Vec::new();
    let mut cell = 0usize;
    for (offset, grapheme) in
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(line, true)
    {
        let mut rendered = String::new();
        if grapheme == "\t" {
            let spaces = 4 - (cell % 4);
            for _ in 0..spaces {
                rendered.push(' ');
            }
        } else {
            for ch in grapheme.chars() {
                let code = ch as u32;
                if ch == '\n' || ch == '\r' {
                    rendered.push(' ');
                } else if (code < 0x20) || code == 0x7f {
                    rendered.push_str(&format!("\\x{code:02x}"));
                } else if (0x80..=0x9f).contains(&code) || is_bidi_control(ch) {
                    rendered.push_str(&format!("\\u{{{code:04x}}}"));
                } else {
                    rendered.push(ch);
                }
            }
        }
        let width = UnicodeWidthStr::width(rendered.as_str());
        pieces.push(Piece {
            text: rendered,
            width,
            start_cell: cell,
            byte_start: offset,
        });
        cell += width;
    }
    let total_cells = cell;
    let cursor_cells = pieces
        .iter()
        .filter(|piece| piece.byte_start < cursor_bytes && piece.byte_start < line.len())
        .map(|piece| piece.width)
        .sum::<usize>();

    let prompt_width = UnicodeWidthStr::width(prompt_plain);
    // Reserve the final cell so writing the row cannot cause implicit wrap.
    let available = columns.saturating_sub(1);
    if available == 0 {
        return (String::new(), 0);
    }

    if prompt_width + total_cells <= available {
        let mut out = String::new();
        out.push_str(prompt_styled);
        for piece in &pieces {
            out.push_str(&piece.text);
        }
        return (out, prompt_width + cursor_cells);
    }

    let text_available = available.saturating_sub(prompt_width);
    if text_available <= 2 {
        // Very narrow screens omit decorations and clip to the visible cells.
        return clip_plain(prompt_plain, available);
    }
    let body_available = text_available.saturating_sub(2).max(1);
    let max_start = total_cells.saturating_sub(body_available);
    let mut start_cell = if cursor_cells >= body_available {
        cursor_cells + 1 - body_available
    } else {
        0
    };
    start_cell = start_cell.min(max_start);
    let end_cell = start_cell + body_available;
    let left_marker = start_cell > 0;
    let right_marker = end_cell < total_cells;

    let mut out = String::new();
    out.push_str(prompt_styled);
    if left_marker {
        out.push('<');
    }
    for piece in &pieces {
        if piece.width == 0 {
            if piece.start_cell >= start_cell && piece.start_cell < end_cell {
                out.push_str(&piece.text);
            }
            continue;
        }
        if piece.start_cell >= start_cell && piece.start_cell + piece.width <= end_cell {
            out.push_str(&piece.text);
        }
    }
    if right_marker {
        out.push('>');
    }
    let cursor_column = if left_marker { 1 } else { 0 }
        + prompt_width
        + cursor_cells.saturating_sub(start_cell).min(body_available);
    (out, cursor_column.min(columns.saturating_sub(1)))
}

fn clip_plain(text: &str, max_cells: usize) -> (String, usize) {
    let mut out = String::new();
    let mut width = 0usize;
    for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(text, true) {
        let cells = UnicodeWidthStr::width(grapheme);
        if width + cells > max_cells {
            break;
        }
        out.push_str(grapheme);
        width += cells;
    }
    (out, width)
}

fn active_line_range(editor: &Editor) -> (usize, usize) {
    let text = &editor.text;
    let start = text[..editor.cursor]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = text[editor.cursor..]
        .find('\n')
        .map_or(text.len(), |offset| editor.cursor + offset);
    (start, end)
}

/// Builds the styled and plain prompt for the editor mode.
pub(crate) fn build_prompt(
    editor: &Editor,
    style_open: &str,
    style_close: &str,
    styled: bool,
) -> (String, String) {
    let base = match editor.mode {
        EditMode::Normal => "> ".to_string(),
        EditMode::Continuation => "... ".to_string(),
        EditMode::Editor => "edit> ".to_string(),
        EditMode::Search => {
            let query = editor
                .search
                .as_ref()
                .map_or("", |search| search.query.as_str());
            format!("(reverse-i-search)'{query}': ")
        }
    };
    let line_number = editor.previous_line_number();
    let plain = if editor.mode == EditMode::Editor && editor.text.contains('\n') {
        format!("[{line_number}] {base}")
    } else {
        base
    };
    if styled && style_open != "\x1b[90m" {
        let runnable = if matches!(editor.mode, EditMode::Normal) {
            style_open
        } else {
            "\x1b[90m"
        };
        let styled_prompt = format!("{runnable}{plain}{style_close}");
        (styled_prompt, plain)
    } else if styled {
        (format!("{style_open}{plain}{style_close}"), plain)
    } else {
        (plain.clone(), plain)
    }
}

/// Renders the styled markup for a command/prompt role from the allowlisted palette.
pub(crate) fn style_text(styled: bool, open: &str, close: &str, text: &str) -> String {
    if styled {
        format!("{open}{text}{close}")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repl::editor::Editor;

    #[test]
    fn sanitizes_controls_tabs_and_bidi_without_raw_escape() {
        let mut editor = Editor::new();
        editor.text = "a\x1b[31mb\t\u{202e}c".to_string();
        editor.cursor = editor.text.len();
        let (line, cursor) = render_line(&editor, 80, "> ", "> ");
        assert!(!line.contains('\x1b'), "{line:?}");
        assert!(line.contains("\\x1b"), "{line:?}");
        assert!(line.contains("\\u{202e}"), "{line:?}");
        assert!(!line.contains('\t'), "{line:?}");
        assert!(cursor > 2);
    }

    #[test]
    fn diagnostic_sanitizer_escapes_controls_and_bidi_and_bounds_length() {
        let sanitized = sanitize_terminal_text("ok\x1b[31m\u{202e}done\n");
        assert!(!sanitized.contains('\x1b'), "{sanitized}");
        assert!(!sanitized.contains('\u{202e}'), "{sanitized}");
        assert!(sanitized.contains("\\x1b"), "{sanitized}");
        assert!(sanitized.contains("\\u{202e}"), "{sanitized}");
        assert!(!sanitized.contains('\n'), "{sanitized}");
        let long = sanitize_terminal_text(&"a".repeat(10_000));
        assert!(long.len() <= 4096 + 16, "len={}", long.len());
    }

    #[test]
    fn width_uses_cells_for_cjk_combining_and_emoji() {
        let mut editor = Editor::new();
        editor.text = "e\u{301}\u{4e2d}\u{1f600}".to_string();
        editor.cursor = 0;
        let (_, start) = render_line(&editor, 80, "> ", "> ");
        assert_eq!(start, 2);
        editor.cursor = editor.text.len();
        let (_, end) = render_line(&editor, 80, "> ", "> ");
        // combining accent is zero-width; CJK and emoji are two cells each.
        assert_eq!(end, 7);
    }

    #[test]
    fn narrow_width_clips_with_overflow_markers_and_bounds_cursor() {
        let mut editor = Editor::new();
        editor.text = "01234567890123456789".to_string();
        editor.cursor = editor.text.len();
        for columns in [1usize, 2, 5, 10, 20] {
            let (line, cursor) = render_line(&editor, columns, "> ", "> ");
            let width = UnicodeWidthStr::width(strip_allowlisted_sgr(&line).as_str());
            assert!(width < columns.max(1), "columns={columns} line={line:?}");
            assert!(cursor < columns.max(1), "columns={columns} cursor={cursor}");
        }
        let (line, _) = render_line(&editor, 10, "> ", "> ");
        assert!(line.contains('<'), "{line:?}");
    }

    #[test]
    fn style_stripping_only_removes_allowlisted_sgr() {
        assert_eq!(strip_allowlisted_sgr("\x1b[33m42\x1b[39m"), "42");
        assert_eq!(strip_allowlisted_sgr("x\x1b[36my"), "x\x1b[36my");
    }
}
