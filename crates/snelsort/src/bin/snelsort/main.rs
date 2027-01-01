//! `snelsort`, a replacement for the `sort` of uutils (design decision D30). The program holds the
//! files, the messages and the exit statuses. The sorts stand in `snelsort::strsort`, the orders
//! and the locales in `snelsort::textorder`, and the merges in `snelsort::extsort`.
//!
//! The messages and the order of the checks follow `uu_sort` 0.10.0 (`src/sort.rs` and
//! `locales/en-US.ftl`, commit 28b6856d, MIT license). The exit status is 0 for success, 1 for a
//! line out of order, a failed write or a wrong value of an option, and 2 for every other error.

mod cli;
mod debug;
mod external;
mod output;
mod pipe;
mod refusal;
mod sizes;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use clap::Parser;
use snelsort::extsort::{Input, Print, Reached, reached, regular};
use snelsort::strsort::file::{self, READ_CHUNK};
use snelsort::strsort::lines::LINES_PER_THREAD;
use snelsort::textorder::fields::{Order, RewrittenKey, Run, any_has, rewrite_legacy_arguments};
use snelsort::textorder::quote::{named, shown};
use snelsort::textorder::{Locale, Marks, RunOrder, SALT_LEN, marked, salt_from};

use crate::cli::Cli;

/// The most threads of a run without `--parallel`.
const DEFAULT_THREADS: usize = 8;

/// The most threads of any run.
const MOST_THREADS: u64 = 256;

/// The bytes of input that are worth one thread. The write of the result, the first step that uses
/// threads, asks for [`LINES_PER_THREAD`] lines for each thread, and a line has at least two bytes.
const BYTES_PER_THREAD: usize = 2 * LINES_PER_THREAD;

/// The file of random bytes for `-R` without `--random-source`.
const RANDOM_DEVICE: &str = "/dev/urandom";

/// The reason why a run ends without a result.
pub(crate) enum Failure {
    /// A message for standard error, with the status 2.
    Message(String),
    /// A message about a failed write, with the status 1.
    Write(String),
}

/// The answer that `-c`, `-C` and `--check` ask for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// A message about the first line out of order, and the status.
    Report,
    /// The status alone.
    Quiet,
}

/// `reason` returns the text of `error` without the error number.
pub(crate) fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    let end = text.find(" (os error").unwrap_or(text.len());
    text[..end].to_string()
}

/// `number_of` returns the shortest text of the number that the whole of `text` is, such as `7.5`
/// for `007.500`. The message formatter of the reference writes every such name and value as the
/// number. An integer has no negative zero, so `-0` becomes `0`, and `-0.0` becomes `-0`.
pub(crate) fn number_of(text: &str) -> Option<String> {
    let integer = text.parse::<i128>().map(|integer| integer as f64);
    let number = integer.or_else(|_| text.parse::<f64>()).ok()?;
    Some(number.to_string())
}

/// `say` writes a message to standard error. A standard error that takes no bytes changes no
/// status, and a closed pipe ends the run.
pub(crate) fn say(program: &str, words: &str) {
    if let Err(error) = writeln!(io::stderr(), "{program}: {words}") {
        pipe::end_at(&error);
    }
}

/// `value_in_a_message` returns `text` as the message formatter of the reference writes a value.
pub(crate) fn value_in_a_message(text: &str) -> String {
    number_of(text).unwrap_or_else(|| text.to_string())
}

/// `named_in_a_message` returns the name of `file` for a message, in quotes where a shell needs
/// quotes.
pub(crate) fn named_in_a_message(file: &OsStr) -> String {
    number_of(&file.to_string_lossy()).unwrap_or_else(|| shown(file))
}

/// `usage` returns the failure of a wrong command line, with the `hint` about the help screen.
fn usage(hint: &str, words: &str) -> Failure {
    Failure::Message(format!("{words}\n{hint}"))
}

/// `open_failed` returns the failure of an input that `error` keeps from being read. The message
/// starts with `opening`.
pub(crate) fn open_failed(opening: &str, file: &OsStr, error: &io::Error) -> Failure {
    let name = named_in_a_message(file);
    Failure::Message(format!("{opening}: {name}: {}", reason(error)))
}

/// `open` opens the input `file`, where `-` names standard input.
fn open(file: &OsStr, opening: &str) -> Result<Box<dyn Read>, Failure> {
    if file == "-" {
        return Ok(Box::new(io::stdin().lock()));
    }
    let open = File::open(file).map_err(|error| open_failed(opening, file, &error))?;
    Ok(Box::new(open))
}

/// `output_file` returns the file of `-o`. Two different files are an error.
fn output_file(cli: &Cli) -> Result<Option<&Path>, Failure> {
    if cli.outputs.windows(2).any(|pair| pair[0] != pair[1]) {
        let words = "multiple output files specified";
        return Err(Failure::Message(words.to_string()));
    }
    Ok(cli.outputs.first().map(Path::new))
}

