//! The merge of `-m`, and the sort of inputs that need more than one buffer of the reference. The
//! runs, the temporary files and the merges stand in `snelsort::extsort`.

use std::ffi::OsString;
use std::path::PathBuf;

use snelsort::extsort::{Budget, Error, Input, Output, Print, Scratch};
use snelsort::textorder::RunOrder;
use snelsort::textorder::quote::named;

use crate::cli::Cli;
use crate::output::write_reason;
use crate::sizes::Sizes;
use crate::{Failure, open_failed, reason, say, value_in_a_message};

/// `run` merges `inputs`, or sorts `inputs` through runs, and writes the result to `output`. A sort
/// that needs no runs writes nothing and returns the text of the inputs, for a sort in memory.
///
/// `print` writes one line of a merge with the marks of `--debug`. `compress` is the answer of
/// [`compressed`].
#[allow(
    clippy::too_many_arguments,
    reason = "a run needs the inputs, the output, the order, the sizes and the temporary files"
)]
pub(crate) fn run(
    cli: &Cli,
    inputs: &[Input],
    output: &mut Output,
    sizes: &Sizes,
    order: &RunOrder,
    threads: usize,
    compress: Option<OsString>,
    print: Print<'_>,
) -> Result<Option<Vec<u8>>, Failure> {
    let mut scratch = Scratch::new(folder(cli));
    if let Some(program) = compress {
        scratch = scratch.compressing(program);
    }
    let merging = order.merging(print, threads);
    if cli.merge {
        return snelsort::extsort::merge(inputs, output, &merging, sizes.batch, &scratch)
            .map(|()| None)
            .map_err(failure);
    }
    snelsort::extsort::sort(
        inputs,
        output,
        &merging,
        Budget::new(sizes.room),
        sizes.batch,
        &scratch,
        order.run_sort(),
        Some(order.hand_back()),
    )
    .map_err(failure)
}

/// `compressed` returns the program that compresses the temporary files. A sort starts the program
/// once to see whether the program runs, and goes on without compression when the start fails. A
/// merge makes no such test, as in the reference.
pub(crate) fn compressed(program: &str, cli: &Cli) -> Option<OsString> {
    let named = cli.compress_program.as_deref()?;
    let compress = OsString::from(named);
    if cli.merge {
        return Some(compress);
    }
    match snelsort::extsort::probe(&compress) {
        Ok(()) => Some(compress),
        Err(error) => {
            // The reference writes the message without the message formatter.
            say(program, &not_started(named, &error));
            None
        }
    }
}

/// `not_started` returns the message about a compress program that does not start.
fn not_started(program: &str, error: &std::io::Error) -> String {
    format!(
        "could not run compress program '{program}': {}",
        reason(error)
    )
}

/// `folder` returns the folder of the temporary files: the last `-T`, or the folder of the system.
/// An empty name stands for the current folder.
fn folder(cli: &Cli) -> PathBuf {
    let named = cli.temporary_directories.last();
    named.map_or_else(std::env::temp_dir, PathBuf::from)
}

/// `failure` returns the message of the reference for a failure of `snelsort::extsort`. The
/// reference names no input and no output in the messages about a read and a write of a merge and of
/// an external sort.
fn failure(error: Error) -> Failure {
    Failure::Message(match error {
        Error::Open { path, source } => {
            return open_failed("cannot read", path.as_os_str(), &source);
        }
        Error::Write(source) => {
            return Failure::Write(format!("write failed: {}", write_reason(&source)));
        }
        Error::Read(source) => source.to_string(),
        Error::TemporaryFolder { parent, .. } => {
            format!(
                "cannot create temporary file in {}:",
                named(parent.as_os_str())
            )
        }
        Error::TemporaryFile(source) => {
            format!("failed to open temporary file: {}", reason(&source))
        }
        Error::CompressStart { program, source } => {
            not_started(&value_in_a_message(&program.to_string_lossy()), &source)
        }
        Error::CompressExit { program } => format!("{} terminated abnormally", named(&program)),
    })
}
