//! The compress program of the temporary files.
//!
//! The program writes a temporary file from standard input, and `PROG -d` reads the file, as
//! `WriteableCompressedTmpFile` and `ClosedCompressedTmpFile` of `src/merge.rs` of `uu_sort`
//! 0.10.0 (commit 28b6856d, MIT license). The program has the standard error of the caller.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::extsort::{Error, temp};

/// `compressed` starts `program` with `file` as the output, and returns the pipe to write to, and
/// the process.
pub(crate) fn compressed(program: &OsStr, file: File) -> Result<(ChildStdin, Child), Error> {
    let mut command = Command::new(program);
    let mut child = started(program, command.stdin(Stdio::piped()).stdout(file))?;
    let stdin = child.stdin.take().expect("a piped standard input");
    Ok((stdin, child))
}

/// `decompressed` starts `program -d` with the file at `path` as the input, and returns the pipe
/// to read from, and the process.
pub(crate) fn decompressed(program: &OsStr, path: &Path) -> Result<(ChildStdout, Child), Error> {
    let file = temp::open(path)?;
    let mut command = Command::new(program);
    let mut child = started(
        program,
        command.arg("-d").stdin(file).stdout(Stdio::piped()),
    )?;
    let stdout = child.stdout.take().expect("a piped standard output");
    Ok((stdout, child))
}

/// `probe` starts the compress `program` without input and output, and ends the process. The
/// reference warns and sorts without compression for a program that does not start.
///
/// # Errors
///
/// The error of the system for a program that does not start.
pub fn probe(program: &OsStr) -> io::Result<()> {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let mut child = command.stderr(Stdio::null()).spawn()?;
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

/// `started` starts `command`, the command of `program`.
fn started(program: &OsStr, command: &mut Command) -> Result<Child, Error> {
    command.spawn().map_err(|source| Error::CompressStart {
        program: program.to_owned(),
        source,
    })
}
