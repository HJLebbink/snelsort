//! The bytes of the inputs, in whole buffers.
//!
//! A [`Feeder`] reads a list of [`Source`]s as one stream of lines. The reads follow
//! `read_to_buffer` of `src/chunks.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license): a
//! source that ends without a terminator gets one in the read that took a byte of the source.
//!
//! A thread reads the pipe of each compress program, so the programs of one merge run at the same
//! time. A merge of plain files has one thread for each file, which reads the file, finds the
//! lines and builds the keys ([`fill_buffers`]).

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use memchr::{memchr_iter, memrchr};

use crate::extsort::{Build, Error, Input, compress, temp};

/// The bytes of one buffer of a merge.
pub(crate) const READ: usize = 64 * 1024;

/// The filled buffers that a thread keeps ready for a merge, as the reference does. One buffer was
/// measured slower.
const AHEAD: usize = 2;

/// The bytes that the plain inputs of one merge share for the buffers.
const OVERALL: usize = 16 * READ;

/// The smallest buffer of a plain input of a merge, the buffer of the reference.
const LEAST: usize = 8 * 1024;

/// The largest buffer whose lines have 32-bit positions.
const INDEXABLE: usize = u32::MAX as usize;

/// `buffer_bytes` returns the bytes of one buffer of a plain input, for a merge of `inputs`
/// inputs: an equal share of [`OVERALL`], from [`LEAST`] to [`READ`].
pub(crate) fn buffer_bytes(inputs: usize) -> usize {
    (OVERALL / inputs.max(1)).clamp(LEAST, READ)
}

/// The bytes of a source. The pipe stands in a box, because each cursor of a merge holds a
/// `Bytes`.
enum Bytes {
    File(File),
    Stdin(io::Stdin),
    /// The output of a compress program.
    Pipe(Box<Pipe>),
    /// A closed source.
    Spent,
}

/// The output of a compress program.
struct Pipe {
    child: Child,
    /// The name of the program, for an error.
    program: OsString,
    ahead: Ahead,
}

impl Bytes {
    /// `read` reads bytes of the source into `room`, and returns the count of bytes, zero at the
    /// end, and whether the bytes end with a whole line. Only a pipe can tell.
    fn read(&mut self, room: &mut [u8]) -> io::Result<(usize, bool)> {
        match self {
            Bytes::File(file) => file.read(room).map(|count| (count, false)),
            Bytes::Stdin(stdin) => stdin.read(room).map(|count| (count, false)),
            Bytes::Pipe(pipe) => pipe.ahead.read(room),
            Bytes::Spent => Ok((0, false)),
        }
    }
}

/// One open source.
pub(crate) struct Feed {
    bytes: Bytes,
    /// The temporary file of the source, which the end of the bytes removes.
    path: Option<PathBuf>,
}

impl Feed {
    /// `finish` closes the source: removes the temporary file, and checks the end of the compress
    /// program.
    fn finish(&mut self) -> Result<(), Error> {
        temp::remove(self.path.take());
        match std::mem::replace(&mut self.bytes, Bytes::Spent) {
            Bytes::Pipe(pipe) => ended_well(pipe.child, &pipe.program),
            Bytes::File(_) | Bytes::Stdin(_) | Bytes::Spent => Ok(()),
        }
    }
}

/// What the thread of one input hands over.
pub(crate) enum Handed {
    Ready(Prepared),
    /// A failed read.
    Refused(io::Error),
    Ended,
}

/// The lines of one buffer of an input, with the key of each line. A buffer ends behind a
/// terminator, so each line stands whole. The positions have 32 bits, as in the reference.
#[derive(Default)]
pub(crate) struct Prepared {
    bytes: Vec<u8>,
    /// The start and the end of each line, without the terminator.
    bounds: Vec<(u32, u32)>,
    /// The keys of the lines, one behind the other, or nothing for an order without keys.
    keys: Vec<u8>,
    /// The end of each key in `keys`.
    key_ends: Vec<u32>,
}

