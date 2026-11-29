//! Terminal detection helpers backing `node:tty`.
//!
//! Uses [`std::io::IsTerminal`] without `unsafe` code.

use std::io::IsTerminal as _;

/// Returns `true` if `fd` refers to an interactive terminal on standard I/O.
///
/// Maps `0` to standard input, `1` to standard output, and `2` to standard
/// error; all other file descriptor values return `false`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::tty::isatty;
///
/// assert!(!isatty(-1));
/// assert!(!isatty(3));
/// ```
#[must_use]
pub fn isatty(fd: i32) -> bool {
    match fd {
        0 => std::io::stdin().is_terminal(),
        1 => std::io::stdout().is_terminal(),
        2 => std::io::stderr().is_terminal(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_stdio_fds_are_never_tty() {
        assert!(!isatty(-1));
        assert!(!isatty(-100));
        assert!(!isatty(3));
        assert!(!isatty(1024));
    }

    #[test]
    fn stdio_fds_match_std_is_terminal() {
        assert_eq!(isatty(0), std::io::stdin().is_terminal());
        assert_eq!(isatty(1), std::io::stdout().is_terminal());
        assert_eq!(isatty(2), std::io::stderr().is_terminal());
    }
}
