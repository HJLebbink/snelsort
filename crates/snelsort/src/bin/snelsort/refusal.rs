//! The report of a command line that the option parser refuses.
//!
//! The words and the statuses follow `src/lib/mods/clap_localization.rs` and `locales/en-US.ftl` of
//! `uucore` 0.10.0 (commit 28b6856d, MIT license). `uucore` words most of the report without
//! `clap`, and takes the rest from the text that `clap` renders. `report` does so at the same
//! places.

use std::error::Error as _;
use std::io::{self, IsTerminal, Write};

use clap::error::{ContextKind, Error, ErrorKind};
use clap::{Arg, ArgAction, Command};

use crate::cli::USAGE;
use crate::{pipe, say, value_in_a_message};

/// The colors of a refusal, as numbers of an escape sequence.
const RED: u8 = 31;
const GREEN: u8 = 32;
const YELLOW: u8 = 33;

/// The last line of a refusal.
const HELP_HINT: &str = "For more information, try '--help'.";

/// The long names of the reference, in the order in which `uu_app` of `uu_sort` 0.10.0 defines the
/// options. Of two names that are equally similar to a wrong word, `clap` names the later one.
const LONG_NAMES: [&str; 31] = [
    "help",
    "version",
    "sort",
    "human-numeric-sort",
    "month-sort",
    "numeric-sort",
    "general-numeric-sort",
    "version-sort",
    "random-sort",
    "random-source",
    "dictionary-order",
    "merge",
    "check",
    "check-silent",
    "ignore-case",
    "ignore-nonprinting",
    "ignore-leading-blanks",
    "output",
    "reverse",
    "stable",
    "unique",
    "key",
    "field-separator",
    "zero-terminated",
    "parallel",
    "buffer-size",
    "temporary-directory",
    "compress-program",
    "batch-size",
    "files0-from",
    "debug",
];

/// `report` writes the refusal of `error` on standard error and returns the exit status: 1 for a
/// value that an option does not take, and 2 for every other refusal. A request for the help screen
/// or for the version writes on standard output and returns 0, or 1 where standard output takes no
/// bytes.
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "`clap` marks the kinds as non-exhaustive"
)]
pub(crate) fn report(error: &Error, program: &str) -> u8 {
    let words = match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let printed = error.print().and_then(|()| io::stdout().flush());
            return match printed {
                Ok(()) => 0,
                Err(error) => {
                    pipe::end_at(&error);
                    say(program, &error.to_string());
                    1
                }
            };
        }
        ErrorKind::UnknownArgument => unknown_argument(error),
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => invalid_value(error),
        ErrorKind::TooFewValues | ErrorKind::TooManyValues | ErrorKind::WrongNumberOfValues => {
            error.render().to_string()
        }
        _ => {
            let render = error.render().to_string();
            let first = render.lines().next().unwrap_or_default();
            // The first line starts with the word `error` and a colon.
            let first = match first.split_once(':') {
                Some((_, words)) => format!("{}:{words}", painted("error", RED)),
                None => first.to_string(),
            };
            format!("{first}\n\n{HELP_HINT}\n")
        }
    };
    // The status reports the refusal also where standard error takes no words.
    if let Err(error) = io::stderr().write_all(words.as_bytes()) {
        pipe::end_at(&error);
    }
    match error.kind() == ErrorKind::InvalidValue {
        true => 1,
        false => 2,
    }
}

/// `unknown_argument` returns the report of a word that names no option.
fn unknown_argument(error: &Error) -> String {
    let argument = context(error, ContextKind::InvalidArg);
    let tip = if error.get(ContextKind::SuggestedArg).is_some() {
        let similar =
            similar(&argument).unwrap_or_else(|| context(error, ContextKind::SuggestedArg));
        let similar = painted(&value_in_a_message(&similar), GREEN);
        let tip = painted("tip", GREEN);
        format!("{tip}: a similar argument exists: '{similar}'\n\n")
    } else {
        let render = error.render().to_string();
        let tips = render.lines().map(str::trim_start);
        tips.filter(|line| line.starts_with("tip:") && !line.contains("similar argument"))
            .map(|line| format!("  {}\n\n", line.replacen("tip", &painted("tip", GREEN), 1)))
            .collect()
    };
    format!(
        "{}: unexpected argument '{}' found\n\n{tip}Usage: {USAGE}\n\n{HELP_HINT}\n",
        painted("error", RED),
        painted(&value_in_a_message(&argument), YELLOW)
    )
}

