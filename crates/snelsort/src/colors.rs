//! The colors of the command line programs: of the help text, of the errors and of the results.
//!
//! `clap` and `anstream` write the colors only on a terminal. A pipe, a file and a run with
//! `NO_COLOR` get plain text.

use anstyle::AnsiColor;
pub use anstyle::Style;
use clap::builder::Styles;

/// A heading of a help text or of a table.
pub const HEADING: Style = AnsiColor::Green.on_default().bold();

/// A word to type, such as an option or a command.
const LITERAL: Style = AnsiColor::Cyan.on_default().bold();

/// A value of the caller.
const PLACEHOLDER: Style = AnsiColor::Yellow.on_default();

/// A result that is as wanted.
pub const GOOD: Style = AnsiColor::Green.on_default();

/// A result that is a little worse than wanted, and still accepted.
pub const CLOSE: Style = AnsiColor::Yellow.on_default();

/// A result that is worse than wanted.
pub const BAD: Style = AnsiColor::Red.on_default();

/// A mistake or a failure.
pub const ERROR: Style = AnsiColor::Red.on_default().bold();

/// `styles` returns the colors of the help text and of a parse error of `clap`.
pub fn styles() -> Styles {
    Styles::styled()
        .header(HEADING)
        .usage(HEADING)
        .literal(LITERAL)
        .placeholder(PLACEHOLDER)
        .error(ERROR)
        .valid(GOOD)
        .invalid(PLACEHOLDER.bold())
}
