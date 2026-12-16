//! Pure line-editor reducer for the interactive shell.
//!
//! The reducer owns no terminal I/O and never invokes the JavaScript engine.
//! It tracks the UTF-8 buffer at grapheme-cluster boundaries, multiline
//! originals, history navigation, kill/yank, and reverse incremental search.

use unicode_segmentation::UnicodeSegmentation;

use super::keys::{Key, MAX_EDIT_BYTES};

/// Editing mode for the line editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditMode {
    /// Primary prompt.
    Normal,
    /// Continuation prompt for an incomplete buffered turn.
    Continuation,
    /// Multiline `.editor` mode.
    Editor,
    /// Reverse incremental search.
    Search,
}

/// Reverse incremental search state.
#[derive(Clone, Debug)]
pub(crate) struct SearchState {
    pub(crate) query: String,
    pub(crate) draft_text: String,
    pub(crate) draft_cursor: usize,
    pub(crate) previous_mode: EditMode,
    pub(crate) current: Option<usize>,
}

/// Controller-visible effect requested by one editing key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Nothing special; redraw and continue editing.
    None,
    /// Submit the current buffer for probing/evaluation.
    Submit,
    /// Discard input (Ctrl+C) and return to a fresh primary prompt.
    Cancel,
    /// Cancel an outstanding continuation (Ctrl+D on an empty last line).
    CancelContinuation,
    /// Exit on EOF (Ctrl+D on an entirely empty primary prompt).
    Eof,
    /// Request completion for the current buffer and cursor.
    Complete,
    /// Clear the visible viewport and redraw.
    ClearScreen,
}

