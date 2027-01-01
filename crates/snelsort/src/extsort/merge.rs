//! The merge of many inputs into one output, in batches.
//!
//! A merge of at most one batch of inputs writes the output at once. A merge of more inputs
//! writes each batch to a temporary file and merges the files in the same way, as
//! `merge_with_file_limit` of `src/merge.rs` of `uu_sort` 0.10.0 does. A line of an earlier input
//! wins an equal compare, and the temporary files keep the order of the batches.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin};

use crate::strsort::tasks;
use memchr::memchr_iter;

use crate::extsort::compress;
use crate::extsort::cursor::{AheadCursor, Cursor, FileCursor};
use crate::extsort::feeder::{
    Filler, Opened, Source, buffer_bytes, ended_well, fill_buffers, threaded_inputs,
};
use crate::extsort::heap::write_merged;
use crate::extsort::output::at_once;
use crate::extsort::ranges::{self, Left};
use crate::extsort::reads::{Buffer, Read as Reading, START, Stepping};
use crate::extsort::temp::{self, Temp};
use crate::extsort::{Batch, Error, Format, Input, Key, Merging, Output, Scratch};

/// The bytes that the writer of a temporary file gathers.
const WRITABLE: usize = 256 * 1024;

/// The bytes that the writer of a result gathers: the capacity of `BufWriter::new`, the writer of
/// the reference. The reference hears of a failed write only when the writer is full, so a merge
/// shorter than one writer hears nothing.
const MERGABLE: usize = 8 * 1024;

/// The place that a merge or a run writes to.
pub(crate) enum Bytes<'o> {
    Output(&'o mut Output),
    /// A temporary file.
    File(File),
    /// The standard input of the compress program of a temporary file.
    Pipe(ChildStdin),
}

impl Write for Bytes<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Bytes::Output(output) => output.write(buffer),
            Bytes::File(file) => file.write(at_once(buffer)),
            Bytes::Pipe(stdin) => stdin.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Bytes::Output(output) => output.flush(),
            Bytes::File(file) => file.flush(),
            Bytes::Pipe(stdin) => stdin.flush(),
        }
    }
}

/// The writer of one merge or of one run.
pub(crate) struct Sink<'o> {
    writer: BufWriter<Bytes<'o>>,
    /// The compress program between the sink and the file.
    program: Option<(Child, OsString)>,
    /// The path of a temporary file.
    path: Option<PathBuf>,
}

impl<'o> Sink<'o> {
    /// `output` returns the sink of a result.
    pub(crate) fn output(output: &'o mut Output) -> Sink<'o> {
        Sink {
            writer: BufWriter::with_capacity(MERGABLE, Bytes::Output(output)),
            program: None,
            path: None,
        }
    }

    /// `temporary` returns the sink of a new temporary file, through the compress program of
    /// `scratch`.
    pub(crate) fn temporary(temp: &mut Temp, scratch: &Scratch) -> Result<Sink<'o>, Error> {
        let (file, path) = temp.file(scratch)?;
        let (bytes, program) = match &scratch.compress_program {
            None => (Bytes::File(file), None),
            Some(program) => {
                let (stdin, child) = compress::compressed(program, file)?;
                (Bytes::Pipe(stdin), Some((child, program.clone())))
            }
        };
        Ok(Sink {
            writer: BufWriter::with_capacity(WRITABLE, bytes),
            program,
            path: Some(path),
        })
    }

    pub(crate) fn write(&mut self) -> &mut BufWriter<Bytes<'o>> {
        &mut self.writer
    }

    /// `wrote` returns the error of a failed write. A broken pipe to the compress program is the
    /// failure of the program. A broken pipe of every other sink is a failed write, because the
    /// output can be a FIFO without a reader.
    pub(crate) fn wrote(&self, source: io::Error) -> Error {
        match (self.writer.get_ref(), &self.program) {
            (Bytes::Pipe(_), Some((_, program))) if source.kind() == ErrorKind::BrokenPipe => {
                Error::CompressExit {
                    program: program.clone(),
                }
            }
            _ => Error::Write(source),
        }
    }

    /// `flush` ends the sink.
    pub(crate) fn flush(self) -> Result<(), Error> {
        self.ended().map(drop)
    }

    /// `settled` ends the sink of a temporary file, and returns the file as a source.
    pub(crate) fn settled(self) -> Result<Source, Error> {
        let (path, program) = self.ended()?;
        let path = path.expect("the sink of a temporary file");
        Ok(Source::Temporary { path, program })
    }

    /// `ended` writes the gathered bytes and waits for the compress program, and returns the path
    /// and the program.
    fn ended(mut self) -> Result<(Option<PathBuf>, Option<OsString>), Error> {
        let written = self.writer.flush();
        written.map_err(|source| self.wrote(source))?;
        drop(self.writer);
        let program = match self.program {
            Some((child, program)) => {
                ended_well(child, &program)?;
                Some(program)
            }
            None => None,
        };
        Ok((self.path, program))
    }
}