/// `check_mode` returns the check that the command line asks for. The last of `-c` and `--check`
/// counts.
fn check_mode(cli: &Cli) -> Result<Option<Check>, Failure> {
    let incompatible = |letters: &str| {
        Err(Failure::Message(format!(
            "options '-{letters}' are incompatible"
        )))
    };
    let word = cli.check.as_ref().and_then(|words| words.first());
    let mode = match (&cli.check, cli.check_silent) {
        (Some(_), true) => return incompatible("cC"),
        (None, false) => None,
        (None, true) => Some(Check::Quiet),
        (Some(_), false) if word.is_some_and(|word| word.starts_with(['q', 's'])) => {
            Some(Check::Quiet)
        }
        (Some(_), false) => Some(Check::Report),
    };
    match (mode, cli.outputs.is_empty()) {
        (Some(Check::Quiet), false) => incompatible("Co"),
        (Some(Check::Report), false) => incompatible("co"),
        (None, _) | (_, true) => Ok(mode),
    }
}

/// `input_files` returns the inputs of the run: the operands, the names in the file of
/// `--files0-from`, or standard input.
fn input_files(cli: &Cli, hint: &str) -> Result<Vec<OsString>, Failure> {
    let Some(list) = &cli.files0_from else {
        return Ok(match cli.files.is_empty() {
            true => vec![OsString::from("-")],
            false => cli.files.clone(),
        });
    };
    if let Some(operand) = cli.files.first() {
        let words = format!(
            "extra operand {}\nfile operands cannot be combined with --files0-from",
            named(operand)
        );
        return Err(usage(hint, &words));
    }
    // A wrong name ends the run at once, also in a list without an end.
    let names = BufReader::new(open(list, "open failed")?).split(0);
    let mut files = Vec::new();
    for (at, name) in names.enumerate() {
        let name = name.map_err(|error| open_failed("cannot read", list, &error))?;
        files.push(match &name[..] {
            b"-" => {
                let words =
                    "when reading file names from standard input, no file name of '-' allowed";
                return Err(Failure::Message(words.to_string()));
            }
            b"" => {
                let place = format!("{}:{}", named_in_a_message(list), at + 1);
                let words = format!("{place}: invalid zero-length file name");
                return Err(Failure::Message(words));
            }
            name => os_string(name),
        });
    }
    if files.is_empty() {
        return Err(Failure::Message(format!("no input from {}", named(list))));
    }
    Ok(files)
}

/// `os_string` returns the file name with the bytes `name`.
fn os_string(name: &[u8]) -> OsString {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStringExt::from_vec(name.to_vec());
    #[cfg(not(unix))]
    OsString::from(String::from_utf8_lossy(name).into_owned())
}

/// `look` opens `file` and returns the input for the reads. A regular file closes again. A named
/// pipe stays open, because a second open waits for a writer, and the only writer can have ended.
fn look(file: &OsStr) -> Result<Input, Failure> {
    if file == "-" {
        return Ok(Input::Stdin);
    }
    let open = File::open(file).map_err(|error| open_failed("cannot read", file, &error))?;
    let kind = open.metadata().map(|meta| meta.file_type());
    Ok(match kind {
        Ok(kind) if !kind.is_file() && !kind.is_dir() => Input::Open(file.into(), Arc::new(open)),
        _ => Input::Path(file.into()),
    })
}

/// `name_of` returns the name of `input` on the command line.
fn name_of(input: &Input) -> &OsStr {
    match input {
        Input::Stdin => OsStr::new("-"),
        Input::Path(path) | Input::Open(path, _) => path.as_os_str(),
    }
}

/// `read_files` returns the content of every input, each content with `terminator` at the end.
/// `bytes` is the size of all inputs, if known. At most `threads` threads read a single file.
fn read_files(
    inputs: &[Input],
    bytes: Option<usize>,
    terminator: u8,
    threads: usize,
) -> Result<Vec<u8>, Failure> {
    // The message about a failed read keeps the error number and names no file.
    let failed = |error: io::Error| Failure::Message(error.to_string());
    let mut text = Vec::new();
    for input in inputs {
        let start = text.len();
        let mut reader = open(name_of(input), "cannot read")?;
        if let ([_], Some((mut file, place))) = (inputs, regular(input))
            && !place.is_empty()
        {
            text = file::read(&file, &place, threads).map_err(failed)?;
            // The file can be longer by now, and the next reader of a standard input goes on here.
            let end = SeekFrom::Start(place.start + text.len() as u64);
            file.seek(end).map_err(failed)?;
            reader = Box::new(file);
        }
        // The first input without the read above asks for the room of all inputs.
        text.reserve(bytes.map_or(0, |bytes| (bytes + inputs.len()).saturating_sub(text.len())));
        let mut read = || (&mut reader).take(READ_CHUNK as u64).read_to_end(&mut text);
        while read().map_err(failed)? > 0 {}
        end_the_last_line(&mut text, start, terminator);
    }
    Ok(text)
}

