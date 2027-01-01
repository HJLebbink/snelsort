//! The command line of `snelsort`, which `clap` reads: the options of uutils `sort` (design
//! decision D30).
//!
//! `-h` and `-V` name orders, so the help screen and the version have a long name alone. The names
//! and the value placeholders follow `uu_app` of `uu_sort` 0.10.0 (`src/sort.rs`, commit 28b6856d,
//! MIT license).

use std::ffi::{OsStr, OsString};

use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, ArgAction, Command, Parser};
use snelsort::textorder::fields::{
    Choice, Global, ModeFlags, incompatible, parse_keys, parse_separator,
};

use crate::Failure;

/// The help heading of the options that say how two lines compare.
const ORDERING: &str = "Ordering options";

/// The usage line of the help screen and of a refusal.
pub(crate) const USAGE: &str = "snelsort [OPTION]... [FILE]...";

/// `words` returns a parser that takes each of `words` and every start of a word. The words of one
/// option differ in the first letter.
fn words(words: &'static [&'static str]) -> PossibleValuesParser {
    PossibleValuesParser::new(
        words
            .iter()
            .map(|&word| PossibleValue::new(word).aliases((1..word.len()).map(|end| &word[..end]))),
    )
}

/// The parser of the count of `--parallel`. An empty value gets the refusal of a value that is no
/// count, as in the reference. The number parser of `clap` has another refusal for an empty value.
#[derive(Clone, Debug)]
struct ThreadCount;

impl TypedValueParser for ThreadCount {
    type Value = u64;

    fn parse_ref(
        &self,
        command: &Command,
        argument: Option<&Arg>,
        value: &OsStr,
    ) -> Result<u64, clap::Error> {
        if !value.is_empty() {
            let count = clap::value_parser!(u64).range(1..);
            return count.parse_ref(command, argument, value);
        }
        let mut refusal = clap::Error::new(ErrorKind::ValueValidation).with_cmd(command);
        let argument = argument.map(ToString::to_string).unwrap_or_default();
        for (kind, text) in [
            (ContextKind::InvalidValue, String::new()),
            (ContextKind::InvalidArg, argument),
        ] {
            refusal.insert(kind, ContextValue::String(text));
        }
        Err(refusal)
    }
}

/// Write the sorted concatenation of all FILEs to standard output
///
/// With no FILE, or when FILE is -, read standard input.
#[derive(Parser, Debug)]
#[command(
    name = "snelsort",
    version,
    styles = snelsort::colors::styles(),
    disable_help_flag = true,
    disable_version_flag = true,
    infer_long_args = true,
    args_override_self = true,
    override_usage = USAGE
)]
pub(crate) struct Cli {
    /// Skip the blanks at the start of a key
    #[arg(short = 'b', long, help_heading = ORDERING)]
    pub(crate) ignore_leading_blanks: bool,
    /// Compare blanks, letters and digits only
    #[arg(short = 'd', long, help_heading = ORDERING)]
    pub(crate) dictionary_order: bool,
    /// Compare lower case letters as upper case letters
    #[arg(short = 'f', long, help_heading = ORDERING)]
    pub(crate) ignore_case: bool,
    /// Compare numbers, with signs, decimals and exponents
    #[arg(short = 'g', long, help_heading = ORDERING)]
    pub(crate) general_numeric_sort: bool,
    /// Compare printable characters only
    #[arg(short = 'i', long, help_heading = ORDERING)]
    pub(crate) ignore_nonprinting: bool,
    /// Compare month names: unknown < JAN < ... < DEC
    #[arg(short = 'M', long, help_heading = ORDERING)]
    pub(crate) month_sort: bool,
    /// Compare sizes with a suffix, such as 2K and 1G
    #[arg(short = 'h', long, help_heading = ORDERING)]
    pub(crate) human_numeric_sort: bool,
    /// Compare whole and decimal numbers
    #[arg(short = 'n', long, help_heading = ORDERING)]
    pub(crate) numeric_sort: bool,
    /// Shuffle the lines, with equal keys together
    #[arg(short = 'R', long, help_heading = ORDERING)]
    pub(crate) random_sort: bool,
    /// Take the random bytes of -R from FILE
    #[arg(long, value_name = "FILE", help_heading = ORDERING)]
    pub(crate) random_source: Option<OsString>,
    /// Write the result in reverse order
    #[arg(short = 'r', long, help_heading = ORDERING)]
    pub(crate) reverse: bool,
    /// Name the order by a word
    #[arg(
        long,
        help_heading = ORDERING,
        value_name = "sort",
        value_parser = words(&["general-numeric", "human-numeric", "month", "numeric", "version", "random"])
    )]
    pub(crate) sort: Option<String>,
    /// Compare version numbers inside text
    #[arg(short = 'V', long, help_heading = ORDERING)]
    pub(crate) version_sort: bool,

    /// Merge at most NMERGE files at once
    #[arg(long, value_name = "N_MERGE")]
    pub(crate) batch_size: Option<String>,
    /// Check that the input is sorted. Report the first line out of order, or
    /// nothing with `quiet` or `silent`
    #[arg(
        short = 'c',
        long,
        require_equals = true,
        num_args = 0..,
        action = ArgAction::Set,
        value_name = "check",
        value_parser = words(&["silent", "quiet", "diagnose-first"])
    )]
    pub(crate) check: Option<Vec<String>>,
    /// Check that the input is sorted, and report nothing
    #[arg(short = 'C', long)]
    pub(crate) check_silent: bool,
    /// Compress temporary files with PROG, and read them with PROG -d
    #[arg(long, value_name = "PROG")]
    pub(crate) compress_program: Option<String>,
    /// Mark the part of each line that is compared
    #[arg(long)]
    pub(crate) debug: bool,
    /// Read the file names, each ended by a zero byte, from F
    #[arg(long, value_name = "NUL_FILE")]
    pub(crate) files0_from: Option<OsString>,
    /// Compare a part of the line: F[.C][OPTS][,F[.C][OPTS]]
    #[arg(short = 'k', long = "key", value_name = "key", action = ArgAction::Append, num_args = 1)]
    pub(crate) keys: Vec<String>,
    /// Merge files that are sorted already
    #[arg(short = 'm', long)]
    pub(crate) merge: bool,
    /// Write the result to FILE
    #[arg(
        short = 'o',
        long = "output",
        value_name = "FILENAME",
        num_args = 1,
        allow_hyphen_values = true,
        action = ArgAction::Append
    )]
    pub(crate) outputs: Vec<OsString>,
    /// Keep the input order of lines with equal keys
    #[arg(short = 's', long)]
    pub(crate) stable: bool,
    /// The memory one part of the input is sorted in; without it the inputs and the
    /// memory of the machine name the size
    #[arg(short = 'S', long, value_name = "SIZE")]
    pub(crate) buffer_size: Option<String>,
    /// The character between two fields
    #[arg(short = 't', long, value_name = "field-separator")]
    pub(crate) field_separator: Option<OsString>,
    /// A folder for temporary files
    #[arg(short = 'T', long = "temporary-directory", value_name = "DIR", action = ArgAction::Append)]
    pub(crate) temporary_directories: Vec<String>,
    /// The count of sorts that run at once
    #[arg(long, value_name = "NUM_THREADS", value_parser = ThreadCount)]
    pub(crate) parallel: Option<u64>,
    /// Write only the first of lines with equal keys
    #[arg(short = 'u', long)]
    pub(crate) unique: bool,
    /// Lines end with a zero byte, not with a newline
    #[arg(short = 'z', long)]
    pub(crate) zero_terminated: bool,
    /// Print this help
    #[arg(long, action = ArgAction::Help)]
    help: Option<bool>,
    /// Print the version
    #[arg(long, action = ArgAction::Version)]
    version: Option<bool>,
    /// The files to sort
    #[arg(value_name = "FILE")]
    pub(crate) files: Vec<OsString>,
}

