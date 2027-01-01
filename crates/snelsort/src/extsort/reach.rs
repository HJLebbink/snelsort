//! The count of buffers that the reads of the reference cut the inputs into.
//!
//! The reference asks for the folder of the temporary files when the first two reads both fill
//! the buffer. Where the inputs end in the first two reads, the reference writes no file and
//! never asks for the folder, also for a `-T` that names no folder. So the count decides the
//! status and the messages of a run.
//!
//! [`reached`] runs the two reads of `read_write_loop` of `src/ext_sort/threaded.rs` of `uu_sort`
//! 0.10.0 (commit 28b6856d, MIT license) over the files of the inputs, with the reads of
//! [`crate::extsort::reads`]. The stream is the inputs one behind the other, with a terminator
//! behind each input that has bytes and ends without one. Such a terminator fills a byte of a
//! buffer. The stream leaves out the terminator behind the last input, because the last line ends a
//! read without one.

use std::fs::{File, metadata};
#[cfg(unix)]
use std::io;
use std::io::Seek;
use std::ops::Range;
#[cfg(unix)]
use std::os::fd::AsFd;

use crate::strsort::file::read_at;
use memchr::memrchr_iter;

use crate::extsort::Input;
use crate::extsort::reads::{Held, Read as Reading, START, Stepping, Tail, View};

/// The largest buffer, the cap of `reader_writer` of `ext_sort/threaded.rs`.
const MOST: usize = 512 * 1024 * 1024;

/// The bytes of one read of a look at a file.
const WINDOW: usize = 8 * 1024;

/// The count of buffers of the inputs. The reference sorts one or two buffers in memory, and
/// three or more through temporary files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reached {
    /// The inputs end in the first read.
    OneBuffer,
    /// The inputs end in the second read.
    TwoBuffers,
    /// Both reads fill the buffer, and the reference asks for the folder of the temporary files.
    Spills,
    /// The size of an input is not known in front of the read, as for a pipe.
    Unknown,
}

/// One input in the stream.
struct Part {
    file: File,
    /// The bytes of the file in front of the input. A program in front of the run can take the
    /// first bytes of standard input.
    skipped: u64,
    /// The place of the first byte in the stream.
    start: usize,
    /// The count of bytes of the input.
    bytes: usize,
    /// Whether the reference writes a terminator between the input and the next input.
    inserted: bool,
}

/// The stream of bytes that the reference reads.
struct Stream {
    parts: Vec<Part>,
    terminator: u8,
    /// The count of bytes of the stream, with every written terminator.
    whole: usize,
    /// The place of the first byte of the buffer of the read. A look names places in the buffer.
    base: usize,
}

/// `buffer` returns the most bytes of one buffer of the reference, for a size of `bytes`.
///
/// ```
/// use snelsort::extsort::buffer;
///
/// assert_eq!(buffer(1024), 1024);
/// // A size above 512 MiB is two buffers.
/// assert_eq!(buffer(1024 * 1024 * 1024), 512 * 1024 * 1024);
/// ```
#[must_use]
#[inline]
pub const fn buffer(bytes: usize) -> usize {
    if bytes > MOST { bytes / 2 } else { bytes }
}

/// `reached` returns the count of buffers of `inputs`, read in buffers of at most `buffer` bytes.
/// A pipe, and a file that reports a wrong size, such as a file of `/proc`, give
/// [`Reached::Unknown`].
///
/// ```
/// use snelsort::extsort::{Reached, reached};
///
/// assert_eq!(reached(&[], b'\n', 8 * 1024), Reached::OneBuffer);
/// ```
#[must_use]
pub fn reached(inputs: &[Input], terminator: u8, buffer: usize) -> Reached {
    let Some(mut stream) = stream_of(inputs, terminator) else {
        return Reached::Unknown;
    };
    // The open line of a read stands in front of the buffer of the next read.
    let mut behind = 0;
    // The two reads of the reference in front of the first temporary file.
    for ended in [Reached::OneBuffer, Reached::TwoBuffers] {
        let mut read = Reading::new(Some(buffer), buffer.min(START), behind);
        let cut = loop {
            match read.look(&stream) {
                Stepping::More => {}
                Stepping::Ended { .. } => return ended,
                Stepping::Full { cut } => break cut,
            }
        };
        behind = read.room() - cut;
        stream.base += cut;
    }
    Reached::Spills
}