/// `end_the_last_line` ends `text` with `terminator`, unless `text` is empty behind `start`.
fn end_the_last_line(text: &mut Vec<u8>, start: usize, terminator: u8) {
    if text.len() > start && text.last() != Some(&terminator) {
        text.push(terminator);
    }
}

/// `random_salt` returns the salt of `-R`, drawn from the file `source` or from the random device.
fn random_salt(source: Option<&OsStr>) -> Result<[u8; SALT_LEN], Failure> {
    let path = source.unwrap_or(OsStr::new(RANDOM_DEVICE));
    // The device has no end, and the bytes of one salt are as random as many bytes.
    let most = source.map_or(SALT_LEN as u64, |_| u64::MAX);
    let bytes = open(path, "open failed")?.take(most);
    salt_from(bytes).map_err(|error| open_failed("cannot read", path, &error))
}

/// `default_threads` returns the count of threads for `bytes` of input: one per
/// [`BYTES_PER_THREAD`], and at most [`DEFAULT_THREADS`]. `cores` asks the system for the count of
/// processors, only where the count can matter. An input of unknown size gets every core.
fn default_threads(bytes: Option<usize>, cores: impl FnOnce() -> usize) -> usize {
    match bytes.map(|bytes| bytes / BYTES_PER_THREAD) {
        Some(0 | 1) => 1,
        Some(shares) if shares >= DEFAULT_THREADS => DEFAULT_THREADS,
        Some(shares) => shares.min(cores()),
        None => cores(),
    }
}

/// `run` does what the command line asks for. `arguments` are the arguments that the option parser
/// read, and `rewritten` holds the pairs of the old form `+POS1 [-POS2]` among the arguments. The
/// message about a wrong command line ends with `hint`.
///
/// The order of the checks is the order of the reference, so a command line with two mistakes gets
/// the message about the same mistake.
fn run(
    cli: &Cli,
    program: &str,
    hint: &str,
    arguments: &[OsString],
    rewritten: &[RewrittenKey],
) -> Result<ExitCode, Failure> {
    let output = output_file(cli)?;
    let files = input_files(cli, hint)?;
    if let Some(message) = cli.incompatible() {
        return Err(Failure::Message(message));
    }
    let mut sizes = sizes::sizes(cli, program, hint, &files)?;
    let check = check_mode(cli)?;
    if let (Some(_), Some(extra)) = (check, files.get(1)) {
        let words = format!("extra operand {} not allowed with -c", named(extra));
        return Err(usage(hint, &words));
    }
    let separator = cli.separator().map_err(|words| usage(hint, &words))?;
    let choice = cli.choice(separator)?;
    let modes = choice.global.modes;
    let random_key = any_has(&choice.keys, Order::Random);
    // The reference keeps a file free for the source of the salt, also where no key reads the `-R`
    // of the command.
    let kept = usize::from(modes.random || random_key);
    sizes.batch = sizes.batch.keeping(kept);
    let months = modes.month || any_has(&choice.keys, Order::Month);
    // The reference reads the source of the salt before the inputs and the output.
    let random_salt = match modes.is_random() || random_key {
        true => random_salt(cli.random_source.as_deref())?,
        false => Default::default(),
    };
    let terminator = cli.terminator();

    // The reference opens every input before the first read, before the file of `-o` and before the
    // notes of `--debug`.
    let inputs: Vec<Input> = files
        .iter()
        .map(|file| look(file))
        .collect::<Result<_, _>>()?;
    let mut output = output::open(output)?;
    if cli.debug {
        debug::notes(program, &choice, arguments, rewritten);
    }
    // The month names set the locale of the whole process, so the locale comes before the threads.
    let locale = Locale::detect(months);
    let cores =
        || thread::available_parallelism().map_or(1, |count| count.get().min(DEFAULT_THREADS));
    let threads = cli.parallel.map_or_else(
        || default_threads(sizes.read, cores),
        |count| count.min(MOST_THREADS) as usize,
    );
    let run = Run {
        locale,
        random_salt,
    };
    let order = RunOrder::of(&run, &choice, terminator);
    let marks = cli.debug.then(|| Marks::of(&run, &choice));

    // The reference ignores a check beside `-m`.
    if let Some(check) = check.filter(|_| !cli.merge) {
        // The reference checks with a second thread for every `--parallel`.
        return checked(program, &inputs[0], &order, check, threads.max(2));
    }
    // A merge counts the open files, not the buffers. The reference sorts each of two buffers in
    // front of a merge, which shows only under an order that is not transitive.
    let external = cli.merge
        || match reached(&inputs, terminator, sizes.room) {
            Reached::OneBuffer => false,
            Reached::TwoBuffers => order.follows_the_cut(),
            Reached::Spills | Reached::Unknown => true,
        };
    // The reference starts the compress program once, also for a sort in memory.
    let compress = external::compressed(program, cli);
    let text = if external {
        let draw = marks.as_ref().map(marked);
        let print: Print = match &draw {
            Some(draw) => Some(draw),
            None => None,
        };
        let text = external::run(
            cli,
            &inputs,
            &mut output,
            &sizes,
            &order,
            threads,
            compress,
            print,
        )?;
        let Some(text) = text else {
            return Ok(ExitCode::SUCCESS);
        };
        text
    } else {
        read_files(&inputs, sizes.read, terminator, threads)?
    };
    output::write_sorted(
        &mut output,
        |sink| order.write_ordered(sink, &text, threads),
        terminator,
        marks.as_ref(),
    )?;
    Ok(ExitCode::SUCCESS)
}

