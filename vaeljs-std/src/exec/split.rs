//! Quote-aware single-string command-line splitting for `vael:exec`.
//!
//! [`split_command_line`] tokenizes one string into `[program, ...args]` using
//! [`neotales_args::try_split`]: single/double quotes and backslash escapes are
//! honored, but there is **zero shell evaluation** — `;`, `|`, `&&`, `||`,
//! `$(...)`, and backticks stay literal argv tokens.

use crate::exec::error::ExecError;
use crate::exec::types::CommandSpec;

/// Maximum accepted byte length of one command-line string (`256 KiB`).
pub const MAX_COMMAND_LINE_BYTES: usize = 256 * 1024;

/// Maximum number of tokens produced by [`split_command_line`].
///
/// Matches the `MAX_EXEC_ARGS` bound enforced by the V8 and QuickJS bindings
/// for literal argv arrays.
pub const MAX_COMMAND_LINE_ARGS: usize = 16_384;

/// Splits `input` into `[program, ...args]` with quote-aware, shell-free parsing.
///
/// Rejects empty or whitespace-only strings, unclosed quotes, NUL bytes,
/// over-long command lines, and token lists exceeding
/// [`MAX_COMMAND_LINE_ARGS`] with [`crate::exec::ExecErrorCode::InvalidArgument`].
/// Every resulting token is validated through [`CommandSpec`] program/argument
/// validation. Shell metacharacters are never interpreted.
pub fn split_command_line(input: &str) -> Result<Vec<String>, ExecError> {
    if input.contains('\0') {
        return Err(ExecError::InvalidArgument {
            reason: "command line must not contain a NUL byte",
        });
    }
    if input.len() > MAX_COMMAND_LINE_BYTES {
        return Err(ExecError::InvalidArgument {
            reason: "command line exceeds maximum length",
        });
    }
    let tokens = neotales_args::try_split(input).map_err(|_| ExecError::InvalidArgument {
        reason: "command line contains an unterminated quote",
    })?;
    if tokens.is_empty() {
        return Err(ExecError::InvalidArgument {
            reason: "command line must not be empty",
        });
    }
    if tokens.len() > MAX_COMMAND_LINE_ARGS {
        return Err(ExecError::InvalidArgument {
            reason: "command line exceeds maximum argument count",
        });
    }
    // Validate through the same program/arg checks used for literal argv.
    let mut iter = tokens.iter();
    let first = iter.next().map_or("", String::as_str);
    let mut spec = CommandSpec::new(first)?;
    for token in iter {
        spec = spec.arg(token.as_str())?;
    }
    let _ = spec;
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::ExecErrorCode;

    #[test]
    fn splits_plain_and_quoted() {
        assert_eq!(
            split_command_line("git config --list").unwrap(),
            ["git", "config", "--list"]
        );
        assert_eq!(
            split_command_line("echo 'hello world' \"a b\"").unwrap(),
            ["echo", "hello world", "a b"]
        );
        assert_eq!(split_command_line("echo").unwrap(), ["echo"]);
    }

    #[test]
    fn shell_metacharacters_stay_literal() {
        assert_eq!(
            split_command_line("echo a;b|c&&d||e $(x) `y`").unwrap(),
            ["echo", "a;b|c&&d||e", "$(x)", "`y`"]
        );
    }

    #[test]
    fn rejects_empty_unclosed_and_nul() {
        for input in ["", "   ", "\"unterminated", "'open", "a\0b"] {
            let err = split_command_line(input).unwrap_err();
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument, "{input:?}");
        }
    }

    #[test]
    fn rejects_oversized() {
        let big = "a".repeat(MAX_COMMAND_LINE_BYTES + 1);
        assert_eq!(
            split_command_line(&big).unwrap_err().code(),
            ExecErrorCode::InvalidArgument
        );
    }
}
