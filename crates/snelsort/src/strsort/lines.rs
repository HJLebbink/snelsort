//! A text as lines: the split of a text, a key for each line, the insert of lines into ordered
//! lines, the write of lines in the order of positions, and the check of the order of an input.
//! A line ends with one terminator byte, such as the newline.
//!
//! `map_parts` runs the work of each part of a text on one thread for each part.
//! [`write_ordered`] fills and writes at the same time, with threads at one job queue.

use std::any::Any;
use std::cmp::Ordering;
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::iter;
use std::ops::{Index, Range};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;

use crate::strsort::joined;

/// The fewest bytes of a text for each thread that walks over the text.
const BYTES_PER_THREAD: usize = 1 << 17;

/// The fewest lines for each thread that builds keys or writes lines.
pub const LINES_PER_THREAD: usize = 1 << 12;

/// The fewest bytes of one read of [`first_disorder`]. A buffer of two reads stays in the cache of
/// the processor.
const CHECK_READ: usize = 1 << 16;

/// The bytes of one piece of the result that a worker fills.
const PIECE_BYTES: usize = 1 << 18;

/// The positions of one scan of line lengths, which cuts the pieces.
const SCAN_PART: usize = 1 << 13;

/// The scanned parts for each worker ahead of the piece in work.
const SCANS_AHEAD_PER_WORKER: usize = 2;

/// The pieces for each worker that wait for the write. More pieces only take memory: a slow sink
/// and long lines would put the whole result into memory.
const PIECES_AHEAD_PER_WORKER: usize = 8;

/// The bytes that a write on one thread gathers for the sink.
const WRITE_CHUNK: usize = 1 << 16;

/// `map_parts` returns `piece` of each part of `parts`, in order. One part runs on the calling
/// thread, and several parts run on one thread each.
pub(crate) fn map_parts<Part, Output>(
    parts: &[Part],
    piece: impl Fn(&Part) -> Output + Sync,
) -> Vec<Output>
where
    Part: Sync,
    Output: Send,
{
    if let [one] = parts {
        return vec![piece(one)];
    }
    thread::scope(|scope| {
        let piece = &piece;
        let workers: Vec<_> = parts
            .iter()
            .map(|part| scope.spawn(move || piece(part)))
            .collect();
        workers.into_iter().map(joined).collect()
    })
}

/// `line_parts` cuts the places of `count` lines into at most `threads` parts, one for each thread.
/// Few lines have fewer parts.
#[must_use]
pub(crate) fn line_parts(count: usize, threads: usize) -> Vec<Range<usize>> {
    let part = part_length(count, threads);
    let starts = (0..count).step_by(part);
    starts.map(|start| start..count.min(start + part)).collect()
}

/// `part_length` returns the count of lines of each part of [`line_parts`] but the last.
fn part_length(count: usize, threads: usize) -> usize {
    let threads = threads.min(count / LINES_PER_THREAD).max(1);
    count.div_ceil(threads).max(1)
}

/// `lines_of` returns the lines of `piece` without the terminators. The bytes behind the last
/// `terminator` are no line.
fn lines_of(piece: &[u8], terminator: u8) -> Vec<&[u8]> {
    let mut start = 0;
    memchr::memchr_iter(terminator, piece)
        .map(|end| {
            let line = &piece[start..end];
            start = end + 1;
            line
        })
        .collect()
}

/// `split` returns the lines of `text` without the terminators, on at most `threads` threads. The
/// bytes behind the last `terminator` are no line.
#[must_use]
pub fn split(text: &[u8], terminator: u8, threads: usize) -> Vec<&[u8]> {
    let parts = parts(text, terminator, threads);
    if parts.len() == 1 {
        return lines_of(text, terminator);
    }
    let pieces = map_parts(&parts, |&piece| lines_of(piece, terminator));
    let mut lines = Vec::with_capacity(pieces.iter().map(Vec::len).sum());
    for piece in pieces {
        lines.extend(piece);
    }
    lines
}

/// `parts` returns `text` in at most `threads` pieces of whole lines: each piece but the last ends
/// behind a `terminator`. A short text has fewer pieces.
#[must_use]
pub(crate) fn parts(text: &[u8], terminator: u8, threads: usize) -> Vec<&[u8]> {
    let threads = threads.min(text.len() / BYTES_PER_THREAD).max(1);
    let mut parts = Vec::with_capacity(threads);
    let mut rest = text;
    for left in (2..=threads).rev() {
        let wanted = rest.len() / left;
        let Some(found) = memchr::memchr(terminator, &rest[wanted..]) else {
            break;
        };
        let (part, tail) = rest.split_at(wanted + found + 1);
        parts.push(part);
        rest = tail;
    }
    parts.push(rest);
    parts
}

/// `first_line` returns the first line of `piece`, or None for no byte. A piece without a
/// `terminator` is one line.
#[must_use]
pub(crate) fn first_line(piece: &[u8], terminator: u8) -> Option<&[u8]> {
    if piece.is_empty() {
        return None;
    }
    Some(&piece[..memchr::memchr(terminator, piece).unwrap_or(piece.len())])
}

/// `end_line` returns the last line of `piece`, or None for no byte. The bytes behind the last
/// `terminator` are a line.
#[must_use]
pub(crate) fn end_line(piece: &[u8], terminator: u8) -> Option<&[u8]> {
    let body = piece.strip_suffix(&[terminator]).unwrap_or(piece);
    let start = memchr::memrchr(terminator, body).map_or(0, |found| found + 1);
    (!piece.is_empty()).then(|| &body[start..])
}