impl Cli {
    /// `modes` returns the orders that the options and the word of `--sort` name.
    pub(crate) fn modes(&self) -> ModeFlags {
        let word = self.sort.as_deref().and_then(|word| word.chars().next());
        ModeFlags {
            general_numeric: self.general_numeric_sort || word == Some('g'),
            human_numeric: self.human_numeric_sort || word == Some('h'),
            month: self.month_sort || word == Some('m'),
            numeric: self.numeric_sort || word == Some('n'),
            version: self.version_sort || word == Some('v'),
            random: self.random_sort || word == Some('r'),
        }
    }

    /// `terminator` returns the byte that ends a line.
    pub(crate) fn terminator(&self) -> u8 {
        if self.zero_terminated { 0 } else { b'\n' }
    }

    /// `global` returns the options that a key without an option letter takes over.
    fn global(&self) -> Global {
        Global {
            modes: self.modes(),
            ignore_leading_blanks: self.ignore_leading_blanks,
            dictionary: self.dictionary_order,
            ignore_case: self.ignore_case,
            ignore_nonprinting: self.ignore_nonprinting,
            reverse: self.reverse,
        }
    }

    /// `separator` returns the byte that `-t` names, or the message of the reference for a value
    /// that names no single byte.
    pub(crate) fn separator(&self) -> Result<Option<u8>, String> {
        let argument = self.field_separator.as_deref();
        let separator = argument.map(|argument| parse_separator(argument.as_encoded_bytes()));
        separator.transpose()
    }

    /// `choice` returns the order that the command line names, with the parsed `separator`.
    pub(crate) fn choice(&self, separator: Option<u8>) -> Result<Choice, Failure> {
        let global = self.global();
        Ok(Choice {
            global,
            stable: self.stable,
            unique: self.unique,
            separator,
            keys: parse_keys(&self.keys, &global).map_err(Failure::Message)?,
        })
    }

    /// `incompatible` returns the message about ordering options that exclude each other. With
    /// `-k`, the reference checks the options of each key instead.
    pub(crate) fn incompatible(&self) -> Option<String> {
        let options = self.keys.is_empty().then(|| self.global());
        options.as_ref().and_then(incompatible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn short_letters_mean_what_they_mean_in_uutils_sort() {
        let line = Cli::try_parse_from(["sort", "-hV", "a", "-r", "--rev", "-r"]).unwrap();
        assert!(line.human_numeric_sort && line.version_sort && line.reverse);
        assert_eq!(line.files, [OsString::from("a")]);
    }

    #[test]
    fn the_last_check_option_counts() {
        for (line, check) in [
            (&["sort"][..], None),
            (&["sort", "-c", "a"], Some(vec![])),
            (&["sort", "-c", "--check=q"], Some(vec!["q".to_string()])),
            (&["sort", "--check=quiet", "-c"], Some(vec![])),
        ] {
            assert_eq!(Cli::try_parse_from(line).unwrap().check, check, "{line:?}");
        }
    }
}
