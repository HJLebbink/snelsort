//! The place of the result: the file of `-o`, or standard output.

use std::ffi::OsStr;
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use snelsort::extsort::Output;
use snelsort::textorder::Marks;

use crate::{Failure, named_in_a_message, open_failed, pipe, reason};

/// The words of a failed write that differ from the words of the system, from `UIoError` of
/// `src/lib/mods/error.rs` of `uucore` 0.10.0 (commit 28b6856d, MIT license).
const REASONS: [(ErrorKind, &str); 7] = [
    (ErrorKind::PermissionDenied, "Permission denied"),
    (ErrorKind::ConnectionReset, "Connection reset"),
    (ErrorKind::ConnectionAborted, "Connection aborted"),
    (ErrorKind::NotConnected, "Not connected"),
    (ErrorKind::WouldBlock, "Would block"),
    (ErrorKind::InvalidInput, "Invalid input"),
    (ErrorKind::TimedOut, "Timed out"),
];

/// `open` makes the file of `-o` before the sort, so a name that takes no file ends the run early.
/// None stands for standard output.
pub(crate) fn open(path: Option<&Path>) -> Result<Output, Failure> {
    let output = match path {
        None => Output::stdout(),
        Some(path) => Output::open(path)
            .map_err(|error| open_failed("open failed", path.as_os_str(), &error))?,
    };
    Ok(output.ending_at_a_closed_pipe(pipe::end()))
}

/// `write_reason` returns the text of `error`, the failure of a write to the result.
pub(crate) fn write_reason(error: &io::Error) -> String {
    let of_the_system = error.raw_os_error().is_some();
    let words = REASONS
        .iter()
        .find(|(kind, _)| of_the_system && *kind == error.kind());
    words.map_or_else(|| reason(error), |(_, words)| (*words).to_string())
}

/// `write_sorted` writes the result of `sort` to `output`, with the marks of `--debug` below each
/// line for `marks`. `sort` writes the lines to the given sink.
pub(crate) fn write_sorted(
    output: &mut Output,
    sort: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    terminator: u8,
    marks: Option<&Marks>,
) -> Result<(), Failure> {
    let written = match marks {
        None => sort(output).and_then(|()| output.flush()),
        Some(marks) => {
            let mut text = Vec::new();
            sort(&mut text)
                .and_then(|()| marks.write(output, &text, terminator))
                .and_then(|()| output.flush())
        }
    };
    written.map_err(|error| {
        let name = output
            .path()
            .map_or(OsStr::new("standard output"), Path::as_os_str);
        let name = named_in_a_message(name);
        Failure::Write(format!("write failed: {name}: {}", write_reason(&error)))
    })
}