/// `write_ordered` writes the lines of `lines` at `positions`, in the order of `positions`, each
/// with the `terminator`, to `sink`. `threads` threads fill the pieces of the result while the
/// calling thread writes the pieces, so the result never stands whole in memory.
///
/// # Errors
///
/// A failed write to `sink`.
///
/// # Panics
///
/// A panic of a worker comes back on the calling thread.
pub fn write_ordered(
    sink: &mut dyn Write,
    lines: &[&[u8]],
    positions: &[u64],
    terminator: u8,
    threads: usize,
) -> io::Result<()> {
    let threads = threads.min(positions.len() / LINES_PER_THREAD);
    if threads < 2 {
        return write_on_one_thread(sink, lines, positions, terminator);
    }
    write_on_threads(sink, lines, positions, terminator, threads)
}

/// `write_on_one_thread` writes the lines at `positions` to `sink` in chunks. A line and the
/// terminator go into the chunk together.
fn write_on_one_thread(
    sink: &mut dyn Write,
    lines: &[&[u8]],
    positions: &[u64],
    terminator: u8,
) -> io::Result<()> {
    let mut chunk: Vec<u8> = Vec::with_capacity(WRITE_CHUNK);
    for &position in positions {
        let line = lines[position as usize];
        if chunk.len() + line.len() + 1 > chunk.capacity() {
            sink.write_all(&chunk)?;
            chunk.clear();
        }
        chunk.extend_from_slice(line);
        chunk.push(terminator);
    }
    sink.write_all(&chunk).map(drop)
}

/// `write_reversed` writes the lines of `text` to `sink` from the last line to the first, each with
/// the `terminator`, without the bytes of `repeats`, which are ranges in the order of the text.
///
/// # Errors
///
/// A failed write to `sink`.
pub(crate) fn write_reversed(
    sink: &mut dyn Write,
    text: &[u8],
    repeats: &[Range<usize>],
    terminator: u8,
) -> io::Result<()> {
    let mut chunk: Vec<u8> = Vec::with_capacity(WRITE_CHUNK);
    let mut write = |line: &[u8]| {
        if chunk.len() + line.len() + 1 > WRITE_CHUNK {
            sink.write_all(&chunk)?;
            chunk.clear();
        }
        chunk.extend_from_slice(line);
        chunk.push(terminator);
        Ok::<_, io::Error>(())
    };
    let starts = repeats.iter().map(|repeat| repeat.end);
    let ends = repeats.iter().map(|repeat| repeat.start);
    let parts = iter::once(0).chain(starts).zip(ends.chain([text.len()]));
    let parts: Vec<&[u8]> = parts.map(|(start, end)| &text[start..end]).collect();
    for part in parts.into_iter().rev().filter(|part| !part.is_empty()) {
        let mut rest = part.strip_suffix(&[terminator]).unwrap_or(part);
        for place in memchr::memrchr_iter(terminator, rest) {
            write(&rest[place + 1..])?;
            rest = &rest[..place];
        }
        write(rest)?;
    }
    sink.write_all(&chunk)
}

/// The next work of a worker.
enum Job {
    /// The lengths of the lines of the positions from [`SCAN_PART`] times `block` on.
    Scan { block: usize },
    /// The copy of the lines of the positions in `range`, each with the terminator, into one piece
    /// of `capacity` bytes.
    Fill {
        range: Range<usize>,
        capacity: usize,
    },
}

/// The answer of a worker.
enum Answer {
    /// The number of a scanned part, and the lengths of the lines.
    Scanned(usize, Vec<u32>),
    /// The first position of a piece, and the filled piece.
    Filled(usize, Vec<u8>),
    /// The panic of a worker.
    Poisoned(Box<dyn Any + Send>),
}

/// `write_on_threads` fills the pieces on `threads` workers while the calling thread writes the
/// pieces to `sink` in order. The workers share one end of the channel with the jobs, and the
/// other end goes with the last write.
fn write_on_threads(
    sink: &mut dyn Write,
    lines: &[&[u8]],
    positions: &[u64],
    terminator: u8,
    threads: usize,
) -> io::Result<()> {
    let (jobs, waiting) = mpsc::channel();
    let (waiting, (tx, rx)) = (Mutex::new(waiting), mpsc::channel());
    thread::scope(|scope| {
        let waiting = &waiting;
        let worker = |tx| scope.spawn(move || work(waiting, tx, lines, positions, terminator));
        let workers: Vec<_> = vec![tx; threads].into_iter().map(worker).collect();
        let written = write_as_it_comes(sink, positions, jobs, rx, threads);
        workers.into_iter().for_each(joined);
        written
    })
}

/// `work` takes jobs until no job will come or nobody takes the answers, and answers each job. A
/// panic in a job is an answer too, so the writer never waits for a worker that is gone.
fn work(
    waiting: &Mutex<Receiver<Job>>,
    tx: Sender<Answer>,
    lines: &[&[u8]],
    positions: &[u64],
    terminator: u8,
) {
    let length = |&line: &u64| u32::try_from(lines[line as usize].len()).unwrap_or(u32::MAX);
    let next = || {
        waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv()
    };
    while let Ok(job) = next() {
        let answer = catch_unwind(AssertUnwindSafe(|| match job {
            Job::Scan { block } => {
                let start = block * SCAN_PART;
                let end = (start + SCAN_PART).min(positions.len());
                Answer::Scanned(block, positions[start..end].iter().map(length).collect())
            }
            Job::Fill { range, capacity } => {
                let mut piece = Vec::with_capacity(capacity);
                for &position in &positions[range.clone()] {
                    piece.extend_from_slice(lines[position as usize]);
                    piece.push(terminator);
                }
                Answer::Filled(range.start, piece)
            }
        }));
        if tx.send(answer.unwrap_or_else(Answer::Poisoned)).is_err() {
            return;
        }
    }
}