/// `merge` merges `sources` into `output`, with at most `batch` open inputs. With `of_files`, the
/// merge is the merge of `-m`. `print` writes each line, also to the temporary file of a batch,
/// because the reference writes a batch with the writer of the result.
pub(crate) fn merge<C>(
    mut sources: Vec<Source>,
    output: &mut Output,
    merging: &Merging<'_, C>,
    batch: Batch,
    scratch: &Scratch,
    temp: &mut Temp,
    of_files: bool,
) -> Result<(), Error>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    // The reference counts the free file descriptors once.
    let open = batch.count();
    while sources.len() > open {
        let mut merged = Vec::with_capacity(sources.len().div_ceil(open));
        for group in sources.chunks(open) {
            let mut sink = Sink::temporary(temp, scratch)?;
            if let Some(error) = write_merged_sources(group, &mut sink, merging)? {
                return Err(error);
            }
            merged.push(sink.settled()?);
        }
        sources = merged;
    }
    let mut sink = Sink::output(output);
    let merged = write_merged_sources(&sources, &mut sink, merging);
    // The written lines stay after a failed read. As in the reference, the merge of `-m` drops the
    // answer of the last write, and empties the output file also for a result without a line.
    let flushed = sink.flush();
    if of_files {
        output.empty();
    }
    let failed = merged?;
    if !of_files {
        flushed?;
    }
    failed.map_or(Ok(()), Err)
}

/// `merge` merges the `inputs`, each in order, into `output`.
///
/// The merge takes the least line of the inputs by `merging`, and a line of an earlier input wins
/// an equal compare. With `-u`, the merge drops a line that is equal to the line in front. At most
/// `batch` inputs are open, and a merge of more inputs writes each batch to a temporary file of
/// `scratch`.
///
/// # Errors
///
/// [`Error::Open`] and [`Error::Read`] for an input, [`Error::Write`] for the output,
/// [`Error::TemporaryFile`] and [`Error::TemporaryFolder`] for the temporary files,
/// [`Error::CompressStart`] and [`Error::CompressExit`] for the compress program.
pub fn run<C>(
    inputs: &[Input],
    output: &mut Output,
    merging: &Merging<'_, C>,
    batch: Batch,
    scratch: &Scratch,
) -> Result<(), Error>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    let mut temp = Temp::new();
    let mut sources: Vec<Source> = inputs.iter().cloned().map(Source::Input).collect();
    replace_output_in_inputs(output, &mut sources, &mut temp, scratch)?;
    merge(sources, output, merging, batch, scratch, &mut temp, true)
}

/// `write_merged_sources` merges one batch of `sources` into `sink`. Every source is open before
/// the first read, so the compress programs of a batch run at the same time.
///
/// Several threads merge the ranges of plain files ([`ranges::merge`]). Where the ranges give no
/// answer, a batch of plain files has one thread for each file, which reads the file, finds the
/// lines and builds the keys. A batch with standard input or a compress program reads on the thread
/// of the merge, which also asks each program for the end.
///
/// The answer holds the first failed read, for the caller to return when the lines are written.
fn write_merged_sources<C>(
    sources: &[Source],
    sink: &mut Sink<'_>,
    merging: &Merging<'_, C>,
) -> Result<Option<Error>, Error>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    let Format { terminator, .. } = merging.format;
    let Some(opened) = threaded_inputs(sources)? else {
        let build = merging.key.as_deref();
        let cursor = |source| FileCursor::open(source, terminator, build);
        let cursors = sources.iter().map(cursor).collect::<Result<_, _>>()?;
        return write_cursors(cursors, sources, sink, merging, None, 0);
    };
    let files: Vec<&File> = opened.iter().map(|opened| &opened.file).collect();
    let left = ranges::merge(&files, merging, sink.write());
    let Some(Left {
        places,
        before,
        written,
    }) = left.map_err(|source| sink.wrote(source))?
    else {
        remove(opened, merging.threads);
        return Ok(None);
    };
    let room = buffer_bytes(opened.len());
    let cursor = |(opened, place)| read_ahead(opened, place, terminator, merging.key.clone(), room);
    let cursors = opened.into_iter().zip(places).map(cursor);
    let cursors = cursors.collect::<Result<_, _>>()?;
    write_cursors(cursors, sources, sink, merging, before, written)
}

/// `read_ahead` returns the cursor of a plain file. A thread reads the file from `place` on in
/// buffers of `room` bytes, finds the lines and builds the keys with `build`.
fn read_ahead(
    Opened { mut file, remove }: Opened,
    place: u64,
    terminator: u8,
    build: Key,
    room: usize,
) -> Result<AheadCursor<'static>, Error> {
    let sought = match place {
        0 => Ok(0),
        _ => file.seek(SeekFrom::Start(place)),
    };
    let fill =
        move |to_fill| fill_buffers(file, remove, terminator, build.as_deref(), room, to_fill);
    let started = sought.and_then(|_| Filler::start("extsort-key", fill));
    let mut filler = started.map_err(Error::Read)?;
    let next = move || filler.next().map_err(Error::Read);
    Ok(AheadCursor::new(Box::new(next)))
}