/// `checked` answers the check of `input`: the status 1 for a line out of order, with a message for
/// [`Check::Report`]. A read that fails ends the check as the end of the file does, as in the
/// reference.
fn checked(
    program: &str,
    input: &Input,
    order: &RunOrder,
    check: Check,
    threads: usize,
) -> Result<ExitCode, Failure> {
    let file = name_of(input);
    let found = match (regular(input), input) {
        (Some((mut open, place)), _) if !place.is_empty() => {
            let found = order.first_disorder_of_file(&open, &place, threads);
            // The next reader of a standard input goes on behind the checked bytes.
            open.seek(SeekFrom::Start(place.end)).and(found)
        }
        (_, Input::Open(_, open)) => order.first_disorder(&**open),
        _ => order.first_disorder(open(file, "cannot read")?),
    };
    let Some(disorder) = found.unwrap_or(None) else {
        return Ok(ExitCode::SUCCESS);
    };
    if check == Check::Report {
        let line = value_in_a_message(&String::from_utf8_lossy(&disorder.line));
        let (file, number) = (named_in_a_message(file), disorder.number);
        say(program, &format!("{file}:{number}: disorder: {line}"));
    }
    Ok(ExitCode::from(1))
}

fn main() -> ExitCode {
    let called: Vec<OsString> = std::env::args_os().collect();
    let call = called.first().map_or(OsStr::new("snelsort"), |call| call);
    // The messages use the name of the called file, without the folder. The hint repeats the call.
    let program = Path::new(call).file_name().unwrap_or(call);
    let program = program.to_string_lossy().into_owned();
    let hint = format!(
        "Try '{} --help' for more information.",
        call.to_string_lossy()
    );
    let (arguments, rewritten) = rewrite_legacy_arguments(called);
    let cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => return ExitCode::from(refusal::report(&error, &program)),
    };
    let (words, status) = match run(&cli, &program, &hint, &arguments, &rewritten) {
        Ok(status) => return status,
        Err(Failure::Message(words)) => (words, 2),
        Err(Failure::Write(words)) => (words, 1),
    };
    say(&program, &words);
    ExitCode::from(status)
}

#[cfg(test)]
mod tests {
    use super::{BYTES_PER_THREAD, DEFAULT_THREADS, default_threads, number_of};

    #[test]
    fn a_run_starts_one_thread_per_share_of_the_input_up_to_the_cores_and_the_cap() {
        let share = BYTES_PER_THREAD;
        for (bytes, cores, threads) in [
            (Some(0), 8, 1),
            (Some(2 * share - 1), 8, 1),
            (Some(2 * share), 8, 2),
            (Some(7 * share), 8, 7),
            (Some(4 * share), 3, 3),
            (Some(8 * share), 1, DEFAULT_THREADS),
            (Some(80 * share), 8, DEFAULT_THREADS),
            (None, 3, 3),
        ] {
            assert_eq!(
                default_threads(bytes, || cores),
                threads,
                "{bytes:?} {cores}"
            );
        }
        default_threads(Some(share), || {
            panic!("one thread needs no count of the cores")
        });
    }

    #[test]
    fn a_name_that_is_a_number_becomes_the_shortest_text_of_the_number() {
        for (text, number) in [
            ("007", "7"),
            ("-0", "0"),
            ("+5", "5"),
            ("1.50", "1.5"),
            ("1e3", "1000"),
            ("-0.0", "-0"),
            ("18446744073709551616", "18446744073709552000"),
            ("1e400", "inf"),
            ("nan", "NaN"),
        ] {
            assert_eq!(number_of(text).as_deref(), Some(number), "{text}");
        }
        for text in ["", " ", "0x10", "1_000", "-y", "1e", ".", "1 "] {
            assert_eq!(number_of(text), None, "{text:?}");
        }
    }
}