/// `write_as_it_comes` hands the workers the scans and the fills of the parts of `positions`, as
/// far ahead as the scanned lengths and the count of unwritten pieces allow, and writes each filled
/// piece to `sink` in the order of the positions. The return drops both channels, so each worker
/// ends after the job in work.
fn write_as_it_comes(
    sink: &mut dyn Write,
    positions: &[u64],
    jobs: Sender<Job>,
    rx: Receiver<Answer>,
    workers: usize,
) -> io::Result<()> {
    let hand = |job| jobs.send(job).expect("the other end of the channel");
    let last_block = positions.len().div_ceil(SCAN_PART);
    let ahead = scans_ahead(workers);
    let most = PIECES_AHEAD_PER_WORKER * workers;
    // The fill of the positions from `start` to `end`. A piece with a long line grows past the
    // capacity.
    let fill = |start: usize, end: usize, bytes: usize| Job::Fill {
        range: start..end,
        capacity: bytes.min(PIECE_BYTES.saturating_mul(2)),
    };
    let mut scanned: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    let mut pieces: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut awaiting: VecDeque<usize> = VecDeque::new();
    let mut next_scan = 0;
    let mut walked = 0;
    let mut piece_start = 0;
    let mut piece_bytes = 0;
    loop {
        while walked < positions.len() && awaiting.len() < most {
            let block = walked / SCAN_PART;
            let Some(lengths) = scanned.get(&block) else {
                break;
            };
            // The walk drops the lengths of a block behind the walk, so only the blocks ahead and
            // the unwritten pieces hold memory.
            let end = positions.len().min((block + 1) * SCAN_PART);
            while walked < end && awaiting.len() < most {
                piece_bytes += lengths[walked - block * SCAN_PART] as usize + 1;
                walked += 1;
                if piece_bytes >= PIECE_BYTES {
                    hand(fill(piece_start, walked, piece_bytes));
                    awaiting.push_back(piece_start);
                    piece_start = walked;
                    piece_bytes = 0;
                }
            }
            if walked == end {
                scanned.remove(&block);
            }
        }
        if walked == positions.len() && piece_bytes > 0 {
            hand(fill(piece_start, walked, piece_bytes));
            awaiting.push_back(piece_start);
            piece_bytes = 0;
        }
        // The next scans go out in front of the wait for an answer: a walk that cut no piece left
        // no job with a worker.
        while next_scan < last_block && next_scan - walked / SCAN_PART < ahead {
            hand(Job::Scan { block: next_scan });
            next_scan += 1;
        }
        let waiting = awaiting.len();
        while let Some(&start) = awaiting.front() {
            let Some(filled) = pieces.remove(&start) else {
                break;
            };
            sink.write_all(&filled)?;
            awaiting.pop_front();
        }
        if walked == positions.len() && awaiting.is_empty() && pieces.is_empty() {
            return Ok(());
        }
        // A write makes room for the walk. No worker can hold a job where the walk stood still, so
        // the walk goes on in front of the wait.
        if walked < positions.len() && awaiting.len() < waiting {
            continue;
        }
        match rx.recv().expect("an answer of a worker with a job") {
            Answer::Scanned(block, lengths) => {
                scanned.insert(block, lengths);
            }
            Answer::Filled(start, filled) => {
                pieces.insert(start, filled);
            }
            Answer::Poisoned(panic) => resume_unwind(panic),
        }
    }
}

/// `scans_ahead` returns the count of scanned parts that `workers` workers keep ahead of the
/// walk that cuts the pieces.
fn scans_ahead(workers: usize) -> usize {
    (SCANS_AHEAD_PER_WORKER * workers).max(4)
}

/// Strings built from lines, such as the keys of a sort, in one buffer for each thread.
pub(crate) struct Built {
    /// The bytes of each buffer, and the end of each string in the buffer.
    parts: Vec<(Vec<u8>, Vec<usize>)>,
}

impl Built {
    /// `strings` returns the strings in the order of the lines. The call drops the ends of each
    /// buffer, so the table of the strings and the table of the ends never both stand whole.
    pub(crate) fn strings(&mut self) -> Vec<&[u8]> {
        let count = self.parts.iter().map(|(_, ends)| ends.len()).sum();
        let mut strings = Vec::with_capacity(count);
        for (bytes, ends) in &mut self.parts {
            let mut start = 0;
            for end in std::mem::take(ends) {
                strings.push(&bytes[start..end]);
                start = end;
            }
        }
        strings
    }
}

/// The answers of `append` of [`build_with`], one for each line. Each thread keeps the answers in a
/// list of the thread, so no thread copies the answers.
pub(crate) struct Answers<Made> {
    parts: Vec<Vec<Made>>,
    /// The count of answers of each part but the last.
    part: usize,
}

impl<Made> Index<usize> for Answers<Made> {
    type Output = Made;

    #[inline]
    fn index(&self, line: usize) -> &Made {
        &self.parts[line / self.part][line % self.part]
    }
}

/// `build` builds one string for each line of `lines`, on at most `threads` threads. `append`
/// appends the string of a line to a buffer.
pub(crate) fn build(
    lines: &[&[u8]],
    threads: usize,
    append: impl Fn(&[u8], &mut Vec<u8>) + Sync,
) -> Built {
    build_with(lines, threads, append).0
}