/// `regular` returns the regular file of `input` and the place of the bytes that a read returns, or
/// None for an input that is no regular file. Standard input is one where a shell put a file there.
///
/// The file moves with standard input, so a look at the bytes takes `read_at`, which moves no file.
#[must_use]
pub fn regular(input: &Input) -> Option<(File, Range<u64>)> {
    let mut file = match input {
        #[cfg(unix)]
        Input::Stdin => File::from(io::stdin().as_fd().try_clone_to_owned().ok()?),
        #[cfg(not(unix))]
        Input::Stdin => return None,
        // The open of a named pipe waits for a writer.
        Input::Path(path) if metadata(path).ok()?.is_file() => File::open(path).ok()?,
        Input::Path(_) | Input::Open(..) => return None,
    };
    let meta = file.metadata().ok().filter(|meta| meta.is_file())?;
    let place = file.stream_position().ok()?..meta.len();
    Some((file, place))
}

/// `stream_of` returns the stream of `inputs`, or None for an input that is no file with a known
/// size.
fn stream_of(inputs: &[Input], terminator: u8) -> Option<Stream> {
    let mut parts = Vec::with_capacity(inputs.len());
    let mut start = 0;
    // The first read of standard input takes every byte.
    let mut taken = false;
    for (number, input) in inputs.iter().enumerate() {
        let (file, place) = regular(input)?;
        let again = matches!(input, Input::Stdin) && std::mem::replace(&mut taken, true);
        let left = if again {
            0
        } else {
            place.end.saturating_sub(place.start)
        };
        let bytes = usize::try_from(left).ok()?;
        // The last byte, and room for a byte behind the reported end. A file of `/proc` reports a
        // size of zero, and a file of `/sys` can report too many bytes.
        let (mut last, wanted) = ([0; 2], usize::from(bytes > 0));
        if read_at(&file, &mut last, place.end - wanted as u64).ok()? != wanted {
            return None;
        }
        let inserted = bytes > 0 && last[0] != terminator && number + 1 < inputs.len();
        parts.push(Part {
            file,
            skipped: place.start,
            start,
            bytes,
            inserted,
        });
        start += bytes + usize::from(inserted);
    }
    Some(Stream {
        parts,
        terminator,
        whole: start,
        base: 0,
    })
}

impl View for Stream {
    fn held(&self) -> Held {
        Held::End(self.whole.saturating_sub(self.base))
    }

    fn tail(&self, from: usize, to: usize) -> Tail {
        let low = self.base + from;
        let mut top = (self.base + to).min(self.whole);
        let (mut count, mut last) = (0, None);
        for part in self.parts.iter().rev() {
            if top <= low || count == 2 {
                break;
            }
            let behind = part.start + part.bytes;
            if part.inserted && (low..top).contains(&behind) {
                count += 1;
                last = Some(behind);
            }
            let bottom = low.max(part.start);
            if top.min(behind) > bottom {
                let found = part.scan(self.terminator, bottom, top.min(behind));
                count = (count + found.0).min(2);
                last = last.or(found.1);
            }
            top = top.min(part.start);
        }
        Tail {
            count,
            last: last.map(|last| last - self.base),
        }
    }
}

impl Part {
    /// `scan` looks at the bytes of the input from the place `high` of the stream back to the
    /// place `low`, and returns the count of terminators, at most two, and the place of the last
    /// terminator.
    fn scan(&self, terminator: u8, low: usize, high: usize) -> (usize, Option<usize>) {
        let (mut count, mut last) = (0, None);
        let mut top = high;
        while top > low && count < 2 {
            let bottom = top.saturating_sub(WINDOW).max(low);
            let mut read = vec![0; top - bottom];
            let place = self.skipped + (bottom - self.start) as u64;
            if read_at(&self.file, &mut read, place).is_err() {
                break;
            }
            for found in memrchr_iter(terminator, &read).take(2 - count) {
                count += 1;
                last = last.or(Some(bottom + found));
            }
            top = bottom;
        }
        (count, last)
    }
}
