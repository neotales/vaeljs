//! Surgical JSONC edits that copy untouched bytes.
//!
//! [`edit_string_member`] rewrites one string member, or inserts one, without
//! parsing the document into [`serde_json::Value`] and serializing it again.
//! Comments, key order, and unrelated blocks stay byte-identical. The function
//! does not read or write files.

use std::ops::Range;

use crate::error::Error;
use crate::jsonc::MAX_JSONC_BYTES;
use crate::manifest::MAX_MANIFEST_BYTES;

/// Maximum bytes accepted for a `package.json` edit. Same cap as the npm parser.
const MAX_PACKAGE_JSON_BYTES: usize = 1024 * 1024;

/// Object member names that may be inserted when absent from the top-level object.
const INSERTABLE_TOP_LEVEL: &[&str] = &["imports", "dependencies", "devDependencies"];

/// Replaces or inserts one string member, returning the edited document.
///
/// `key_path` selects the object to edit (`["imports"]` for `vael.jsonc`,
/// `["dependencies"]` or `["devDependencies"]` for `package.json`). `key` is the
/// member inside that object. `json_string` is the decoded string to store, not
/// a quoted JSON literal. When `allow_comments` is false, a `//` or `/*` outside
/// a string is a syntax error.
///
/// The original bytes are returned unchanged when the decoded value already
/// equals `json_string`. A non-string existing value, a duplicate key on the
/// path or in the target object, or a result over 1 MiB fails without a partial
/// edit.
///
/// # Errors
///
/// Returns [`Error::DuplicateKey`], [`Error::Jsonc`], [`Error::InvalidField`],
/// or [`Error::ManifestTooLarge`].
pub fn edit_string_member(
    text: &str,
    key_path: &[&str],
    key: &str,
    json_string: &str,
    allow_comments: bool,
) -> Result<String, Error> {
    let limit = if allow_comments {
        MAX_JSONC_BYTES.min(MAX_MANIFEST_BYTES)
    } else {
        MAX_PACKAGE_JSON_BYTES
    };
    if text.len() > limit {
        return Err(Error::ManifestTooLarge { limit });
    }

    let mut scanner = Scanner {
        text,
        bytes: text.as_bytes(),
        position: if text.starts_with('\u{feff}') { 3 } else { 0 },
        allow_comments,
        saw_trailing_comma: false,
    };
    scanner.skip_trivia()?;
    if scanner.position >= scanner.bytes.len() {
        return Err(scanner.syntax(scanner.position, "the document contains no JSON value"));
    }
    let root = scanner.parse_value()?;
    scanner.skip_trivia()?;
    if scanner.position != scanner.bytes.len() {
        return Err(scanner.syntax(
            scanner.position,
            "unexpected content after the top-level value",
        ));
    }
    let ValueSpan::Object(root_object) = root else {
        return Err(scanner.syntax(0, "the top-level value must be an object"));
    };

    let newline = detect_newline(text);
    let encoded = serde_json::to_string(json_string).map_err(|_| Error::Jsonc {
        line: 1,
        column: 1,
        message: "the replacement string could not be encoded".to_owned(),
    })?;
    let edited = apply_edit(
        &EditRequest {
            text,
            key,
            json_string,
            encoded: &encoded,
            newline,
            trailing_commas: scanner.saw_trailing_comma,
        },
        &root_object,
        key_path,
    )?;
    if edited.len() > limit {
        return Err(Error::ManifestTooLarge { limit });
    }
    Ok(edited)
}

struct EditRequest<'a> {
    text: &'a str,
    key: &'a str,
    json_string: &'a str,
    encoded: &'a str,
    newline: &'a str,
    trailing_commas: bool,
}