impl Prepared {
    /// `of` returns the lines of `bytes` with the keys of `build`, or None for bytes or keys that
    /// pass the 32-bit positions. The last line of an input can stand without a terminator, and
    /// gets one. `room` holds the counts of the buffer in front.
    pub(crate) fn of(
        mut bytes: Vec<u8>,
        terminator: u8,
        build: Build<'_>,
        room: &mut Room,
    ) -> Option<Prepared> {
        if bytes.last().is_some_and(|&last| last != terminator) {
            bytes.push(terminator);
        }
        let mut prepared = Prepared {
            bytes,
            ..Prepared::default()
        };
        let fits = prepared.bytes.len() <= INDEXABLE && prepared.split(terminator, build, room);
        fits.then_some(prepared)
    }

    /// `ordered` returns the bytes that a merge compares of the line `index`: the key, or the line
    /// for an order without keys.
    #[inline]
    pub(crate) fn ordered(&self, index: usize) -> &[u8] {
        let Some(&end) = self.key_ends.get(index) else {
            return self.line(index);
        };
        let start = match index {
            0 => 0,
            _ => self.key_ends[index - 1],
        };
        &self.keys[start as usize..end as usize]
    }

    /// `in_order` tells whether each line follows the line in front by `compare`.
    pub(crate) fn in_order(&self, compare: impl Fn(&[u8], &[u8]) -> Ordering) -> bool {
        let follows =
            |line: usize| compare(self.ordered(line - 1), self.ordered(line)) != Ordering::Greater;
        (1..self.lines()).all(follows)
    }

    /// `lines` returns the count of lines.
    pub(crate) fn lines(&self) -> usize {
        self.bounds.len()
    }

    /// `line` returns the line `index` without the terminator.
    pub(crate) fn line(&self, index: usize) -> &[u8] {
        let (start, end) = self.bounds[index];
        &self.bytes[start as usize..end as usize]
    }

    /// `written` returns the line `index` with the terminator.
    pub(crate) fn written(&self, index: usize) -> &[u8] {
        let (start, end) = self.bounds[index];
        &self.bytes[start as usize..=end as usize]
    }

    /// `split` finds the lines of the bytes with one search over the buffer, and builds the keys
    /// behind each other with `build`. `room` holds the counts of the buffer in front, which
    /// reserve the room of the buffer at once. For false, the keys pass the 32-bit positions.
    fn split(&mut self, terminator: u8, build: Build<'_>, room: &mut Room) -> bool {
        let Prepared {
            bytes,
            bounds,
            keys,
            key_ends,
            ..
        } = self;
        let mut start = 0;
        bounds.reserve(room.lines);
        for found in memchr_iter(terminator, bytes) {
            bounds.push((start as u32, found as u32));
            start = found + 1;
        }
        room.lines = bounds.len();
        let Some(build) = build else {
            return true;
        };
        key_ends.reserve(room.lines);
        keys.reserve(bytes.len().max(room.keys));
        for &(start, end) in bounds.iter() {
            build(&bytes[start as usize..end as usize], keys);
            let Ok(ended) = u32::try_from(keys.len()) else {
                return false;
            };
            key_ends.push(ended);
        }
        room.keys = keys.len();
        true
    }
}

/// The counts of the last buffer of one input.
#[derive(Clone, Copy, Default)]
pub(crate) struct Room {
    lines: usize,
    /// The bytes of the keys.
    keys: usize,
}

/// The output of a compress program, read by a thread. The merge waits only for a buffer that the
/// thread filled, so the programs of one merge run at the same time.
struct Ahead {
    filler: Filler,
    /// The buffer in hand.
    bytes: Vec<u8>,
    /// The count of bytes of `bytes` that a read took.
    at: usize,
}

impl Ahead {
    /// `start` starts the thread that reads `source`. The thread cuts each buffer behind a
    /// `terminator` and builds no key.
    fn start(source: impl Read + Send + 'static, terminator: u8) -> io::Result<Ahead> {
        let fill = move |to_fill| fill_buffers(source, None, terminator, None, READ, to_fill);
        Ok(Ahead {
            filler: Filler::start("extsort-read", fill)?,
            bytes: Vec::new(),
            at: 0,
        })
    }

