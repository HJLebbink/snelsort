//! The merge of sorted files, and the sort of more data than memory holds.
//!
//! [`merge()`] writes the lines of inputs in order as one output in order. The merge never sorts:
//! for inputs out of order, the merge takes each next line as `sort` of uutils does. At most one
//! batch of inputs is open, and a merge of more inputs writes temporary files.
//!
//! [`sort`] reads the inputs in runs of the size of the budget, sorts each run with the sort of
//! the caller, writes the runs to temporary files, and merges the files. A compress program can
//! write and read the temporary files.
//!
//! [`buffer_bytes`], [`buffer`] and [`reached`] answer two questions of the reference in front of
//! a read: the size of a run without a named size, and the count of buffers of the inputs, which
//! decides whether a sort asks for the folder of the temporary files.
//!
//! The module knows the terminator of a line and `-u`, and no other option of `sort`. The
//! caller hands in the compare of two lines and the function that builds the key of a line. The
//! compare is a generic parameter, so a compare of bytes costs no call through a pointer.
//!
//! The merge, the runs and the temporary files follow `merge.rs`, `chunks.rs`, `tmp_dir.rs` and
//! `ext_sort/threaded.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license).

mod ahead;
mod compress;
mod cursor;
mod feeder;
mod heap;
mod hint;
mod merge;
mod output;
mod pair;
mod ranges;
mod reach;
mod reads;
mod run;
mod temp;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

pub use compress::probe;
pub use hint::{buffer_bytes, memory_bytes};
pub use merge::run as merge;
pub use output::Output;
pub use reach::{Reached, buffer, reached, regular};
pub use run::sort;
pub use temp::{descriptor_limit, remove_temporary_files};

/// The folder of the temporary files, and the compress program.
#[derive(Clone, Debug)]
pub struct Scratch {
    folder: PathBuf,
    compress_program: Option<OsString>,
}

impl Scratch {
    /// `new` returns the scratch of `folder`, which can be missing until the first file.
    #[must_use]
    pub fn new(folder: PathBuf) -> Scratch {
        Scratch {
            folder,
            compress_program: None,
        }
    }

    /// `compressing` returns the scratch with the compress `program`. The program writes a file
    /// from standard input, and `PROG -d` reads the file.
    #[must_use]
    pub fn compressing(mut self, program: OsString) -> Scratch {
        self.compress_program = Some(program);
        self
    }
}

/// The format of the lines.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    /// The byte that ends a line: the newline, or the zero byte of `-z`.
    pub terminator: u8,
    /// `-u`: only the first line of each group of equal lines stays.
    pub unique: bool,
}

/// The function that appends the key of a line to a key buffer, or None for an order without
/// keys. The threads that read the inputs share the function, and a thread that waits for the
/// bytes of an input can outlive a failed merge.
///
/// With a function, the thread that reads an input builds the key of each line once, and
/// `compare` gets two keys. So a collation costs one key for a line, and not one key for each
/// compare of the heap. Without a function, `compare` gets two lines.
pub type Key = Option<Arc<dyn Fn(&[u8], &mut Vec<u8>) + Send + Sync>>;

/// The function of a [`Key`], as a cursor holds the function.
pub(crate) type Build<'a> = Option<&'a (dyn Fn(&[u8], &mut Vec<u8>) + Send + Sync)>;

/// The function that writes one line of a merge, or None for the line with the terminator.
/// `--debug` writes a line with the marks through the function.
pub type Print<'a> = Option<&'a (dyn Fn(&mut dyn Write, &[u8]) -> io::Result<()> + Sync)>;

/// The test whether a text of whole lines holds a line of [`ByPairs`].
pub type Names = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// The lines whose place depends on the pairs that a sort or a merge compares: no order of all
/// lines holds the answers of the compare.
#[derive(Clone)]
pub enum ByPairs {
    /// No line, for a compare that is transitive for all lines. Several threads merge plain files.
    NoLine,
    /// The lines that the test names. Several threads merge plain files up to the first such line.
    Named(Names),
    /// Every line. One thread merges files.
    EveryLine,
}

impl ByPairs {
    /// `holds` tells whether the lines of `text` hold a line whose place depends on the pairs.
    pub(crate) fn holds(&self, text: &[u8]) -> bool {
        match self {
            ByPairs::NoLine => false,
            ByPairs::Named(names) => names(text),
            ByPairs::EveryLine => true,
        }
    }
}