fn apply_edit(
    request: &EditRequest<'_>,
    root: &ObjectSpan,
    key_path: &[&str],
) -> Result<String, Error> {
    let text = request.text;
    match locate_object(text, root, key_path)? {
        Located::Object(object) => edit_inside_object(request, object, path_label(key_path)),
        Located::MissingLast { parent } => {
            let segment = key_path
                .last()
                .copied()
                .ok_or_else(|| syntax_at(text, 0, "the edit path is empty"))?;
            if !INSERTABLE_TOP_LEVEL.contains(&segment) || key_path.len() != 1 {
                return Err(syntax_at(
                    text,
                    parent.open,
                    "a missing intermediate object cannot be inserted",
                ));
            }
            let inner_indent = member_indent(text, parent);
            let inner = format!("{inner_indent}  ");
            let comma = if request.trailing_commas { "," } else { "" };
            let quoted_key = serde_json::to_string(request.key).map_err(|_| {
                syntax_at(text, parent.open, "the inserted key could not be encoded")
            })?;
            let quoted_segment = serde_json::to_string(segment).map_err(|_| {
                syntax_at(text, parent.open, "the inserted key could not be encoded")
            })?;
            let value = format!(
                "{{{nl}{inner}{quoted_key}: {encoded}{comma}{nl}{inner_indent}}}",
                nl = request.newline,
                encoded = request.encoded,
            );
            insert_member(
                text,
                parent,
                &quoted_segment,
                &value,
                request.newline,
                request.trailing_commas,
            )
        }
    }
}

fn edit_inside_object(
    request: &EditRequest<'_>,
    object: &ObjectSpan,
    label: &'static str,
) -> Result<String, Error> {
    let text = request.text;
    if let Some(member) = object
        .members
        .iter()
        .find(|member| member.key == request.key)
    {
        if member.kind != ValueKind::String {
            return Err(Error::InvalidField {
                field: label,
                reason: format!("`{label}` entry is not a string; refusing to edit it"),
            });
        }
        if member.decoded.as_deref() == Some(request.json_string) {
            return Ok(text.to_owned());
        }
        return Ok(splice(text, member.value_span.clone(), request.encoded));
    }
    let quoted_key = serde_json::to_string(request.key)
        .map_err(|_| syntax_at(text, object.open, "invalid key"))?;
    insert_member(
        text,
        object,
        &quoted_key,
        request.encoded,
        request.newline,
        request.trailing_commas,
    )
}

fn insert_member(
    text: &str,
    object: &ObjectSpan,
    quoted_key: &str,
    encoded_value: &str,
    newline: &str,
    trailing_commas: bool,
) -> Result<String, Error> {
    let member_indent = member_indent(text, object);
    let trailing = if trailing_commas { "," } else { "" };
    let member = format!("{quoted_key}: {encoded_value}{trailing}");

    if object.members.is_empty() {
        let parent_indent = indent_of_index(text, object.open);
        let interior = &text[object.open + 1..object.close];
        if !interior.chars().all(char::is_whitespace) {
            return Err(syntax_at(
                text,
                object.open,
                "the object interior is not empty",
            ));
        }
        let body = format!("{newline}{member_indent}{member}{newline}{parent_indent}");
        return Ok(splice(text, object.open + 1..object.close, &body));
    }

    let last = object.members.last().expect("non-empty members");
    let mut out = text.to_owned();
    if last.comma.is_none() {
        out = splice(&out, last.value_span.end..last.value_span.end, ",");
    }
    // The comma insert, when it happened, is at or before `close`, so `close`
    // shifts by one. Recompute from the updated text by finding the same closer
    // relative to the original when no comma was inserted.
    let close = if last.comma.is_none() {
        object.close + 1
    } else {
        object.close
    };
    let insertion = format!("{newline}{member_indent}{member}");
    // Place the new member immediately before the closer's leading trivia so
    // the `}` line stays byte-identical.
    let insert_at = trivia_before_closer(&out, close);
    Ok(splice(&out, insert_at..insert_at, &insertion))
}

fn trivia_before_closer(text: &str, close: usize) -> usize {
    let bytes = text.as_bytes();
    let mut index = close;
    while index > 0 {
        let prev = bytes[index - 1];
        if prev == b' ' || prev == b'\t' || prev == b'\n' || prev == b'\r' {
            index -= 1;
            continue;
        }
        break;
    }
    index
}

fn member_indent(text: &str, object: &ObjectSpan) -> String {
    if let Some(first) = object.members.first() {
        let start = line_start(text, first.key_quote);
        let prefix = &text[start..first.key_quote];
        if !prefix.is_empty() && prefix.chars().all(|ch| ch == ' ' || ch == '\t') {
            return prefix.to_owned();
        }
    }
    let parent = indent_of_index(text, object.open);
    format!("{parent}  ")
}

fn indent_of_index(text: &str, index: usize) -> String {
    let start = line_start(text, index);
    text[start..index]
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect()
}

