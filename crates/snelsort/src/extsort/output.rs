//! The output of a merge or of a sort.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The most bytes of one write. For a write of 2 MB or more, Linux asks for blocks of memory of
/// 2 MB. When no such block is free, Linux first moves other memory out of the way, and the write
/// takes up to ten times as long.
const WRITTEN_AT_ONCE: usize = 256 * 1024;

/// `at_once` returns the start of `buffer` that one write takes.
pub(crate) fn at_once(buffer: &[u8]) -> &[u8] {
    &buffer[..buffer.len().min(WRITTEN_AT_ONCE)]
}

/// The output of a merge or of a sort: an open file, or standard output.
///
/// An output file can be an input too, so the file keeps the old content until the first byte of
/// the result.
#[derive(Debug)]
pub struct Output {
    /// The output file, or None for standard output.
    file: Option<(PathBuf, File)>,
    /// Whether the output file lost the old content.
    emptied: bool,
    /// The end of the program at a pipe without a reader, or None for a failed write.
    closed_pipe: Option<fn() -> !>,
}

impl Output {
    /// `stdout` returns standard output.
    #[must_use]
    pub fn stdout() -> Output {
        Output {
            file: None,
            emptied: false,
            closed_pipe: None,
        }
    }

    /// `open` opens the file at `path`, or makes the file.
    ///
    /// # Errors
    ///
    /// The error of the system for a path that takes no file.
    pub fn open(path: &Path) -> io::Result<Output> {
        let mut options = OpenOptions::new();
        let file = options
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        Ok(Output {
            file: Some((path.to_path_buf(), file)),
            emptied: false,
            closed_pipe: None,
        })
    }

    /// `ending_at_a_closed_pipe` returns the output with the function `end`, which a write to a
    /// pipe without a reader calls. The signal of such a write ends most programs. A Rust program
    /// ignores the signal and gets a failed write.
    #[must_use]
    pub fn ending_at_a_closed_pipe(mut self, end: Option<fn() -> !>) -> Output {
        self.closed_pipe = end;
        self
    }

    /// `path` returns the path of the output file, or None for standard output.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.file.as_ref().map(|(path, _)| path.as_path())
    }

    /// `empty` removes the old content of the output file, once. As the reference, the call drops
    /// the answer: a device such as `/dev/null` cannot be emptied, and takes the bytes.
    pub(crate) fn empty(&mut self) {
        if let Some((_, file)) = &self.file
            && !std::mem::replace(&mut self.emptied, true)
        {
            let _ = file.set_len(0);
        }
    }

    /// `answered` returns `answer`, the answer of the system to a write, where the program goes on.
    fn answered<T>(&self, answer: io::Result<T>) -> io::Result<T> {
        if let (Err(error), Some(end)) = (&answer, self.closed_pipe)
            && error.kind() == ErrorKind::BrokenPipe
        {
            end()
        }
        answer
    }
}

impl Write for Output {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if !buffer.is_empty() {
            self.empty();
        }
        let start = at_once(buffer);
        let written = match &mut self.file {
            Some((_, file)) => file.write(start),
            None => io::stdout().write(start),
        };
        self.answered(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = match &mut self.file {
            Some((_, file)) => file.flush(),
            None => io::stdout().flush(),
        };
        self.answered(flushed)
    }
}

#[cfg(test)]
mod tests {
    use super::{Output, WRITTEN_AT_ONCE};
    use crate::extsort::merge::Bytes;
    use std::fs::{self, File};
    use std::io::Write;

    use snelsort_testkit::Folder;

    /// Every write to a file stays short, and the file still gets the whole text.
    #[test]
    fn a_long_text_goes_to_a_file_in_short_writes() {
        let folder = Folder::new(&std::env::temp_dir(), "short-writes");
        let path = folder.path().join("text");
        let text: Vec<u8> = (0..=u8::MAX)
            .cycle()
            .take(3 * WRITTEN_AT_ONCE + 7)
            .collect();
        let mut output = Output::open(&path).unwrap();
        assert_eq!(WRITTEN_AT_ONCE, output.write(&text).unwrap());
        output.write_all(&text[WRITTEN_AT_ONCE..]).unwrap();
        assert!(fs::read(&path).unwrap() == text);

        let mut temporary = Bytes::File(File::create(&path).unwrap());
        assert_eq!(WRITTEN_AT_ONCE, temporary.write(&text).unwrap());
        temporary.write_all(&text[WRITTEN_AT_ONCE..]).unwrap();
        assert!(fs::read(&path).unwrap() == text);
    }
}