/// `build_with` builds the strings of [`build`], and returns the answer of `append` for each line.
pub(crate) fn build_with<Made: Send>(
    lines: &[&[u8]],
    threads: usize,
    append: impl Fn(&[u8], &mut Vec<u8>) -> Made + Sync,
) -> (Built, Answers<Made>) {
    let piece = |lines: &[&[u8]]| {
        // The room for keys a little longer than the lines.
        let room = lines.iter().map(|line| line.len() + 16).sum();
        let mut bytes = Vec::with_capacity(room);
        let (ends, made): (Vec<usize>, Vec<Made>) = lines
            .iter()
            .map(|line| {
                let made = append(line, &mut bytes);
                (bytes.len(), made)
            })
            .unzip();
        ((bytes, ends), made)
    };
    let part = part_length(lines.len(), threads);
    let parts: Vec<&[&[u8]]> = lines.chunks(part).collect();
    let built = map_parts(&parts, |&chunk| piece(chunk));
    let (built, parts) = built.into_iter().unzip();
    (Built { parts: built }, Answers { parts, part })
}

/// `adjacent_disorder` returns the place in `piece` of the first line for which
/// `out_of_order(before, line)` holds, where `before` is the line in front, or None. The bytes
/// behind the last `terminator` are no line. The calls stop at the found line.
pub(crate) fn adjacent_disorder(
    piece: &[u8],
    terminator: u8,
    mut out_of_order: impl FnMut(&[u8], &[u8]) -> bool,
) -> Option<usize> {
    let mut start = 0;
    let mut before: Option<&[u8]> = None;
    for end in memchr::memchr_iter(terminator, piece) {
        let line = &piece[start..end];
        if before.is_some_and(|before| out_of_order(before, line)) {
            return Some(start);
        }
        before = Some(line);
        start = end + 1;
    }
    None
}

/// `write_without` writes `text` to `sink` without the bytes of `repeats`, which are ranges in the
/// order of the text.
///
/// # Errors
///
/// A failed write to `sink`.
pub(crate) fn write_without(
    sink: &mut dyn Write,
    text: &[u8],
    repeats: &[Range<usize>],
) -> io::Result<()> {
    let mut sink = io::BufWriter::with_capacity(WRITE_CHUNK, sink);
    let mut start = 0;
    for repeat in repeats {
        sink.write_all(&text[start..repeat.start])?;
        start = repeat.end;
    }
    sink.write_all(&text[start..])?;
    sink.flush()
}

/// A line that does not follow the line in front.
#[derive(Debug, PartialEq, Eq)]
pub struct Disorder {
    /// The number of the line, from 1.
    pub number: u64,
    /// The line without the terminator.
    pub line: Vec<u8>,
}