    /// `read` copies bytes of the pipe into `room`, and returns the count of bytes, zero at the
    /// end, and whether the bytes end with a whole line, as the rest of a buffer does.
    fn read(&mut self, room: &mut [u8]) -> io::Result<(usize, bool)> {
        while self.at == self.bytes.len() {
            let Some(filled) = self.filler.next()? else {
                return Ok((0, false));
            };
            (self.bytes, self.at) = (filled.bytes, 0);
        }
        let rest = &self.bytes[self.at..];
        let take = room.len().min(rest.len());
        room[..take].copy_from_slice(&rest[..take]);
        self.at += take;
        Ok((take, take == rest.len()))
    }
}

/// `fill_buffers` reads `source` in buffers of `room` bytes and hands each buffer to `filled`, with
/// the lines and the keys of `build`, until the source ends or nobody takes the buffers. The end
/// removes the temporary file `remove`.
///
/// A buffer ends behind the last `terminator`, and the bytes behind go to the next buffer, as in
/// `read_to_buffer` of the reference. So a merge has a whole line with the first buffer of an
/// input. Only a line longer than `room` makes a longer buffer, and a line longer than
/// [`INDEXABLE`] fails the read.
pub(crate) fn fill_buffers(
    mut source: impl Read,
    remove: Option<PathBuf>,
    terminator: u8,
    build: Build<'_>,
    room: usize,
    filled: SyncSender<Handed>,
) {
    // The bytes behind the last terminator, for the next buffer.
    let mut behind: Vec<u8> = Vec::new();
    let mut sized = Room::default();
    loop {
        let mut bytes = vec![0u8; room + behind.len()];
        bytes[..behind.len()].copy_from_slice(&behind);
        let mut read = behind.len();
        behind.clear();
        let (cut, ended) = loop {
            if read >= room
                && let Some(last) = memrchr(terminator, &bytes[..read])
            {
                behind.extend_from_slice(&bytes[last + 1..read]);
                break (last + 1, false);
            }
            if read == bytes.len() {
                // A line longer than the buffer doubles the buffer.
                bytes.resize(bytes.len() * 2, 0);
            }
            match source.read(&mut bytes[read..]) {
                Ok(0) => break (read, true),
                Ok(more) => read += more,
                Err(source) if source.kind() == ErrorKind::Interrupted => {}
                Err(error) => {
                    drop(source);
                    let _ = filled.send(Handed::Refused(error));
                    return;
                }
            }
        };
        if cut > 0 {
            bytes.truncate(cut);
            let Some(prepared) = Prepared::of(bytes, terminator, build, &mut sized) else {
                let message = "input holds a line longer than the merge can name";
                let too_long = io::Error::new(ErrorKind::InvalidInput, message);
                let _ = filled.send(Handed::Refused(too_long));
                return;
            };
            if filled.send(Handed::Ready(prepared)).is_err() {
                return;
            }
        }
        if ended {
            break;
        }
    }
    // The next batch opens files as soon as the merge knows the end, so the file closes in front.
    drop(source);
    temp::remove(remove);
    let _ = filled.send(Handed::Ended);
}

/// The thread that fills the buffers of one input ([`fill_buffers`]).
pub(crate) struct Filler {
    filled: Receiver<Handed>,
    thread: Option<JoinHandle<()>>,
    /// Whether the thread handed over the end of the input.
    ended: bool,
}

impl Filler {
    /// `start` starts the thread `name`, which hands over the buffers of `fill`.
    pub(crate) fn start(
        name: &str,
        fill: impl FnOnce(SyncSender<Handed>) + Send + 'static,
    ) -> io::Result<Filler> {
        let (to_fill, filled) = sync_channel(AHEAD);
        let thread = thread::Builder::new().name(name.to_owned());
        Ok(Filler {
            filled,
            thread: Some(thread.spawn(move || fill(to_fill))?),
            ended: false,
        })
    }