/// Pure line-editor state.
#[derive(Clone, Debug)]
pub(crate) struct Editor {
    pub(crate) text: String,
    pub(crate) cursor: usize,
    pub(crate) kill_buffer: String,
    pub(crate) history_index: Option<usize>,
    pub(crate) saved_draft: Option<(String, usize)>,
    pub(crate) mode: EditMode,
    pub(crate) search: Option<SearchState>,
    /// True when the buffer came from paste or history recall, so whole-line
    /// dot-command recognition is suppressed until the buffer is reset.
    pub(crate) command_exempt: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    /// Creates an empty primary-prompt editor.
    pub(crate) fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            kill_buffer: String::new(),
            history_index: None,
            saved_draft: None,
            mode: EditMode::Normal,
            search: None,
            command_exempt: false,
        }
    }

    /// Resets the editor to an empty primary prompt, retaining the kill buffer.
    pub(crate) fn reset_primary(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.history_index = None;
        self.saved_draft = None;
        self.mode = EditMode::Normal;
        self.search = None;
        self.command_exempt = false;
    }

    /// Clears the current line to an empty `.editor` buffer.
    pub(crate) fn enter_editor(&mut self) {
        self.reset_primary();
        self.mode = EditMode::Editor;
    }

    /// Returns the logical line containing the cursor as a byte range.
    fn active_line(&self) -> (usize, usize) {
        let text = &self.text;
        let start = text[..self.cursor].rfind('\n').map_or(0, |index| index + 1);
        let end = text[self.cursor..]
            .find('\n')
            .map_or(text.len(), |offset| self.cursor + offset);
        (start, end)
    }

    /// Returns whether the buffer contains a newline before the cursor.
    pub(crate) fn previous_line_number(&self) -> usize {
        self.text[..self.cursor]
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count()
            + 1
    }

    /// Returns whether the last logical line is empty (cursor on it).
    pub(crate) fn on_empty_last_line(&self) -> bool {
        let (start, end) = self.active_line();
        start == end
    }

    /// Replaces the buffer text and moves the cursor to the end.
    #[cfg(test)]
    pub(crate) fn set_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.history_index = None;
        self.saved_draft = None;
    }

    /// Replaces `start..end` with `replacement` while enforcing the buffer
    /// byte limit and placing the cursor at `cursor_after` on success.
    pub(crate) fn replace_range_checked(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
        cursor_after: usize,
    ) -> bool {
        if start > end || end > self.text.len() {
            return false;
        }
        if !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return false;
        }
        let removed = end - start;
        let Some(new_len) = self
            .text
            .len()
            .checked_sub(removed)
            .and_then(|len| len.checked_add(replacement.len()))
        else {
            return false;
        };
        if new_len > MAX_EDIT_BYTES || cursor_after > new_len {
            return false;
        }
        let previous = self.text.clone();
        self.text.replace_range(start..end, replacement);
        if !self.text.is_char_boundary(cursor_after) {
            self.text = previous;
            return false;
        }
        self.cursor = cursor_after;
        self.history_index = None;
        self.saved_draft = None;
        true
    }

    /// Inserts one grapheme-aware text fragment at the cursor.
    pub(crate) fn insert_text(&mut self, text: &str) -> bool {
        if self.text.len().saturating_add(text.len()) > MAX_EDIT_BYTES {
            return false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.history_index = None;
        self.saved_draft = None;
        true
    }

    /// Inserts a single scalar.
    fn insert_char(&mut self, ch: char) -> bool {
        let mut buf = [0u8; 4];
        self.insert_text(ch.encode_utf8(&mut buf))
    }

    /// Handles one decoded key with the current history entries.
    pub(crate) fn handle_key(&mut self, key: Key, history: &[String]) -> Effect {
        if self.mode == EditMode::Search {
            return self.handle_search_key(key, history);
        }
        match key {
            Key::Char(ch) => {
                let _ = self.insert_char(ch);
                Effect::None
            }
            Key::Enter => {
                if self.mode == EditMode::Editor {
                    let _ = self.insert_text("\n");
                    Effect::None
                } else {
                    Effect::Submit
                }
            }
            Key::Tab => {
                if self.mode == EditMode::Editor {
                    let (start, _) = self.active_line();
                    if self.text[start..self.cursor]
                        .chars()
                        .all(|ch| ch == ' ' || ch == '\t')
                    {
                        let _ = self.insert_text("  ");
                        return Effect::None;
                    }
                }
                Effect::Complete
            }
            Key::Backspace => {
                if self.cursor > 0 {
                    let start = prev_boundary(&self.text, self.cursor);
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                    self.history_index = None;
                    self.saved_draft = None;
                }
                Effect::None
            }
            Key::Delete => {
                if self.cursor < self.text.len() {
                    let end = next_boundary(&self.text, self.cursor);
                    self.text.replace_range(self.cursor..end, "");
                    self.history_index = None;
                    self.saved_draft = None;
                }
                Effect::None
            }
            Key::Left | Key::CtrlB => {
                self.cursor = prev_boundary(&self.text, self.cursor);
                Effect::None
            }
            Key::Right | Key::CtrlF => {
                self.cursor = next_boundary(&self.text, self.cursor);
                Effect::None
            }
            Key::Home | Key::CtrlA => {
                self.cursor = self.active_line().0;
                Effect::None
            }
            Key::End | Key::CtrlE => {
                self.cursor = self.active_line().1;
                Effect::None
            }
            Key::CtrlLeft | Key::AltB => {
                self.cursor = prev_word_boundary(&self.text, self.cursor);
                Effect::None
            }
            Key::CtrlRight | Key::AltF => {
                self.cursor = next_word_boundary(&self.text, self.cursor);
                Effect::None
            }
            Key::CtrlK => {
                let (_, end) = self.active_line();
                if self.cursor < end {
                    self.kill_buffer = self.text[self.cursor..end].to_owned();
                    self.text.replace_range(self.cursor..end, "");
                } else {
                    self.kill_buffer.clear();
                }
                self.history_index = None;
                self.saved_draft = None;
                Effect::None
            }
            Key::CtrlU => {
                let (start, _) = self.active_line();
                if start < self.cursor {
                    self.kill_buffer = self.text[start..self.cursor].to_owned();
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                } else {
                    self.kill_buffer.clear();
                }
                self.history_index = None;
                self.saved_draft = None;
                Effect::None
            }
            Key::CtrlW => {
                let start = prev_word_boundary(&self.text, self.cursor);
                if start < self.cursor {
                    self.kill_buffer = self.text[start..self.cursor].to_owned();
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                } else {
                    self.kill_buffer.clear();
                }
                self.history_index = None;
                self.saved_draft = None;
                Effect::None
            }
            Key::CtrlY => {
                if !self.kill_buffer.is_empty() {
                    let killed = self.kill_buffer.clone();
                    let _ = self.insert_text(&killed);
                }
                Effect::None
            }
            Key::CtrlL => Effect::ClearScreen,
            Key::CtrlR => {
                let previous_mode = self.mode;
                self.search = Some(SearchState {
                    query: String::new(),
                    draft_text: self.text.clone(),
                    draft_cursor: self.cursor,
                    previous_mode,
                    current: None,
                });
                self.mode = EditMode::Search;
                self.scroll_search(history, None);
                Effect::None
            }
            Key::CtrlC => {
                self.reset_primary();
                Effect::Cancel
            }
            Key::CtrlD => match self.mode {
                EditMode::Editor => Effect::Submit,
                EditMode::Normal | EditMode::Continuation => {
                    if self.text.is_empty() {
                        if self.mode == EditMode::Normal {
                            Effect::Eof
                        } else {
                            self.mode = EditMode::Normal;
                            Effect::CancelContinuation
                        }
                    } else if self.mode == EditMode::Continuation && self.on_empty_last_line() {
                        self.reset_primary();
                        Effect::CancelContinuation
                    } else if self.cursor < self.text.len() {
                        let end = next_boundary(&self.text, self.cursor);
                        self.text.replace_range(self.cursor..end, "");
                        Effect::None
                    } else {
                        Effect::None
                    }
                }
                EditMode::Search => Effect::None,
            },
            Key::Up => {
                self.move_up(history);
                Effect::None
            }
            Key::Down => {
                self.move_down(history);
                Effect::None
            }
            Key::Escape => Effect::None,
        }
    }

    fn move_up(&mut self, history: &[String]) {
        let (line_start, _) = self.active_line();
        if line_start > 0 {
            let prev_end = line_start - 1;
            let prev_start = self.text[..prev_end]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            let column = grapheme_count(&self.text[line_start..self.cursor]);
            self.cursor = byte_at_grapheme(&self.text, prev_start, prev_end, column);
            return;
        }
        if self.mode == EditMode::Editor {
            return;
        }
        if history.is_empty() {
            return;
        }
        match self.history_index {
            None => {
                self.saved_draft = Some((self.text.clone(), self.cursor));
                let index = history.len() - 1;
                self.text = history[index].clone();
                self.cursor = self.text.len();
                self.history_index = Some(index);
                self.command_exempt = true;
            }
            Some(0) => {}
            Some(index) => {
                let next = index - 1;
                self.text = history[next].clone();
                self.cursor = self.text.len();
                self.history_index = Some(next);
                self.command_exempt = true;
            }
        }
    }

    fn move_down(&mut self, history: &[String]) {
        let (_, line_end) = self.active_line();
        if line_end < self.text.len() {
            let (line_start, _) = self.active_line();
            let next_start = line_end + 1;
            let next_end = self.text[next_start..]
                .find('\n')
                .map_or(self.text.len(), |offset| next_start + offset);
            let column = grapheme_count(&self.text[line_start..self.cursor]);
            self.cursor = byte_at_grapheme(&self.text, next_start, next_end, column);
            return;
        }
        if self.mode == EditMode::Editor {
            return;
        }
        match self.history_index {
            None => {}
            Some(index) if index + 1 < history.len() => {
                let next = index + 1;
                self.text = history[next].clone();
                self.cursor = self.text.len();
                self.history_index = Some(next);
                self.command_exempt = true;
            }
            Some(_) => {
                self.history_index = None;
                if let Some((text, cursor)) = self.saved_draft.take() {
                    self.text = text;
                    self.cursor = cursor;
                } else {
                    self.text.clear();
                    self.cursor = 0;
                }
            }
        }
    }

    fn scroll_search(&mut self, history: &[String], start_below: Option<usize>) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let query = search.query.clone();
        let mut index = match start_below {
            Some(bound) => bound,
            None => history.len(),
        };
        while index > 0 {
            index -= 1;
            if query.is_empty() || history[index].contains(&query) {
                self.text = history[index].clone();
                self.cursor = self.text.len();
                if let Some(search) = self.search.as_mut() {
                    search.current = Some(index);
                }
                return;
            }
        }
        // No match: leave the saved draft intact.
        if let Some(search) = self.search.as_ref() {
            self.text = search.draft_text.clone();
            self.cursor = search.draft_cursor;
            if let Some(search) = self.search.as_mut() {
                search.current = None;
            }
        }
    }

    fn handle_search_key(&mut self, key: Key, history: &[String]) -> Effect {
        match key {
            Key::CtrlR => {
                let start = self.search.as_ref().and_then(|search| search.current);
                if let Some(search) = self.search.as_ref()
                    && search.current == Some(0)
                {
                    return Effect::None;
                }
                self.scroll_search(history, start);
                Effect::None
            }
            Key::Char(ch) => {
                if let Some(search) = self.search.as_mut()
                    && search.query.len() + ch.len_utf8() <= 4096
                {
                    search.query.push(ch);
                }
                self.scroll_search(history, None);
                Effect::None
            }
            Key::Backspace => {
                if let Some(search) = self.search.as_mut() {
                    let start = prev_boundary(&search.query, search.query.len());
                    search.query.truncate(start);
                }
                self.scroll_search(history, None);
                Effect::None
            }
            Key::Enter => {
                if let Some(search) = self.search.take() {
                    if let Some(index) = search.current {
                        self.text = history[index].clone();
                        self.cursor = self.text.len();
                        self.history_index = None;
                        self.saved_draft = None;
                        self.command_exempt = true;
                    } else {
                        self.text = search.draft_text;
                        self.cursor = search.draft_cursor;
                    }
                    self.mode = search.previous_mode;
                } else {
                    self.mode = EditMode::Normal;
                }
                Effect::None
            }
            Key::Escape | Key::CtrlC => {
                if let Some(search) = self.search.take() {
                    self.text = search.draft_text;
                    self.cursor = search.draft_cursor;
                    self.mode = search.previous_mode;
                } else {
                    self.mode = EditMode::Normal;
                }
                self.history_index = None;
                self.saved_draft = None;
                Effect::None
            }
            _ => Effect::None,
        }
    }
}