/// `similar` returns the option of the reference that `clap` names for the wrong word `argument`.
/// `snelsort` defines the options in the order of the help screen, so `clap` has to score the word
/// again over the order of [`LONG_NAMES`].
fn similar(argument: &str) -> Option<String> {
    let reference = Command::new("sort")
        .disable_help_flag(true)
        .disable_version_flag(true)
        .args(LONG_NAMES.map(|name| Arg::new(name).long(name).action(ArgAction::SetTrue)));
    let refused = reference.try_get_matches_from(["sort", argument]).err()?;
    refused
        .get(ContextKind::SuggestedArg)
        .map(ToString::to_string)
}

/// `invalid_value` returns the report of a value that an option does not take, or of an option
/// without the value that the option asks for.
fn invalid_value(error: &Error) -> String {
    let option = value_in_a_message(&context(error, ContextKind::InvalidArg));
    let option = painted(&option, GREEN);
    let value = context(error, ContextKind::InvalidValue);
    let validated = error.kind() == ErrorKind::ValueValidation;
    let first = if value.is_empty() {
        format!("a value is required for '{option}' but none was supplied")
    } else {
        let reason = error.source().filter(|_| validated);
        let reason = reason.map_or_else(String::new, |reason| format!(": {reason}"));
        let value = painted(&value_in_a_message(&value), YELLOW);
        format!("invalid value '{value}' for '{option}'{reason}")
    };
    let accepted = context(error, ContextKind::ValidValue);
    let accepted = match validated || accepted.is_empty() {
        true => String::new(),
        false => format!("\n  [possible values: {accepted}]\n"),
    };
    let error = painted("error", RED);
    format!("{error}: {first}\n{accepted}\n{HELP_HINT}\n")
}

/// `painted` returns `text` in `color`, where standard error shows colors.
fn painted(text: &str, color: u8) -> String {
    match shows_colors() {
        true => format!("\x1b[{color}m{text}\x1b[0m"),
        false => text.to_string(),
    }
}

/// `shows_colors` tells whether standard error shows colors, by the same variables of the
/// environment as `should_use_color_for_stream` of `uucore`.
fn shows_colors() -> bool {
    let set = |name: &str| std::env::var(name).is_ok();
    let dumb = std::env::var("TERM").is_ok_and(|term| term == "dumb");
    let forced = set("CLICOLOR_FORCE") || set("FORCE_COLOR");
    !set("NO_COLOR") && (forced || io::stderr().is_terminal() && !dumb)
}

/// `context` returns the text that `clap` keeps for `kind` in `error`, or no text.
fn context(error: &Error, kind: ContextKind) -> String {
    error.get(kind).map(ToString::to_string).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{LONG_NAMES, similar};
    use clap::CommandFactory;

    #[test]
    fn the_names_of_the_reference_are_the_names_of_snelsort() {
        let command = crate::cli::Cli::command();
        let mut ours: Vec<&str> = command
            .get_arguments()
            .filter_map(|a| a.get_long())
            .collect();
        let mut reference = LONG_NAMES;
        ours.sort_unstable();
        reference.sort_unstable();
        assert_eq!(ours, reference);
    }

    /// `--r` and `--v` are as similar to `reverse` as to `version`.
    #[test]
    fn a_tie_goes_to_the_name_that_the_reference_defines_last() {
        for (word, name) in [
            ("--r", Some("--reverse")),
            ("--v", Some("--reverse")),
            ("--no", Some("--ignore-case")),
            ("--nope", None),
        ] {
            assert_eq!(similar(word).as_deref(), name, "{word}");
        }
    }
}
