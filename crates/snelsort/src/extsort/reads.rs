//! One read of the reference, over any bytes that answer two questions.
//!
//! The reads follow `read_to_buffer` of `src/chunks.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT
//! license). The reference fills a buffer, and then looks at the terminators in the bytes behind
//! the last look. Two terminators end the read behind the last terminator, and the bytes behind go
//! to the next read. A buffer below the cap of the caller grows without a look, and a look with
//! fewer than two terminators makes the buffer 64 KiB longer. At the end of the inputs, one
//! terminator ends the read, because the last line of the last input needs no terminator.
//!
//! Three callers hand bytes to a [`Read`] through a [`View`]: the count of the buffers of a sort,
//! the reads of the runs, and the count of lines in the first chunk of a merge input.
//!
//! The terminator that the reference writes behind a last input without one stands behind the
//! last line, which ends a read without a terminator. A [`View`] leaves that byte out of the
//! count.

use memchr::{memchr, memrchr};

/// The bytes that a buffer of the reference grows by, `ALLOC_CHUNK_SIZE` of `chunks.rs`.
const GROW: usize = 64 * 1024;

/// The bytes of the first buffer of a read, `DEFAULT_BUF_SIZE` of `ext_sort/threaded.rs`.
pub(crate) const START: usize = 8 * 1024;

/// The reads of `read_write_loop` of `ext_sort/threaded.rs` in front of the first temporary file.
pub(crate) const READS: usize = 2;

/// The count of bytes of a read so far.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Held {
    /// The inputs have no byte more.
    End(usize),
    /// The inputs can have more bytes.
    More(usize),
}

/// The terminators that one look found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tail {
    /// The count of terminators, at most two.
    pub(crate) count: usize,
    /// The position of the last terminator.
    pub(crate) last: Option<usize>,
}

impl Tail {
    /// `of` looks at `read`, the bytes of a read so far, from the position `from` to the position
    /// `to`, or to the end of the bytes.
    pub(crate) fn of(read: &[u8], terminator: u8, from: usize, to: usize) -> Tail {
        let high = to.min(read.len());
        let low = from.min(high);
        let looked = &read[low..high];
        let (first, last) = (memchr(terminator, looked), memrchr(terminator, looked));
        Tail {
            count: usize::from(first.is_some()) + usize::from(first < last),
            last: last.map(|last| last + low),
        }
    }
}

/// The bytes of one read.
pub(crate) trait View {
    /// `held` returns the count of bytes of the read so far, and whether the inputs can have more
    /// bytes.
    fn held(&self) -> Held;

    /// `tail` looks for terminators from the position `from` to the position `to` of the read.
    fn tail(&self, from: usize, to: usize) -> Tail;
}

/// The bytes of a read in a buffer.
pub(crate) struct Buffer<'a> {
    pub(crate) read: &'a [u8],
    /// Whether the inputs have no byte more.
    pub(crate) spent: bool,
    /// 1 for a last byte that is the terminator behind the last input
    /// ([`Feeder::unplaced`](crate::extsort::feeder::Feeder::unplaced)).
    pub(crate) unplaced: usize,
    pub(crate) terminator: u8,
}

impl View for Buffer<'_> {
    fn held(&self) -> Held {
        match self.spent {
            true => Held::End(self.read.len() - self.unplaced),
            false => Held::More(self.read.len()),
        }
    }

    fn tail(&self, from: usize, to: usize) -> Tail {
        Tail::of(self.read, self.terminator, from, to)
    }
}

/// The answer of one look.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Stepping {
    /// The caller fills the buffer up to [`Read::room`] bytes and looks again.
    More,
    /// The inputs ended in the buffer. `cut` stands behind the last whole line, or is None for a
    /// read without a whole line.
    Ended { cut: Option<usize> },
    /// The buffer is full, and the read ends at `cut`.
    Full { cut: usize },
}

/// One read of the reference.
pub(crate) struct Read {
    /// The length that the buffer reaches without a look.
    cap: Option<usize>,
    /// The bytes that the read in front left in the buffer.
    behind: usize,
    /// The length of the buffer.
    len: usize,
    /// The end of the last look.
    looked: usize,
    /// Whether a look found one terminator.
    found: bool,
}

impl Read {
    /// `new` starts a read with a buffer of `start` bytes, which holds `behind` bytes of the read
    /// in front. The first reads of the reference name a `cap`.
    pub(crate) fn new(cap: Option<usize>, start: usize, behind: usize) -> Read {
        Read {
            cap,
            behind,
            len: start.max(behind),
            looked: 0,
            found: false,
        }
    }

    /// `room` returns the length of the buffer.
    pub(crate) const fn room(&self) -> usize {
        self.len
    }

    /// `carried` returns the bytes that the read in front left in the buffer.
    pub(crate) const fn carried(&self) -> usize {
        self.behind
    }

    /// `look` returns the state of the read for the bytes of `view`. The reference looks only at
    /// a full buffer, and at the end of the inputs.
    pub(crate) fn look(&mut self, view: &impl View) -> Stepping {
        let (end, more) = match view.held() {
            Held::End(end) => (end, false),
            Held::More(end) => (end, true),
        };
        if end < self.len {
            if more {
                return Stepping::More;
            }
            let last = view.tail(0, self.len).last;
            return Stepping::Ended {
                cut: last.map(|last| last + 1),
            };
        }
        // Below the cap, the buffer grows without a look.
        if self.cap.is_none_or(|cap| cap <= self.len) {
            let tail = view.tail(self.looked, self.len);
            self.looked = self.len;
            if let Some(last) = tail.last {
                if self.found || tail.count > 1 {
                    return Stepping::Full { cut: last + 1 };
                }
                self.found = true;
            }
        }
        // The buffer also grows past the cap.
        self.len += GROW;
        Stepping::More
    }
}