fn prev_boundary(text: &str, cursor: usize) -> usize {
    let mut previous = 0;
    for (index, grapheme) in text.grapheme_indices(true) {
        if index >= cursor {
            break;
        }
        previous = index;
        if index + grapheme.len() >= cursor {
            return index;
        }
    }
    previous
}

fn next_boundary(text: &str, cursor: usize) -> usize {
    for (index, grapheme) in text.grapheme_indices(true) {
        if index >= cursor {
            return index + grapheme.len();
        }
    }
    text.len()
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    let mut index = cursor;
    while index > 0 {
        let ch = text[..index].chars().next_back().expect("nonempty prefix");
        if is_word_char(ch) {
            break;
        }
        index -= ch.len_utf8();
    }
    while index > 0 {
        let ch = text[..index].chars().next_back().expect("nonempty prefix");
        if !is_word_char(ch) {
            break;
        }
        index -= ch.len_utf8();
    }
    index
}

fn next_word_boundary(text: &str, cursor: usize) -> usize {
    let mut iter = text[cursor..].char_indices().peekable();
    let mut index = cursor;
    while let Some(&(offset, ch)) = iter.peek() {
        if is_word_char(ch) {
            break;
        }
        index = cursor + offset + ch.len_utf8();
        iter.next();
    }
    while let Some(&(offset, ch)) = iter.peek() {
        if !is_word_char(ch) {
            break;
        }
        index = cursor + offset + ch.len_utf8();
        iter.next();
    }
    index
}