    /// `next` waits for the next buffer, and returns None at the end of the input.
    ///
    /// # Errors
    ///
    /// A failed read of the input.
    pub(crate) fn next(&mut self) -> io::Result<Option<Prepared>> {
        if self.ended {
            return Ok(None);
        }
        match self.filled.recv() {
            Ok(Handed::Ready(prepared)) => Ok(Some(prepared)),
            Ok(Handed::Refused(source)) => Err(source),
            Ok(Handed::Ended) => {
                self.ended = true;
                Ok(None)
            }
            Err(_) => Err(died()),
        }
    }
}

impl Drop for Filler {
    /// A failed merge waits for no running thread, because an input can stay open without a byte.
    /// The thread ends at the next buffer. The dropped handle of a thread can end the program
    /// ([`joined`](crate::strsort::joined)), so the merge forgets the handle.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        if self.ended || thread.is_finished() {
            // A panic of the thread is a failed read already ([`died`]).
            let _ = thread.join();
        } else {
            std::mem::forget(thread);
        }
    }
}

/// `died` returns the error for a thread that ends without [`Handed::Ended`], which only a panic
/// does. The bytes behind the last buffer are lost.
fn died() -> io::Error {
    io::Error::other("a thread that reads an input died")
}

/// One plain input for a thread.
pub(crate) struct Opened {
    pub(crate) file: File,
    /// The temporary file that the end of the bytes removes.
    pub(crate) remove: Option<PathBuf>,
}

/// `threaded_inputs` opens the file of each of `sources`, or returns None where one source is no
/// plain file. Then the merge reads every source. All files are open before the first read, so the
/// threads of the inputs run at the same time.
pub(crate) fn threaded_inputs(sources: &[Source]) -> Result<Option<Vec<Opened>>, Error> {
    sources.iter().map(Source::threaded).collect()
}

/// `ended_well` waits for the end of a compress program. As in the reference, only a status that
/// is known and not zero is an error.
pub(crate) fn ended_well(mut child: Child, program: &OsStr) -> Result<(), Error> {
    match child.wait().map(|status| status.code()) {
        Ok(Some(0) | None) | Err(_) => Ok(()),
        Ok(Some(_)) => Err(Error::CompressExit {
            program: program.to_owned(),
        }),
    }
}

/// `opened` returns the file of `answer`, the answer of the system for the input at `path`.
fn opened(path: &Path, answer: io::Result<File>) -> Result<File, Error> {
    answer.map_err(|source| Error::Open {
        path: path.to_path_buf(),
        source,
    })
}

/// What a merge or a run reads.
#[derive(Clone)]
pub(crate) enum Source {
    Input(Input),
    /// A temporary file, with the program that compressed the file.
    Temporary {
        path: PathBuf,
        program: Option<OsString>,
    },
}

impl Source {
    /// `threaded` opens a plain file for a thread, or returns None for standard input and for a
    /// compressed file, which the merge reads.
    fn threaded(&self) -> Result<Option<Opened>, Error> {
        let (file, remove) = match self {
            Source::Input(Input::Path(path)) => (opened(path, File::open(path))?, None),
            Source::Input(Input::Open(path, open)) => (opened(path, open.try_clone())?, None),
            Source::Temporary {
                path,
                program: None,
            } => (temp::open(path)?, Some(path.clone())),
            Source::Input(Input::Stdin)
            | Source::Temporary {
                program: Some(_), ..
            } => return Ok(None),
        };
        Ok(Some(Opened { file, remove }))
    }

    /// `feed` opens the source. The thread of a compress program cuts the buffers behind a
    /// `terminator`.
    fn feed(&self, terminator: u8) -> Result<Feed, Error> {
        if let Some(Opened { file, remove }) = self.threaded()? {
            return Ok(Feed {
                bytes: Bytes::File(file),
                path: remove,
            });
        }
        let Source::Temporary {
            path,
            program: Some(program),
        } = self
        else {
            return Ok(Feed {
                bytes: Bytes::Stdin(io::stdin()),
                path: None,
            });
        };
        let (stdout, child) = compress::decompressed(program, path)?;
        let pipe = Pipe {
            child,
            program: program.clone(),
            ahead: Ahead::start(stdout, terminator).map_err(Error::Read)?,
        };
        Ok(Feed {
            bytes: Bytes::Pipe(Box::new(pipe)),
            path: Some(path.clone()),
        })
    }
}