/// The writer of a merge whose first `written` bytes stand in the output already. The writer drops
/// the bytes.
struct Rest<'s, W> {
    writer: &'s mut W,
    written: u64,
}

impl<W: Write> Write for Rest<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = usize::try_from(self.written).unwrap_or(usize::MAX);
        let (dropped, rest) = bytes.split_at(written.min(bytes.len()));
        self.written -= dropped.len() as u64;
        match rest.is_empty() {
            true => Ok(bytes.len()),
            false => Ok(dropped.len() + self.writer.write(rest)?),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// `remove` removes the temporary files of `opened` on at most `threads` threads. The system frees
/// the bytes of a file at the close, which takes time.
fn remove(opened: Vec<Opened>, threads: usize) {
    let threads = threads.min(opened.len());
    tasks::run(opened, threads, |Opened { file, remove }, _| {
        temp::remove(remove);
        drop(file);
    });
}

/// `write_cursors` merges the lines of `cursors`, one cursor for each of `sources`, into `sink`.
/// `before` holds the compared bytes of the line that a merge in front took last. The first
/// `written` bytes stand in the output already.
///
/// The reference reads one chunk of each input in turn with one reader, which ends at the first
/// failed read. So the inputs from the failed input on are in no merge, and each input in front
/// gives only the first chunk.
fn write_cursors<C>(
    mut cursors: Vec<impl Cursor>,
    sources: &[Source],
    sink: &mut Sink<'_>,
    merging: &Merging<'_, C>,
    mut before: Option<Vec<u8>>,
    written: u64,
) -> Result<Option<Error>, Error>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    let terminator = merging.format.terminator;
    let mut failed = None;
    for index in 0..cursors.len() {
        if let Err(error) = cursors[index].locate() {
            failed = Some(error);
            cursors.truncate(index);
            for (cursor, source) in cursors.iter_mut().zip(sources) {
                if let Some(lines) = first_chunk_lines(source, terminator) {
                    cursor.cap(lines);
                }
            }
            break;
        }
    }
    let writer = sink.write();
    let merged = match written {
        0 => write_merged(&mut cursors, merging, &mut before, writer),
        _ => write_merged(
            &mut cursors,
            merging,
            &mut before,
            &mut Rest { writer, written },
        ),
    };
    let later = merged.map_err(|source| sink.wrote(source))?;
    Ok(failed.or(later))
}

/// `first_chunk_lines` returns the count of lines in the first chunk that the reference reads of
/// `source`, as the reads of [`crate::extsort::reads`] cut the chunk. None stands for a file shorter
/// than one chunk, and for a source without a second read: standard input, a pipe and a temporary
/// file.
fn first_chunk_lines(source: &Source, terminator: u8) -> Option<usize> {
    let Source::Input(Input::Path(path)) = source else {
        return None;
    };
    let mut file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    let mut one = Reading::new(Some(START), START, 0);
    loop {
        let left = one.room() - bytes.len();
        let mut rest = (&mut file).take(left as u64);
        let spent = rest.read_to_end(&mut bytes).ok()? < left;
        let chunk = Buffer {
            read: &bytes,
            spent,
            unplaced: 0,
            terminator,
        };
        match one.look(&chunk) {
            Stepping::More => {}
            Stepping::Ended { .. } => return None,
            Stepping::Full { cut } => {
                return Some(memchr_iter(terminator, &bytes[..cut]).count());
            }
        }
    }
}

/// `replace_output_in_inputs` replaces each input that is the output file by one copy of the file
/// among the temporary files, as `replace_output_file_in_input_files` of the reference. The copy
/// is never compressed.
fn replace_output_in_inputs(
    output: &Output,
    sources: &mut [Source],
    temp: &mut Temp,
    scratch: &Scratch,
) -> Result<(), Error> {
    let Some(Ok(wanted)) = output.path().map(Path::canonicalize) else {
        return Ok(());
    };
    let is_output = |name: &Path| name.canonicalize().is_ok_and(|name| name == wanted);
    let mut copy: Option<PathBuf> = None;
    for source in sources {
        let name = match source {
            Source::Input(Input::Path(name) | Input::Open(name, _)) => name.as_path(),
            // The reference takes a file with the name `-` for standard input too.
            Source::Input(Input::Stdin) => Path::new("-"),
            Source::Temporary { .. } => continue,
        };
        if !is_output(name) {
            continue;
        }
        if copy.is_none() {
            let (_, path) = temp.file(scratch)?;
            fs::copy(&wanted, &path).map_err(Error::TemporaryFile)?;
            copy = Some(path);
        }
        let copy = copy.clone().expect("the copy of the output file");
        *source = Source::Input(Input::Path(copy));
    }
    Ok(())
}