/// The order of the lines, and the write of a line.
pub struct Merging<'a, C> {
    pub format: Format,
    /// The order of two keys of `key`, or of two lines without `key`.
    pub compare: C,
    /// The key of a line. A caller that also sorts runs builds the keys of a run with the same
    /// function.
    pub key: Key,
    pub print: Print<'a>,
    pub by_pairs: ByPairs,
    /// The most threads that merge plain files or the two runs of a sort in memory.
    pub threads: usize,
}

/// An input of a merge or of a sort.
#[derive(Clone, Debug)]
pub enum Input {
    Path(PathBuf),
    /// Standard input, for at most one input.
    Stdin,
    /// An open file with the path, such as a named pipe. A second open of a pipe waits for a second
    /// writer.
    Open(PathBuf, Arc<File>),
}

/// The count of inputs that a merge holds open.
#[derive(Clone, Copy, Debug, Default)]
pub struct Batch {
    /// The named count. Without a count, a merge takes the batch of the reference: a quarter of the
    /// limit of file descriptors, from 32 to 256, and 64 without a known limit.
    count: Option<usize>,
    /// The files that a merge leaves free beside the files of every merge.
    kept: usize,
}

impl Batch {
    /// The smallest batch.
    const MIN: usize = 2;

    /// `new` returns the batch of `count` inputs, or None for a count below 2, which the reference
    /// refuses with a message.
    #[must_use]
    pub const fn new(count: usize) -> Option<Batch> {
        match count < Self::MIN {
            true => None,
            false => Some(Batch {
                count: Some(count),
                kept: 0,
            }),
        }
    }

    /// `keeping` returns the batch of a merge that leaves `files` files more free. The reference
    /// leaves one file free for the source of the salt of `-R`.
    #[must_use]
    pub const fn keeping(self, files: usize) -> Batch {
        Batch {
            kept: files,
            ..self
        }
    }

    /// `count` returns the batch of a merge: at most the count of files that the process can open,
    /// as `effective_merge_batch_size` of the reference.
    pub(crate) fn count(self) -> usize {
        let of_the_limit = || descriptor_limit().map_or(64, |limit| (limit / 4).clamp(32, 256));
        let wanted = self.count.unwrap_or_else(of_the_limit);
        let free = temp::free_files(temp::RESERVED + self.kept).unwrap_or(wanted);
        wanted.min(free).max(Self::MIN)
    }
}

/// The bytes of line text of one run of a sort.
#[derive(Clone, Copy, Debug)]
pub struct Budget(usize);

impl Budget {
    /// The largest budget: the largest automatic size of the reference. The positions of the
    /// lines of a run have 32 bits.
    const MAX: usize = 1 << 30;

    /// `new` returns the budget of `bytes`, at most 1 GiB. A run grows past the budget for a line
    /// longer than the budget.
    #[must_use]
    pub fn new(bytes: usize) -> Budget {
        Budget(bytes.min(Self::MAX))
    }

    /// `get` returns the bytes of the budget.
    pub(crate) const fn get(self) -> usize {
        self.0
    }
}

/// A failure of a merge or of a sort.
#[derive(Debug)]
pub enum Error {
    /// The input at `path` cannot be opened.
    Open { path: PathBuf, source: io::Error },
    /// A failed read of an input or of a temporary file.
    Read(io::Error),
    /// A failed write of the output or of a temporary file.
    Write(io::Error),
    /// A temporary file cannot be made or opened.
    TemporaryFile(io::Error),
    /// No temporary folder can be made in the folder `parent` of the caller.
    TemporaryFolder { parent: PathBuf, source: io::Error },
    /// The compress program cannot start.
    CompressStart {
        program: OsString,
        source: io::Error,
    },
    /// The compress program ended with a failure status.
    CompressExit { program: OsString },
}

/// The longest input that [`sort`] hands back unsorted, in buffers of the reads of the
/// reference. The reference sorts an input of one buffer once, and sorts each of two buffers in
/// front of a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandBack {
    /// An input of one buffer, for an order that is not transitive: the output of such a sort
    /// depends on the end of a buffer.
    OneBuffer,
    /// An input of one or two buffers, for every other order. An input of two buffers with a line
    /// of [`Merging::by_pairs`] is not handed back.
    TwoBuffers,
}