/// The bytes of a list of sources, as one stream.
pub(crate) struct Feeder {
    sources: Vec<Source>,
    /// The open source. A source opens when the reads reach the source, so a sort of many inputs
    /// holds one file open.
    active: Option<Feed>,
    /// The number of the open source, or of the next source.
    next: usize,
    /// Whether every source ended.
    ended: bool,
    /// Whether the last fill wrote a terminator behind the last source ([`Feeder::unplaced`]).
    inserted: bool,
    /// Whether the open source gave a byte to the read of the reference that runs, which is
    /// `last_file_empty` of `read_to_buffer`.
    handed: bool,
    terminator: u8,
}

impl Feeder {
    pub(crate) fn new(sources: Vec<Source>, terminator: u8) -> Feeder {
        Feeder {
            sources,
            active: None,
            next: 0,
            ended: false,
            inserted: false,
            handed: false,
            terminator,
        }
    }

    /// `begin_read` starts one read of the reference. A source that gave every byte to an earlier
    /// read ends without a terminator, and the open line goes on with the bytes of the next source.
    pub(crate) fn begin_read(&mut self) {
        self.handed = false;
    }

    /// `ended` tells whether a read found the end of the last source.
    pub(crate) const fn ended(&self) -> bool {
        self.ended
    }

    /// `spent` tells whether the sources gave every byte. A read that stopped with a full buffer
    /// did not ask for the next source, so [`Feeder::ended`] can be false.
    pub(crate) const fn spent(&self) -> bool {
        self.ended || (self.active.is_none() && self.next == self.sources.len())
    }

    /// `open_next` opens the next source where no source is open, and tells whether a source is
    /// open.
    #[inline]
    pub(crate) fn open_next(&mut self) -> Result<bool, Error> {
        if self.active.is_none() {
            let Some(source) = self.sources.get(self.next) else {
                self.ended = true;
                return Ok(false);
            };
            self.active = Some(source.feed(self.terminator)?);
        }
        Ok(true)
    }

    /// `fill` reads into `buffer` from `end` on, and returns the new end. The read stops at a
    /// full buffer, at the end of the sources, and behind a whole line of a pipe. The length of
    /// the buffer stays, so the caller makes the buffer longer for a line longer than the buffer.
    ///
    /// A source that ends without a terminator gets one, where the read of the reference that
    /// runs took a byte of the source.
    #[inline(never)]
    pub(crate) fn fill(&mut self, buffer: &mut Vec<u8>, mut end: usize) -> Result<usize, Error> {
        self.inserted = false;
        while end < buffer.len() && !self.ended {
            if !self.open_next()? {
                break;
            }
            let feed = self.active.as_mut().expect("an open source");
            let (read, whole_line) = match feed.bytes.read(&mut buffer[end..]) {
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(Error::Read(error)),
            };
            if read > 0 {
                self.handed = true;
                end += read;
                if whole_line {
                    break;
                }
                continue;
            }
            let needs_terminator = self.handed && buffer[end - 1] != self.terminator;
            feed.finish()?;
            self.active = None;
            self.next += 1;
            self.inserted = needs_terminator && self.next == self.sources.len();
            self.handed = false;
            if needs_terminator {
                // The terminator takes a place of the buffer, also of a full buffer.
                if end == buffer.len() {
                    buffer.resize(end + 1, 0);
                }
                buffer[end] = self.terminator;
                end += 1;
            }
        }
        Ok(end)
    }

    /// `unplaced` returns 1 where the last byte of the buffer is the terminator that the last
    /// fill wrote behind the last source, and 0 otherwise. The reference does not count that byte
    /// for a full buffer.
    pub(crate) fn unplaced(&self) -> usize {
        usize::from(self.inserted)
    }
}
