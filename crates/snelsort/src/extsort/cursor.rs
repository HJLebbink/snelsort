//! The cursors of a merge: one input, one line at a time.
//!
//! A merge compares the lines that the cursors stand on, and steps one cursor at a time. No
//! cursor copies a line. For an order with keys, a cursor holds the key of the line: the key is
//! built once for a line, and the heap of a merge compares the line at every level.

use memchr::memchr_iter;

use crate::extsort::feeder::{Feeder, Prepared, READ, Source};
use crate::extsort::{Build, Error};

/// One input of a merge. A cursor counts the lines that a merge may still take, the line of the
/// cursor among the lines. The count is [`usize::MAX`] for an input without a failed read.
pub(crate) trait Cursor {
    /// `current` returns the line of the cursor. The cursor is not done.
    fn current(&self) -> &[u8];

    /// `ordered` returns the bytes that the merge compares: the key of the line, or the line for
    /// an order without keys.
    fn ordered(&self) -> &[u8];

    /// `written` returns the line with the terminator.
    fn written(&self) -> &[u8];

    /// `advance` steps to the next line.
    fn advance(&mut self) -> Result<(), Error>;

    /// `locate` puts the cursor on the next line, with a read where the line needs one. A merge
    /// calls `locate` once for each cursor in front of the first compare.
    fn locate(&mut self) -> Result<(), Error>;

    /// `done` tells whether the cursor has no line left.
    fn done(&self) -> bool;

    /// `cap` ends the cursor after `lines` more lines, the line of the cursor among the lines.
    fn cap(&mut self, lines: usize);
}

/// A cursor that reads a file, a pipe or standard input on the thread of the merge.
pub(crate) struct FileCursor<'key> {
    feeder: Feeder,
    buffer: Vec<u8>,
    /// The start of the line.
    start: usize,
    /// The place of the terminator behind the line.
    line: usize,
    /// The count of read bytes of the buffer.
    end: usize,
    /// The end of each line of the buffer, found by one search over a read.
    bounds: Vec<usize>,
    /// The place of the line in `bounds`.
    index: usize,
    /// The count of lines that the merge may still take.
    left: usize,
    terminator: u8,
    /// The key of the line.
    key: Vec<u8>,
    build: Build<'key>,
}

impl<'key> FileCursor<'key> {
    /// `open` opens `source` without a read. The compress program of the source starts, so the
    /// programs of all cursors of a merge run at the same time.
    pub(crate) fn open(
        source: &Source,
        terminator: u8,
        build: Build<'key>,
    ) -> Result<FileCursor<'key>, Error> {
        let mut cursor = FileCursor {
            feeder: Feeder::new(vec![source.clone()], terminator),
            buffer: vec![0; READ],
            start: 0,
            line: 0,
            end: 0,
            bounds: Vec::new(),
            index: 0,
            left: usize::MAX,
            terminator,
            key: Vec::new(),
            build,
        };
        cursor.feeder.open_next()?;
        Ok(cursor)
    }

    /// `hold_key` builds the key of the line, for an order with keys.
    #[inline(never)]
    fn hold_key(&mut self) {
        if let Some(build) = self.build {
            self.key.clear();
            build(&self.buffer[self.start..self.line], &mut self.key);
        }
    }

    /// `reach` reads until the buffer holds the end of the next line.
    #[inline(never)]
    fn reach(&mut self) -> Result<(), Error> {
        loop {
            if let Some(&line) = self.bounds.get(self.index) {
                self.line = line;
                self.hold_key();
                return Ok(());
            }
            if self.feeder.ended() {
                if self.start == self.end {
                    self.left = 0;
                    return Ok(());
                }
                // The last line of an input can stand without a terminator.
                self.buffer.truncate(self.end);
                self.buffer.push(self.terminator);
                self.bounds.push(self.end);
                self.end += 1;
                continue;
            }
            if self.start == 0 && self.end > 0 {
                // Only a line that fills the buffer makes the buffer longer.
                let longer = 2 * self.buffer.len();
                self.buffer.resize(longer, 0);
            } else {
                // The start of an open line moves to the front of the buffer.
                self.buffer.copy_within(self.start..self.end, 0);
                (self.start, self.end) = (0, self.end - self.start);
            }
            self.feeder.begin_read();
            self.end = self.feeder.fill(&mut self.buffer, self.end)?;
            self.bounds.clear();
            let read = &self.buffer[..self.end];
            self.bounds.extend(memchr_iter(self.terminator, read));
            self.index = 0;
        }
    }
}

impl Cursor for FileCursor<'_> {
    #[inline]
    fn current(&self) -> &[u8] {
        &self.buffer[self.start..self.line]
    }

    #[inline]
    fn ordered(&self) -> &[u8] {
        match self.build {
            Some(_) => &self.key,
            None => self.current(),
        }
    }

    #[inline]
    fn written(&self) -> &[u8] {
        &self.buffer[self.start..=self.line]
    }

    /// The found ends of the lines name the next line of a buffer. Only the last line of a
    /// buffer needs the read of [`FileCursor::reach`].
    #[inline]
    fn locate(&mut self) -> Result<(), Error> {
        if let Some(&line) = self.bounds.get(self.index) {
            self.line = line;
            if self.build.is_some() {
                self.hold_key();
            }
            return Ok(());
        }
        self.reach()
    }

    #[inline]
    fn advance(&mut self) -> Result<(), Error> {
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            return Ok(());
        }
        self.start = self.line + 1;
        self.index += 1;
        self.locate()
    }

    fn done(&self) -> bool {
        self.left == 0
    }

    fn cap(&mut self, lines: usize) {
        self.left = self.left.min(lines);
    }
}

/// The function that returns the next buffer of an input, or None at the end of the input.
pub(crate) type Next<'input> = Box<dyn FnMut() -> Result<Option<Prepared>, Error> + 'input>;

/// A cursor over buffers with the lines and the keys. The cursor takes the next buffer behind the
/// last line of a buffer.
pub(crate) struct AheadCursor<'input> {
    next: Next<'input>,
    /// The buffer of the line.
    held: Prepared,
    /// The place of the line in `held`.
    index: usize,
    /// The count of lines that the merge may still take.
    left: usize,
}

impl<'input> AheadCursor<'input> {
    /// `new` returns the cursor in front of the first buffer of `next`.
    pub(crate) fn new(next: Next<'input>) -> AheadCursor<'input> {
        AheadCursor {
            next,
            held: Prepared::default(),
            index: 0,
            left: usize::MAX,
        }
    }
}

impl Cursor for AheadCursor<'_> {
    #[inline]
    fn current(&self) -> &[u8] {
        self.held.line(self.index)
    }

    #[inline]
    fn ordered(&self) -> &[u8] {
        self.held.ordered(self.index)
    }

    #[inline]
    fn written(&self) -> &[u8] {
        self.held.written(self.index)
    }

    #[inline]
    fn advance(&mut self) -> Result<(), Error> {
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            return Ok(());
        }
        self.index += 1;
        if self.index < self.held.lines() {
            return Ok(());
        }
        self.locate()
    }

    /// `locate` waits for the next buffer of the input.
    #[inline(never)]
    fn locate(&mut self) -> Result<(), Error> {
        match (self.next)()? {
            Some(prepared) => (self.held, self.index) = (prepared, 0),
            None => self.left = 0,
        }
        Ok(())
    }

    fn done(&self) -> bool {
        self.left == 0
    }

    fn cap(&mut self, lines: usize) {
        self.left = self.left.min(lines);
    }
}