/// `first_disorder` reads lines from `reader` and returns the first line that `find` names. The
/// bytes behind the last `terminator` are a line.
///
/// `find` gets a text of whole lines, each with the terminator, and returns the place of the first
/// line that does not follow the line in front. The first line of a text is the last line of the
/// text before. The read stops at the found line. The buffer grows with the longest line.
///
/// # Errors
///
/// A failed read of `reader`.
pub(crate) fn first_disorder(
    mut reader: impl Read,
    terminator: u8,
    mut find: impl FnMut(&[u8]) -> Option<usize>,
) -> io::Result<Option<Disorder>> {
    let mut buffer = vec![0; 2 * CHECK_READ];
    // The count of read bytes in the buffer, and the count of lines in front.
    let (mut filled, mut lines) = (0, 0);
    let lines_of = |text: &[u8]| memchr::memchr_iter(terminator, text).count() as u64;
    loop {
        if buffer.len() - filled < CHECK_READ {
            buffer.resize(2 * buffer.len(), 0);
        }
        let mut count = match reader.read(&mut buffer[filled..]) {
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let ended = count == 0;
        if ended && filled > 0 && buffer[filled - 1] != terminator {
            // The end of the input ends an open line.
            buffer[filled] = terminator;
            count = 1;
        }
        let last = memchr::memrchr(terminator, &buffer[filled..filled + count]);
        let end = last.map(|last| filled + last);
        filled += count;
        if let Some(end) = end {
            let text = &buffer[..=end];
            if let Some(place) = find(text) {
                let line = first_line(&text[place..], terminator);
                return Ok(Some(Disorder {
                    number: lines + lines_of(&text[..place]) + 1,
                    line: line.unwrap_or_default().to_vec(),
                }));
            }
            // The buffer keeps the last whole line and the bytes behind.
            let keep = memchr::memrchr(terminator, &text[..end]).map_or(0, |found| found + 1);
            lines += lines_of(&text[..keep]);
            buffer.copy_within(keep..filled, 0);
            filled -= keep;
        }
        if ended {
            return Ok(None);
        }
    }
}

/// `write_inserted` writes `ordered`, a text of lines in the order of `compare`, to `sink`, with
/// each item of `others` at the place of the item. An item is a line without a terminator, and
/// the value that `compare` compares with a line of `ordered`. The items stand in the order too.
/// With `unique`, an item that `compare` takes for equal to the line written last is left out.
///
/// # Errors
///
/// A failed write to `sink`.
pub(crate) fn write_inserted<Other>(
    sink: &mut dyn Write,
    ordered: &[u8],
    others: &[(&[u8], Other)],
    terminator: u8,
    unique: bool,
    mut compare: impl FnMut(&[u8], &Other) -> Ordering,
) -> io::Result<()> {
    // One buffer holds the piece of `ordered`, the line and the terminator, so a line costs no
    // write at the sink.
    let mut sink = io::BufWriter::with_capacity(WRITE_CHUNK, sink);
    let mut taken = 0;
    let mut last: Option<&[u8]> = None;
    for (body, answer) in others {
        let end = taken + place(&ordered[taken..], answer, terminator, &mut compare);
        if end > taken {
            sink.write_all(&ordered[taken..end])?;
            last = end_line(&ordered[..end], terminator);
        }
        taken = end;
        // Equal lines stand together, so only the last line can be equal to the item.
        if unique && last.is_some_and(|before| compare(before, answer) == Ordering::Equal) {
            continue;
        }
        sink.write_all(body)?;
        sink.write_all(&[terminator])?;
        last = Some(*body);
    }
    sink.write_all(&ordered[taken..])?;
    sink.flush()
}

/// `place` returns the count of bytes of the lines of `ordered` that do not come behind `other`
/// in the order of `compare`. A binary search reads only a few lines.
fn place<Other>(
    ordered: &[u8],
    other: &Other,
    terminator: u8,
    mut compare: impl FnMut(&[u8], &Other) -> Ordering,
) -> usize {
    // Both bounds are starts of lines.
    let (mut low, mut high) = (0, ordered.len());
    while low < high {
        let middle = low + (high - low) / 2;
        let start =
            memchr::memrchr(terminator, &ordered[low..middle]).map_or(low, |found| low + found + 1);
        let end = memchr::memchr(terminator, &ordered[start..])
            .map_or(ordered.len(), |found| start + found);
        if compare(&ordered[start..end], other) == Ordering::Greater {
            high = start;
        } else {
            low = (end + 1).min(ordered.len());
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use super::*;
    use snelsort_testkit::{Rng, SEED};
    use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
    use std::time::Duration;

    /// The number of the line that stands far longer than the rest of the drawn text.
    const LONG_LINE: usize = 20_000;

    /// The number of the second line that stands far longer than the rest.
    const LONG_LINE_AGAIN: usize = 39_001;

    /// `uneven_lines` returns `count` lines of very uneven length: empty lines, short
    /// lines, and two lines longer than a whole piece.
    fn uneven_lines(count: usize) -> Vec<Vec<u8>> {
        (0..count)
            .map(|number| match number {
                LONG_LINE => vec![b'x'; 300_000],
                LONG_LINE_AGAIN => vec![b'y'; 300_001],
                _ if number % 97 == 1 => Vec::new(),
                _ => (0..number % 40 + 1)
                    .map(|at| b'a' + ((number + at) % 26) as u8)
                    .collect(),
            })
            .collect()
    }

    /// `shuffled` returns the positions of `count` lines in an order the generator
    /// `rng` draws.
    fn shuffled(count: usize, rng: &mut Rng) -> Vec<u64> {
        let mut positions: Vec<u64> = (0..count as u64).collect();
        for last in (1..count).rev() {
            positions.swap(last, rng.below(last + 1));
        }
        positions
    }

    #[test]
    fn the_lines_of_a_text_are_the_same_on_any_count_of_threads() {
        let text: Vec<u8> = (0..100_000u32)
            .flat_map(|number| format!("{}\n", "x".repeat(number as usize % 17)).into_bytes())
            .collect();
        let one = split(&text, b'\n', 1);
        assert_eq!(one.len(), 100_000);
        for threads in [2, 3, 16] {
            assert_eq!(split(&text, b'\n', threads), one, "{threads} threads");
        }
        // The lines, each with the terminator, are the text.
        assert_eq!(text_of(&one), text);
    }

    #[test]
    fn the_ordered_writer_gives_the_chunked_bytes_on_any_count_of_threads() {
        let mut rng = Rng::new(SEED);
        let body = uneven_lines(40_000);
        let lines: Vec<&[u8]> = body.iter().map(Vec::as_slice).collect();
        let orders: [Vec<u64>; 2] = [
            (0..body.len() as u64).collect(),
            shuffled(body.len(), &mut rng),
        ];
        for order in &orders {
            let expected: Vec<&[u8]> = order.iter().map(|&at| lines[at as usize]).collect();
            let expected = text_of(&expected);
            for threads in [1, 2, 3, 8] {
                let mut found = Vec::new();
                write_ordered(&mut found, &lines, order, b'\n', threads).unwrap();
                assert_eq!(found, expected, "{threads} threads, seed {SEED:#x}");
            }
        }
        let mut empty = Vec::new();
        write_ordered(&mut empty, &lines, &[], b'\n', 8).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn the_ordered_writer_hands_over_pieces_of_bounded_size() {
        // Each write is one chunk of the write on one thread or one piece of a worker, and both
        // have a bound, so the result never stands whole in memory.
        let body = uneven_lines(40_000);
        let lines: Vec<&[u8]> = body.iter().map(Vec::as_slice).collect();
        let positions: Vec<u64> = (0..body.len() as u64).collect();
        let longest = body.iter().map(Vec::len).max().unwrap();
        let mut sink = Writes {
            bytes: Vec::new(),
            sizes: Vec::new(),
        };
        write_ordered(&mut sink, &lines, &positions, b'\n', 8).unwrap();
        let bound = PIECE_BYTES.max(WRITE_CHUNK) + longest + 1;
        assert!(
            sink.sizes.iter().all(|&size| size <= bound),
            "a write of {} over the bound of {bound}",
            sink.sizes.iter().copied().max().unwrap()
        );
        assert!(sink.sizes.len() > 1);
        assert_eq!(sink.bytes.len(), expected_len(&body, &positions));
    }

    /// A sink that tells the count of taken bytes, and takes time for each write.
    struct Slow<'a>(&'a AtomicUsize);

    impl Write for Slow<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_micros(200));
            self.0.fetch_add(bytes.len(), Atomic::SeqCst);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The test plays the workers, so the test sees each fill that the writing asks for.
    #[test]
    fn few_pieces_wait_for_a_slow_sink() {
        // Three lines fill a piece, so one scanned part holds far more pieces than can wait.
        let (workers, line) = (2, vec![b'x'; PIECE_BYTES / 3]);
        let lines: Vec<&[u8]> = vec![&line; 3_000];
        let positions: Vec<u64> = (0..lines.len() as u64).collect();
        let taken = AtomicUsize::new(0);
        let ((jobs, waiting), (tx, rx)) = (mpsc::channel(), mpsc::channel());
        let (mut filled, mut most) = (0, 0);
        thread::scope(|scope| {
            let (positions, sink) = (&positions[..], &taken);
            let writing = scope
                .spawn(move || write_as_it_comes(&mut Slow(sink), positions, jobs, rx, workers));
            for job in waiting {
                let answer = match job {
                    Job::Scan { block } => {
                        let end = positions.len().min((block + 1) * SCAN_PART);
                        Answer::Scanned(block, vec![line.len() as u32; end - block * SCAN_PART])
                    }
                    Job::Fill { range, .. } => {
                        let bytes = range.len() * (line.len() + 1);
                        filled += bytes;
                        most = most.max(filled - taken.load(Atomic::SeqCst));
                        Answer::Filled(range.start, vec![b'x'; bytes])
                    }
                };
                tx.send(answer).ok();
            }
            writing.join().expect("no panic").expect("no failed write");
        });
        assert_eq!(filled, lines.len() * (line.len() + 1));
        assert_eq!(taken.into_inner(), filled);
        // One piece more is on the way to the sink.
        let bound = (PIECES_AHEAD_PER_WORKER * workers + 1) * (PIECE_BYTES + line.len());
        assert!(
            most <= bound,
            "{most} bytes wait, over the bound of {bound}"
        );
    }

    #[test]
    fn a_refused_write_reaches_the_caller_of_the_ordered_writer() {
        let body = uneven_lines(40_000);
        let lines: Vec<&[u8]> = body.iter().map(Vec::as_slice).collect();
        let positions: Vec<u64> = (0..body.len() as u64).collect();
        for threads in [1, 8] {
            let mut sink = FailsAfter { left: 100_000 };
            let error = write_ordered(&mut sink, &lines, &positions, b'\n', threads)
                .expect_err("a sink that refuses an end to the run");
            assert_eq!(error.kind(), io::ErrorKind::Other, "{threads} threads");
            assert_eq!(error.to_string(), "the sink is full", "{threads} threads");
        }
    }

    /// The longest wait for a job. The writing hands a job over at once, so only a writing that
    /// asks for no job makes a test wait the whole time.
    const JOBS_WITHIN: Duration = Duration::from_secs(20);

    #[test]
    fn the_writing_asks_for_the_next_scans_after_a_walk_that_spends_every_scanned_part() {
        // The writing never waits for an answer while no worker holds a job. The test
        // plays the workers and answers the first scan last, so one walk spends every
        // scanned part, and lines of one byte fill no piece on the way. The next scans
        // must come before the writing waits again.
        let workers = 2;
        let ahead = scans_ahead(workers);
        assert!(
            ahead * SCAN_PART * 2 < PIECE_BYTES,
            "the lines of the first scans must stay below one piece"
        );
        let count = (ahead + 2) * SCAN_PART;
        let lines: Vec<&[u8]> = vec![&b"a"[..]; count];
        let positions: Vec<u64> = (0..count as u64).collect();
        let ((jobs, waiting), (tx, rx)) = (mpsc::channel(), mpsc::channel());
        let mut written = Vec::new();
        thread::scope(|scope| {
            let (positions, sink) = (&positions[..], &mut written);
            let writing =
                scope.spawn(move || write_as_it_comes(sink, positions, jobs, rx, workers));
            for _ in 0..ahead {
                let first = waiting.recv_timeout(JOBS_WITHIN);
                first.expect("the writing asks for the first scans at once");
            }
            for block in (1..ahead).chain([0]) {
                tx.send(Answer::Scanned(block, vec![1; SCAN_PART])).ok();
            }
            let scan = waiting.recv_timeout(JOBS_WITHIN);
            let Ok(Job::Scan { block }) = scan else {
                panic!("the writing waited for an answer while no worker held a job");
            };
            tx.send(Answer::Scanned(block, vec![1; SCAN_PART])).ok();
            work(&Mutex::new(waiting), tx, &lines, positions, b'\n');
            let written = writing.join().expect("the writing ends without a panic");
            written.expect("the sink takes every write");
        });
        assert_eq!(written, b"a\n".repeat(count));
    }

    /// `expected_len` returns the count of bytes the lines at `positions`, each ended
    /// by a newline, hold.
    fn expected_len(body: &[Vec<u8>], positions: &[u64]) -> usize {
        positions
            .iter()
            .map(|&at| body[at as usize].len() + 1)
            .sum::<usize>()
    }

    /// A sink that keeps the bytes and the size of each write.
    struct Writes {
        bytes: Vec<u8>,
        sizes: Vec<usize>,
    }

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            self.sizes.push(bytes.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A sink that refuses every write once `left` bytes went through.
    struct FailsAfter {
        left: usize,
    }

    impl Write for FailsAfter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.left == 0 {
                return Err(io::Error::other("the sink is full"));
            }
            let take = self.left.min(bytes.len());
            self.left -= take;
            Ok(take)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_strings_built_from_lines_keep_the_order_of_the_lines() {
        let text: Vec<u8> = (0..50_000u32)
            .flat_map(|number| format!("{number}\n").into_bytes())
            .collect();
        let lines = split(&text, b'\n', 1);
        for threads in [1, 2, 7] {
            let mut built = build(&lines, threads, |line, out| {
                out.extend_from_slice(line);
                out.extend_from_slice(line);
            });
            let strings = built.strings();
            assert_eq!(strings.len(), lines.len(), "{threads} threads");
            for (string, line) in strings.iter().zip(&lines) {
                assert_eq!(*string, [*line, *line].concat(), "{threads} threads");
            }
        }
        assert!(build(&[], 4, |_, _| {}).strings().is_empty());
    }

    #[test]
    fn a_text_without_lines_has_none() {
        assert!(split(b"", b'\n', 4).is_empty());
        assert_eq!(split(b"\n\n", b'\n', 4), [b"", b""]);
    }

    /// A reader that gives at most `most` bytes in one read.
    struct Pieces<'a> {
        text: &'a [u8],
        most: usize,
    }

    impl Read for Pieces<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let most = self.most.min(into.len());
            self.text.read(&mut into[..most])
        }
    }

    /// `first_out_of_order` checks the byte order of the lines of `reader`.
    fn first_out_of_order(
        reader: impl Read,
        terminator: u8,
        reverse: bool,
        unique: bool,
    ) -> io::Result<Option<Disorder>> {
        let wrong = match reverse {
            true => Ordering::Less,
            false => Ordering::Greater,
        };
        let apart = |before: &[u8], line: &[u8]| {
            let found = before.cmp(line);
            found == wrong || (unique && found == Ordering::Equal)
        };
        let find = |text: &[u8]| adjacent_disorder(text, terminator, apart);
        first_disorder(reader, terminator, find)
    }

    #[test]
    fn disorder_is_the_first_line_that_does_not_follow() {
        let check = |text: &[u8], reverse, unique| {
            first_out_of_order(text, b'\n', reverse, unique)
                .unwrap()
                .map(|found| (found.number, found.line))
        };
        let text = b"a\nb\nb\na\n";
        let line = |number, line: &str| Some((number, line.into()));
        assert_eq!(check(text, false, false), line(4, "a"));
        assert_eq!(check(text, false, true), line(3, "b"));
        assert_eq!(check(text, true, false), line(2, "b"));
        assert_eq!(check(b"b\na", false, false), line(2, "a"));
        assert_eq!(check(b"a\n", false, true), None);
        assert_eq!(check(b"", false, true), None);
        assert_eq!(check(b"\n\n", false, true), line(2, ""));
    }

    /// `text_of` returns the lines of `lines`, each with a newline.
    fn text_of(lines: &[&[u8]]) -> Vec<u8> {
        snelsort_testkit::joined(lines, b'\n')
    }

    #[test]
    fn the_insert_of_lines_writes_the_text_of_a_sort() {
        let ordered: [&[u8]; 6] = [b"", b"b", b"b", b"bb", b"d", b"dd"];
        let others: [&[u8]; 7] = [b"", b"a", b"b", b"c", b"c", b"dd", b"e"];
        for reverse in [false, true] {
            for unique in [false, true] {
                for taken in 0..=ordered.len() {
                    let mut start = ordered[..taken].to_vec();
                    let mut rest = others.to_vec();
                    let mut expected = [&ordered[..taken], &others[..]].concat();
                    start.sort_unstable();
                    rest.sort_unstable();
                    expected.sort_unstable();
                    if unique {
                        start.dedup();
                        expected.dedup();
                    }
                    if reverse {
                        start.reverse();
                        rest.reverse();
                        expected.reverse();
                    }
                    // Each item carries the line as the value of the compare.
                    let items: Vec<(&[u8], &[u8])> =
                        rest.iter().map(|&line| (line, line)).collect();
                    let compare = |line: &[u8], other: &&[u8]| match reverse {
                        false => line.cmp(*other),
                        true => (*other).cmp(line),
                    };
                    let mut written = Vec::new();
                    let start = text_of(&start);
                    write_inserted(&mut written, &start, &items, b'\n', unique, compare).unwrap();
                    let what = format!("{taken} lines, unique {unique}, {reverse}");
                    assert_eq!(written, text_of(&expected), "{what}");
                }
            }
        }
    }

    /// An inserted line, the terminator and the piece of the ordered text in front share the
    /// buffer of the writer, so the lines of an insert reach the sink in few writes, and not in
    /// two writes for each line.
    #[test]
    fn inserted_lines_reach_the_sink_in_writes_of_the_buffer_and_not_in_pieces_of_their_own() {
        let body = uneven_lines(20_000);
        let mut lines: Vec<&[u8]> = body.iter().map(Vec::as_slice).collect();
        lines.sort_unstable();
        let items: Vec<(&[u8], &[u8])> = lines.iter().map(|&line| (line, line)).collect();
        let mut sink = Writes {
            bytes: Vec::new(),
            sizes: Vec::new(),
        };
        write_inserted(&mut sink, b"", &items, b'\n', false, |line, &other| {
            line.cmp(other)
        })
        .unwrap();
        let expected = text_of(&lines);
        assert_eq!(sink.bytes, expected);
        assert_eq!(sink.sizes.iter().sum::<usize>(), expected.len());
        assert!(
            sink.sizes.len() <= expected.len() / WRITE_CHUNK + 2,
            "{} writes of a total of {} bytes take more than the buffer of {WRITE_CHUNK} \
             bytes allows between them and the two ends of the run",
            sink.sizes.len(),
            expected.len()
        );
    }

    /// The value of an item decides the place of the item, and not the bytes of the line: the
    /// folded key of a line puts the line beside the lines with the same folded key.
    #[test]
    fn an_item_takes_the_place_of_the_answer_it_carries_and_not_of_its_own_bytes() {
        // The lines of the ordered text stand in the order of their folded selves.
        let ordered = text_of(&[b"a", b"B", b"c", b"D", b"e"]);
        let items: Vec<(&[u8], Vec<u8>)> = vec![(b"A", b"A".to_vec())];
        let mut written = Vec::new();
        write_inserted(&mut written, &ordered, &items, b'\n', false, |line, key| {
            let folded: Vec<u8> = line.iter().map(u8::to_ascii_uppercase).collect();
            folded.cmp(key)
        })
        .unwrap();
        assert_eq!(
            written,
            text_of(&[b"a", b"A", b"B", b"c", b"D", b"e"]),
            "the fold of the answer stands the line behind the line it folds to, while its \
             own bytes would have put it before every line of the text"
        );
    }

    /// Every piece `parts` returns ends behind a terminator but for the last, the pieces
    /// joined are the text, and no piece cuts a line: the lines read piece by piece are the
    /// lines of the text, in the order of the text.
    #[test]
    fn the_pieces_of_a_text_end_behind_terminators_and_together_are_the_text() {
        let written = |count: usize| -> Vec<u8> {
            (0..count)
                .flat_map(|number| format!("line {number}\n").into_bytes())
                .collect()
        };
        for count in [0usize, 1, 3, BYTES_PER_THREAD / 4, 2 * BYTES_PER_THREAD] {
            let whole = written(count);
            for open in [false, true] {
                let mut text = whole.clone();
                if open && !text.is_empty() {
                    text.pop();
                }
                let all = split(&text, b'\n', 1);
                for threads in [1, 2, 3, 8] {
                    let pieces = parts(&text, b'\n', threads);
                    let joined: Vec<u8> = pieces.concat();
                    assert_eq!(
                        joined, text,
                        "{count} lines, open {open}, {threads} threads"
                    );
                    for piece in pieces.iter().rev().skip(1) {
                        assert_eq!(
                            piece.last(),
                            Some(&b'\n'),
                            "a piece that does not end behind a terminator cuts a line"
                        );
                    }
                    let piece_by_piece: Vec<&[u8]> =
                        pieces.iter().flat_map(|p| split(p, b'\n', 1)).collect();
                    assert_eq!(
                        piece_by_piece, all,
                        "{count} lines, open {open}, {threads} threads"
                    );
                    let every = threads.min(text.len() / BYTES_PER_THREAD).max(1);
                    assert_eq!(
                        pieces.len(),
                        every,
                        "a text of {} bytes on {threads} threads",
                        text.len()
                    );
                }
            }
        }
    }

    /// `adjacent_disorder` answers the place inside a piece of the first line whose answer
    /// is behind the answer of the line in front, and None where the piece holds nothing
    /// out of order: a piece of no bytes, of one line, or of lines that follow one another.
    #[test]
    fn adjacent_disorder_answers_the_place_of_the_line_that_stands_behind_its_neighbor() {
        let apart = |one: &[u8], two: &[u8]| one > two;
        let fold = |one: &[u8], two: &[u8]| one >= two;
        assert_eq!(adjacent_disorder(b"", b'\n', apart), None);
        assert_eq!(adjacent_disorder(b"alone", b'\n', apart), None);
        assert_eq!(adjacent_disorder(b"alone\n", b'\n', apart), None);
        assert_eq!(
            adjacent_disorder(b"apple\nbanana\ncherry\ndurian\n", b'\n', apart),
            None
        );
        assert_eq!(
            adjacent_disorder(b"\nalready\nempty", b'\n', apart),
            None,
            "an empty line leads and an open line follows, and neither is behind the other"
        );
        assert_eq!(adjacent_disorder(b"banana\napple\n", b'\n', apart), Some(7));
        assert_eq!(
            adjacent_disorder(b"apple\nbanana\napple", b'\n', apart),
            None,
            "the bytes behind the last terminator are no line, as in a split"
        );
        assert_eq!(
            adjacent_disorder(b"apple\nbanana\nbanana\n", b'\n', fold),
            Some(13),
            "a fold answers two lines that are equal as neighbors to fold"
        );
        assert_eq!(
            adjacent_disorder(b"a\n\n", b'\n', fold),
            Some(2),
            "the empty line behind the first terminator is a line of the piece"
        );
        assert_eq!(
            adjacent_disorder(b"a\nb\n", b'\n', fold),
            None,
            "a fold leaves lines that differ alone"
        );
    }

    #[test]
    fn the_check_does_not_depend_on_where_a_read_ends() {
        // The lines ascend, and some are longer than the buffer.
        let mut text = Vec::new();
        for number in 0..3_000 {
            let length = if number % 1_000 == 7 {
                3 * CHECK_READ
            } else {
                number * 13 % 200
            };
            text.extend(format!("{number:08}{}\n", "x".repeat(length)).into_bytes());
        }
        let mut open = text.clone();
        open.push(b'0');
        for most in [1, 7, 4096, usize::MAX] {
            let check =
                |text| first_out_of_order(Pieces { text, most }, b'\n', false, true).unwrap();
            assert_eq!(check(&text), None, "reads of {most}");
            let found = Disorder {
                number: 3_001,
                line: b"0".to_vec(),
            };
            assert_eq!(check(&open), Some(found), "reads of {most}");
        }
    }
}