fn line_start(text: &str, index: usize) -> usize {
    text[..index].rfind('\n').map(|pos| pos + 1).unwrap_or(0)
}

fn detect_newline(text: &str) -> &'static str {
    let bytes = text.as_bytes();
    let mut has_crlf = false;
    let mut has_bare_lf = false;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            has_crlf = true;
            index += 2;
        } else if bytes[index] == b'\n' {
            has_bare_lf = true;
            index += 1;
        } else {
            index += 1;
        }
    }
    if has_crlf && !has_bare_lf {
        "\r\n"
    } else {
        "\n"
    }
}

fn splice(text: &str, span: Range<usize>, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len() - span.len() + replacement.len());
    out.push_str(&text[..span.start]);
    out.push_str(replacement);
    out.push_str(&text[span.end..]);
    out
}

fn path_label(key_path: &[&str]) -> &'static str {
    match key_path.last().copied() {
        Some("imports") => "imports",
        Some("dependencies") => "dependencies",
        Some("devDependencies") => "devDependencies",
        _ => "manifest",
    }
}

enum Located<'a> {
    Object(&'a ObjectSpan),
    MissingLast { parent: &'a ObjectSpan },
}

fn locate_object<'a>(
    text: &str,
    root: &'a ObjectSpan,
    key_path: &[&str],
) -> Result<Located<'a>, Error> {
    if key_path.is_empty() {
        return Ok(Located::Object(root));
    }
    let mut current = root;
    for (index, segment) in key_path.iter().enumerate() {
        let Some(member) = current.members.iter().find(|member| member.key == *segment) else {
            if index + 1 == key_path.len() {
                return Ok(Located::MissingLast { parent: current });
            }
            return Err(syntax_at(
                text,
                current.open,
                "a missing intermediate object cannot be inserted",
            ));
        };
        if index + 1 == key_path.len() {
            let Some(child) = member.object.as_ref() else {
                return Err(Error::InvalidField {
                    field: path_label(key_path),
                    reason: format!(
                        "`{}` entry is not an object; refusing to edit it",
                        path_label(key_path)
                    ),
                });
            };
            return Ok(Located::Object(child));
        }
        let Some(child) = member.object.as_ref() else {
            return Err(syntax_at(
                text,
                member.value_span.start,
                "a missing intermediate object cannot be inserted",
            ));
        };
        current = child;
    }
    Ok(Located::Object(current))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    String,
    Object,
    Other,
}

struct MemberSpan {
    key: String,
    key_quote: usize,
    value_span: Range<usize>,
    kind: ValueKind,
    decoded: Option<String>,
    comma: Option<usize>,
    object: Option<ObjectSpan>,
}

struct ObjectSpan {
    open: usize,
    close: usize,
    members: Vec<MemberSpan>,
}

enum ValueSpan {
    Object(ObjectSpan),
    Leaf {
        span: Range<usize>,
        kind: ValueKind,
        decoded: Option<String>,
    },
}

struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    allow_comments: bool,
    saw_trailing_comma: bool,
}