fn grapheme_count(text: &str) -> usize {
    text.graphemes(true).count()
}

fn byte_at_grapheme(text: &str, start: usize, end: usize, column: usize) -> usize {
    for (count, (offset, _grapheme)) in text[start..end].grapheme_indices(true).enumerate() {
        if count >= column {
            return start + offset;
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(editor: &mut Editor, key: Key, history: &[String]) -> Effect {
        editor.handle_key(key, history)
    }

    #[test]
    fn grapheme_motion_and_deletion_use_cluster_boundaries() {
        let mut editor = Editor::new();
        for ch in ["e", "\u{301}", "\u{4e2d}"] {
            key(&mut editor, Key::Char(ch.chars().next().unwrap()), &[]);
        }
        assert_eq!(editor.text, "e\u{301}\u{4e2d}");
        key(&mut editor, Key::Left, &[]);
        assert_eq!(editor.cursor, "e\u{301}".len());
        key(&mut editor, Key::Backspace, &[]);
        assert_eq!(editor.text, "\u{4e2d}");
        key(&mut editor, Key::Left, &[]);
        assert_eq!(editor.cursor, 0);
        key(&mut editor, Key::Delete, &[]);
        assert_eq!(editor.text, "");
    }

    #[test]
    fn word_motion_skips_separators() {
        let mut editor = Editor::new();
        editor.set_text("alpha beta_gamma".to_string());
        key(&mut editor, Key::CtrlLeft, &[]);
        assert_eq!(editor.cursor, "alpha ".len());
        key(&mut editor, Key::CtrlLeft, &[]);
        assert_eq!(editor.cursor, 0);
        key(&mut editor, Key::CtrlRight, &[]);
        assert_eq!(editor.cursor, "alpha".len());
        key(&mut editor, Key::CtrlRight, &[]);
        assert_eq!(editor.cursor, "alpha beta_gamma".len());
    }

    #[test]
    fn kill_and_yank_replace_buffer() {
        let mut editor = Editor::new();
        editor.set_text("one two three".to_string());
        editor.cursor = "one two".len();
        key(&mut editor, Key::CtrlK, &[]);
        assert_eq!(editor.text, "one two");
        assert_eq!(editor.kill_buffer, " three");
        editor.cursor = 0;
        key(&mut editor, Key::CtrlY, &[]);
        assert_eq!(editor.text, " threeone two");
    }

    #[test]
    fn history_navigation_preserves_draft_and_stops_at_oldest() {
        let history = vec!["first".to_string(), "second".to_string()];
        let mut editor = Editor::new();
        editor.set_text("draft".to_string());
        key(&mut editor, Key::Up, &history);
        assert_eq!(editor.text, "second");
        key(&mut editor, Key::Up, &history);
        assert_eq!(editor.text, "first");
        key(&mut editor, Key::Up, &history);
        assert_eq!(editor.text, "first");
        key(&mut editor, Key::Down, &history);
        assert_eq!(editor.text, "second");
        key(&mut editor, Key::Down, &history);
        assert_eq!(editor.text, "draft");
        assert_eq!(editor.cursor, "draft".len());
    }

    #[test]
    fn reverse_search_can_cancel_and_accept() {
        let history = vec![
            "let alpha = 1".to_string(),
            "let beta = 2".to_string(),
            "let alpha = 3".to_string(),
        ];
        let mut editor = Editor::new();
        editor.set_text("draft".to_string());
        key(&mut editor, Key::CtrlR, &history);
        assert_eq!(editor.text, "let alpha = 3");
        key(&mut editor, Key::CtrlR, &history);
        assert_eq!(editor.text, "let beta = 2");
        key(&mut editor, Key::CtrlR, &history);
        assert_eq!(editor.text, "let alpha = 1");
        key(&mut editor, Key::Escape, &history);
        assert_eq!(editor.text, "draft");
        key(&mut editor, Key::CtrlR, &history);
        key(&mut editor, Key::Char('b'), &history);
        assert_eq!(editor.text, "let beta = 2");
        key(&mut editor, Key::Enter, &history);
        assert_eq!(editor.mode, EditMode::Normal);
        assert_eq!(editor.text, "let beta = 2");
    }

    #[test]
    fn multiline_navigation_moves_logical_lines_without_history() {
        let history = vec!["old".to_string()];
        let mut editor = Editor::new();
        editor.set_text("short\nlonger line".to_string());
        editor.cursor = editor.text.len();
        key(&mut editor, Key::Up, &history);
        assert_eq!(editor.cursor, "short".len());
        assert_eq!(editor.text, "short\nlonger line");
        key(&mut editor, Key::Up, &history);
        // Already on the first line: now history navigation is allowed.
        assert_eq!(editor.text, "old");
        key(&mut editor, Key::Down, &history);
        assert_eq!(editor.text, "short\nlonger line");
    }

    #[test]
    fn cjk_and_combining_graphemes_delete_and_move_as_units() {
        let mut editor = Editor::new();
        editor.set_text("\u{4e2d}e\u{301}z".to_string());
        key(&mut editor, Key::Backspace, &[]);
        assert_eq!(editor.text, "\u{4e2d}e\u{301}");
        key(&mut editor, Key::Left, &[]);
        key(&mut editor, Key::Backspace, &[]);
        assert_eq!(editor.text, "e\u{301}");
        key(&mut editor, Key::Home, &[]);
        key(&mut editor, Key::Delete, &[]);
        assert_eq!(editor.text, "");
    }

    #[test]
    fn checked_replacement_enforces_bounds_and_utf8_cursors() {
        let mut editor = Editor::new();
        editor.set_text("alpha".to_string());
        assert!(!editor.replace_range_checked(0, 5, "beta", 99));
        assert_eq!(editor.text, "alpha");
        assert!(editor.replace_range_checked(0, 2, "xy", 2));
        assert_eq!(editor.text, "xypha");
        assert_eq!(editor.cursor, 2);
        let full = "x".repeat(MAX_EDIT_BYTES - 1);
        editor.set_text(full);
        assert!(!editor.replace_range_checked(0, 1, "longer", 2));
        assert_eq!(editor.text.len(), MAX_EDIT_BYTES - 1);
        editor.set_text("é".to_string());
        assert!(!editor.replace_range_checked(1, 2, "x", 1));
    }

    #[test]
    fn ctrl_d_cancels_continuation_but_eofs_empty_primary() {
        let mut editor = Editor::new();
        assert_eq!(key(&mut editor, Key::CtrlD, &[]), Effect::Eof);
        editor.set_text("function f() {\n".to_string());
        editor.mode = EditMode::Continuation;
        assert_eq!(
            key(&mut editor, Key::CtrlD, &[]),
            Effect::CancelContinuation
        );
        assert_eq!(editor.mode, EditMode::Normal);
    }
}