impl Scanner<'_> {
    fn parse_value(&mut self) -> Result<ValueSpan, Error> {
        self.skip_trivia()?;
        match self.peek() {
            Some(b'{') => self.parse_object().map(ValueSpan::Object),
            Some(b'[') => {
                let start = self.position;
                self.skip_container(true)?;
                Ok(ValueSpan::Leaf {
                    span: start..self.position,
                    kind: ValueKind::Other,
                    decoded: None,
                })
            }
            Some(b'"') => {
                let start = self.position;
                let decoded = self.parse_string()?;
                Ok(ValueSpan::Leaf {
                    span: start..self.position,
                    kind: ValueKind::String,
                    decoded: Some(decoded),
                })
            }
            Some(b't') => self.skip_literal(b"true"),
            Some(b'f') => self.skip_literal(b"false"),
            Some(b'n') => self.skip_literal(b"null"),
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.skip_number(),
            Some(_) | None => Err(self.syntax(self.position, "expected a JSON value")),
        }
    }

    fn parse_object(&mut self) -> Result<ObjectSpan, Error> {
        let open = self.position;
        self.position += 1;
        let mut members = Vec::new();
        self.skip_trivia()?;
        if self.peek() == Some(b'}') {
            self.position += 1;
            return Ok(ObjectSpan {
                open,
                close: self.position - 1,
                members,
            });
        }
        loop {
            self.skip_trivia()?;
            if self.peek() != Some(b'"') {
                return Err(self.syntax(self.position, "expected a quoted object key"));
            }
            let key_quote = self.position;
            let key = self.parse_string()?;
            if members.iter().any(|member| member.key == key) {
                let position = self.line_column(key_quote);
                return Err(Error::DuplicateKey {
                    line: position.0,
                    column: position.1,
                });
            }
            self.skip_trivia()?;
            if self.peek() != Some(b':') {
                return Err(self.syntax(self.position, "expected `:` after an object key"));
            }
            self.position += 1;
            let value = self.parse_value()?;
            let (value_span, kind, decoded, object) = match value {
                ValueSpan::Object(object) => {
                    let span = object.open..object.close + 1;
                    (span, ValueKind::Object, None, Some(object))
                }
                ValueSpan::Leaf {
                    span,
                    kind,
                    decoded,
                } => (span, kind, decoded, None),
            };
            self.skip_trivia()?;
            let comma = if self.peek() == Some(b',') {
                let at = self.position;
                self.position += 1;
                self.skip_trivia()?;
                if self.peek() == Some(b'}') {
                    self.saw_trailing_comma = true;
                    self.position += 1;
                    members.push(MemberSpan {
                        key,
                        key_quote,
                        value_span,
                        kind,
                        decoded,
                        comma: Some(at),
                        object,
                    });
                    break;
                }
                Some(at)
            } else if self.peek() == Some(b'}') {
                self.position += 1;
                members.push(MemberSpan {
                    key,
                    key_quote,
                    value_span,
                    kind,
                    decoded,
                    comma: None,
                    object,
                });
                break;
            } else {
                return Err(self.syntax(self.position, "expected `,` or `}` in an object"));
            };
            members.push(MemberSpan {
                key,
                key_quote,
                value_span,
                kind,
                decoded,
                comma,
                object,
            });
        }
        Ok(ObjectSpan {
            open,
            close: self.position - 1,
            members,
        })
    }

    fn skip_container(&mut self, array: bool) -> Result<(), Error> {
        let open = self.peek();
        let close = if array { b']' } else { b'}' };
        if open != Some(if array { b'[' } else { b'{' }) {
            return Err(self.syntax(self.position, "expected a container"));
        }
        self.position += 1;
        self.skip_trivia()?;
        if self.peek() == Some(close) {
            self.position += 1;
            return Ok(());
        }
        loop {
            self.skip_value()?;
            self.skip_trivia()?;
            match self.peek() {
                Some(b',') => {
                    self.position += 1;
                    self.skip_trivia()?;
                    if self.peek() == Some(close) {
                        self.saw_trailing_comma = true;
                        self.position += 1;
                        break;
                    }
                }
                Some(byte) if byte == close => {
                    self.position += 1;
                    break;
                }
                _ => {
                    return Err(self.syntax(self.position, "expected `,` or a closer"));
                }
            }
        }
        Ok(())
    }

    fn skip_value(&mut self) -> Result<(), Error> {
        self.skip_trivia()?;
        match self.peek() {
            Some(b'{') => self.skip_container(false),
            Some(b'[') => self.skip_container(true),
            Some(b'"') => self.parse_string().map(|_| ()),
            Some(b't') => self.skip_literal(b"true").map(|_| ()),
            Some(b'f') => self.skip_literal(b"false").map(|_| ()),
            Some(b'n') => self.skip_literal(b"null").map(|_| ()),
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.skip_number().map(|_| ()),
            Some(_) | None => Err(self.syntax(self.position, "expected a JSON value")),
        }
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        let start = self.position;
        self.position += 1;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' => {
                    self.position += 1;
                    let raw = &self.text[start..self.position];
                    return serde_json::from_str(raw).map_err(|error| {
                        self.syntax(start, format!("invalid string literal: {error}"))
                    });
                }
                b'\\' => {
                    self.position += 1;
                    if self.peek().is_none() {
                        return Err(self.syntax(start, "unterminated string"));
                    }
                    self.position += 1;
                }
                b'\n' | b'\r' => {
                    return Err(
                        self.syntax(self.position, "a string contains an unescaped newline")
                    );
                }
                byte if byte < 0x20 => {
                    return Err(self.syntax(
                        self.position,
                        "a string contains an unescaped control character",
                    ));
                }
                _ => self.position += 1,
            }
        }
        Err(self.syntax(start, "unterminated string"))
    }

    fn skip_literal(&mut self, literal: &[u8]) -> Result<ValueSpan, Error> {
        let start = self.position;
        if self.remaining().starts_with(literal) {
            self.position += literal.len();
            Ok(ValueSpan::Leaf {
                span: start..self.position,
                kind: ValueKind::Other,
                decoded: None,
            })
        } else {
            Err(self.syntax(
                self.position,
                format!("expected `{}`", String::from_utf8_lossy(literal)),
            ))
        }
    }

    fn skip_number(&mut self) -> Result<ValueSpan, Error> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(byte) if byte.is_ascii_digit() => {
                self.position += 1;
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.position += 1;
                }
            }
            Some(_) | None => {
                return Err(self.syntax(self.position, "expected a digit in a number"));
            }
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            let digits = self.position;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.position += 1;
            }
            if self.position == digits {
                return Err(self.syntax(start, "a number has a decimal point with no digits"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            let digits = self.position;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.position += 1;
            }
            if self.position == digits {
                return Err(self.syntax(start, "a number has an exponent with no digits"));
            }
        }
        Ok(ValueSpan::Leaf {
            span: start..self.position,
            kind: ValueKind::Other,
            decoded: None,
        })
    }

    fn skip_trivia(&mut self) -> Result<(), Error> {
        loop {
            while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
                self.position += 1;
            }
            if self.remaining().starts_with(b"//") {
                if !self.allow_comments {
                    return Err(self.syntax(self.position, "comments are not allowed"));
                }
                self.position += 2;
                while let Some(byte) = self.peek() {
                    self.position += 1;
                    if byte == b'\n' {
                        break;
                    }
                }
            } else if self.remaining().starts_with(b"/*") {
                if !self.allow_comments {
                    return Err(self.syntax(self.position, "comments are not allowed"));
                }
                let start = self.position;
                self.position += 2;
                loop {
                    if self.remaining().starts_with(b"*/") {
                        self.position += 2;
                        break;
                    }
                    if self.peek().is_none() {
                        return Err(self.syntax(start, "unterminated block comment"));
                    }
                    self.position += 1;
                }
            } else {
                return Ok(());
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn remaining(&self) -> &[u8] {
        &self.bytes[self.position..]
    }

    fn line_column(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let mut line = 1;
        let mut column = 1;
        for (index, byte) in self.text.bytes().enumerate() {
            if index == offset {
                break;
            }
            if byte == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        (line, column)
    }

    fn syntax(&self, position: usize, message: impl Into<String>) -> Error {
        let (line, column) = self.line_column(position);
        Error::Jsonc {
            line,
            column,
            message: message.into(),
        }
    }
}

fn syntax_at(text: &str, offset: usize, message: &str) -> Error {
    let mut line = 1;
    let mut column = 1;
    for (index, byte) in text.bytes().enumerate() {
        if index == offset {
            break;
        }
        if byte == b'\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    Error::Jsonc {
        line,
        column,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{
  // keep this comment
  "name": "@scope/pkg",
  "imports": {
    "kept": "npm:kept@1.0.0", // inside imports
  },
  "db": {
    "driver": "sqlite",
    "path": "app.db",
  },
  "tasks": {
    "build": "echo hi",
  },
}
"#;

    #[test]
    fn comments_trailing_comma_db_and_tasks_survive_byte_identically() {
        let edited =
            edit_string_member(FIXTURE, &["imports"], "lodash", "npm:lodash@^4.17.21", true)
                .unwrap();
        assert!(edited.contains("\"lodash\": \"npm:lodash@^4.17.21\","));
        assert!(edited.contains("// keep this comment"));
        assert!(edited.contains("// inside imports"));
        let db = "\"db\": {\n    \"driver\": \"sqlite\",\n    \"path\": \"app.db\",\n  }";
        let tasks = "\"tasks\": {\n    \"build\": \"echo hi\",\n  }";
        assert!(edited.contains(db), "{edited}");
        assert!(edited.contains(tasks), "{edited}");
        assert_eq!(
            edited.match_indices("\"db\"").count(),
            FIXTURE.match_indices("\"db\"").count()
        );
        // The untouched blocks are the same slice, not a re-serialized cousin.
        let db_at = FIXTURE.find(db).unwrap();
        assert_eq!(&edited[edited.find(db).unwrap()..], &FIXTURE[db_at..]);
    }

    #[test]
    fn package_json_comments_are_rejected() {
        let text = "{\n  \"dependencies\": { \"lodash\": \"1.0.0\" } // no\n}\n";
        let err =
            edit_string_member(text, &["dependencies"], "left-pad", "1.2.3", false).unwrap_err();
        assert!(matches!(err, Error::Jsonc { .. }), "{err}");
    }

    #[test]
    fn package_json_key_order_is_preserved() {
        let text = "{\n  \"name\": \"pkg\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"zzz\": \"1.0.0\",\n    \"aaa\": \"2.0.0\"\n  },\n  \"license\": \"MIT\"\n}\n";
        let edited = edit_string_member(text, &["dependencies"], "mmm", "3.0.0", false).unwrap();
        assert!(edited.find("\"name\"").unwrap() < edited.find("\"version\"").unwrap());
        assert!(edited.find("\"zzz\"").unwrap() < edited.find("\"aaa\"").unwrap());
        assert!(edited.find("\"aaa\"").unwrap() < edited.find("\"mmm\"").unwrap());
        assert!(edited.find("\"dependencies\"").unwrap() < edited.find("\"license\"").unwrap());
        assert!(edited.contains("\"license\": \"MIT\""));
        assert!(text.contains("\"zzz\": \"1.0.0\""));
        assert!(edited.contains("\"zzz\": \"1.0.0\""));
    }

    #[test]
    fn idempotent_noop_returns_the_exact_input() {
        let text = "{\r\n  \"imports\": {\r\n    \"lodash\": \"npm:lodash@^4\"\r\n  }\r\n}\r\n";
        let edited =
            edit_string_member(text, &["imports"], "lodash", "npm:lodash@^4", true).unwrap();
        assert_eq!(edited, text);
    }

    #[test]
    fn non_string_existing_entry_is_rejected() {
        let text = "{\n  \"imports\": {\n    \"lodash\": { \"npm\": \"lodash\" }\n  }\n}\n";
        let err =
            edit_string_member(text, &["imports"], "lodash", "npm:lodash@1", true).unwrap_err();
        assert!(
            matches!(
                err,
                Error::InvalidField {
                    field: "imports",
                    ..
                }
            ),
            "{err}"
        );
        assert!(err.to_string().contains("not a string"));
    }

    #[test]
    fn duplicate_key_is_rejected() {
        let text = "{\n  \"imports\": {\n    \"lodash\": \"npm:lodash@1\",\n    \"lodash\": \"npm:lodash@2\"\n  }\n}\n";
        let err = edit_string_member(text, &["imports"], "other", "npm:other@1", true).unwrap_err();
        assert!(matches!(err, Error::DuplicateKey { .. }), "{err}");
    }

    #[test]
    fn crlf_and_bom_are_preserved() {
        let text = "\u{feff}{\r\n  \"name\": \"pkg\"\r\n}\r\n";
        let edited =
            edit_string_member(text, &["dependencies"], "lodash", "^4.17.21", false).unwrap();
        assert!(edited.starts_with('\u{feff}'));
        assert!(edited.contains("\r\n"));
        assert!(
            !edited.strip_prefix('\u{feff}').unwrap().contains('\n') || edited.contains("\r\n")
        );
        assert!(!edited.contains("\n\""));
        // No bare LF: every LF is preceded by CR.
        let bytes = edited.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                assert_eq!(bytes[index - 1], b'\r', "bare LF at {index}");
            }
        }
        assert!(edited.contains("\"lodash\": \"^4.17.21\""));
        assert!(edited.contains("\"name\": \"pkg\""));
    }

    #[test]
    fn missing_imports_object_is_inserted_without_touching_siblings() {
        let text = "{\n  \"name\": \"@scope/pkg\",\n  \"db\": { \"driver\": \"sqlite\" }\n}\n";
        let edited =
            edit_string_member(text, &["imports"], "lodash", "npm:lodash@^1.0.0", true).unwrap();
        assert!(edited.contains("\"db\": { \"driver\": \"sqlite\" }"));
        assert!(edited.contains("\"lodash\": \"npm:lodash@^1.0.0\""));
        assert!(edited.find("\"name\"").unwrap() < edited.find("\"db\"").unwrap());
    }
}
