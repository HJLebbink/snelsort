//! The sort of more data than memory holds, in runs.
//!
//! A run holds one read of the inputs, sorted by the sort of the caller. The runs go to temporary
//! files, and one merge writes the output, so the sort and the merge share the order, `-u` and
//! the batches. An input of at most two runs needs no temporary file, as the `ReadResult` of
//! `src/ext_sort/threaded.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license).
//!
//! Each of several threads reads, sorts and writes one run at a time ([`Spill`]). So the sorts, the
//! writes and the compress programs of several runs stand beside each other.

use std::cmp::Ordering;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::strsort::lines;

use crate::extsort::feeder::{Feeder, Source};
use crate::extsort::merge::{self, Sink};
use crate::extsort::pair::Pair;
use crate::extsort::reads::{Buffer, READS, Read as Reading, START, Stepping};
use crate::extsort::temp::{self, Temp};
use crate::extsort::{Batch, Budget, Error, HandBack, Input, Merging, Output, Scratch};

/// The bytes of text of the runs that stand in memory at one time, for a budget of few bytes.
const IN_WORK: usize = 8 * 1024 * 1024;

/// The fewest runs that stand in memory at one time.
const LEAST_IN_WORK: usize = 2;

/// The files that the start of a compress program opens for a moment beside the file of the run:
/// two pipes with two ends each.
const START_OF_A_PROGRAM: usize = 4;

/// The sorted lines of one run. A terminator ends each line.
#[derive(Default)]
pub(crate) struct Run {
    /// The buffer of the read.
    pub(crate) text: Vec<u8>,
    /// The start and the end of each line, in the order of the sort.
    pub(crate) bounds: Vec<(u32, u32)>,
}

impl Run {
    /// `lines` returns the count of lines.
    #[inline]
    pub(crate) fn lines(&self) -> usize {
        self.bounds.len()
    }

    /// `line` returns the line `index` without the terminator.
    #[inline]
    pub(crate) fn line(&self, index: usize) -> &[u8] {
        let (start, end) = self.bounds[index];
        &self.text[start as usize..end as usize]
    }

    /// `written` returns the line `index` with the terminator.
    #[inline]
    pub(crate) fn written(&self, index: usize) -> &[u8] {
        let (start, end) = self.bounds[index];
        &self.text[start as usize..=end as usize]
    }
}

/// The reads and the temporary files of a sort. The threads of the sort take turns.
struct Spill<'sort> {
    /// The reads in front of the reads of `chunks`, the last read first.
    ahead: Vec<Chunk>,
    chunks: Chunks,
    temp: &'sort mut Temp,
    scratch: &'sort Scratch,
    /// The temporary file of each run, in the order of the reads. A run in work has no file.
    written: Vec<Option<Source>>,
    /// The first failure, which ends the sort.
    failed: Option<Error>,
}

impl Spill<'_> {
    /// `next` returns the number of the next run, the read of the run, and the temporary file.
    /// `spare` is a buffer for the read.
    fn next(&mut self, spare: Vec<u8>) -> Result<Option<(usize, Chunk, Sink<'static>)>, Error> {
        let read = match self.ahead.pop() {
            Some(chunk) => Some(chunk),
            None => self.chunks.next(spare)?,
        };
        let Some(chunk) = read else {
            return Ok(None);
        };
        let sink = Sink::temporary(self.temp, self.scratch)?;
        self.written.push(None);
        Ok(Some((self.written.len() - 1, chunk, sink)))
    }
}

/// `spilled` sorts each read of `spill` with `sort_run`, on at most `threads` threads, and returns
/// the temporary files in the order of the reads.
///
/// The runs of a small budget are short, so one thread sorts a run. The runs of a large budget
/// share the threads. Each run in work holds a file open, so few free files allow few runs.
fn spilled<S>(
    spill: Spill<'_>,
    budget: Budget,
    threads: usize,
    sort_run: &S,
) -> Result<Vec<Source>, Error>
where
    S: Fn(&[&[u8]], usize) -> Vec<u64> + Sync,
{
    let most = threads.max(LEAST_IN_WORK);
    let in_work = (IN_WORK / budget.get().max(1)).clamp(LEAST_IN_WORK, most);
    let compresses = spill.scratch.compress_program.is_some();
    let kept = if compresses { START_OF_A_PROGRAM } else { 0 };
    let in_work = temp::free_files(kept).map_or(in_work, |free| in_work.min(free).max(1));
    let each = (threads / in_work).max(1);
    let terminator = spill.chunks.terminator;
    let shared = Mutex::new(spill);
    let turn =
        || -> MutexGuard<'_, Spill<'_>> { shared.lock().unwrap_or_else(PoisonError::into_inner) };
    let write = |Chunk { text, cut, .. }: &Chunk, mut sink: Sink<'static>| {
        let all = lines::split(&text[..*cut], terminator, each);
        let positions = sort_run(&all, each);
        match lines::write_ordered(sink.write(), &all, &positions, terminator, each) {
            Ok(()) => sink.settled(),
            Err(source) => Err(sink.wrote(source)),
        }
    };
    let work = || {
        let mut spare = Vec::new();
        loop {
            let mut spill = turn();
            if spill.failed.is_some() {
                return;
            }
            let (number, chunk, sink) = match spill.next(std::mem::take(&mut spare)) {
                Ok(Some(next)) => next,
                Ok(None) => return,
                Err(error) => {
                    spill.failed = Some(error);
                    return;
                }
            };
            drop(spill);
            let written = write(&chunk, sink);
            let mut spill = turn();
            match written {
                Ok(source) => spill.written[number] = Some(source),
                Err(error) => spill.failed = spill.failed.take().or(Some(error)),
            }
            spare = chunk.text;
        }
    };
    lines::map_parts(&vec![(); in_work], |()| work());
    let spill = shared.into_inner().unwrap_or_else(PoisonError::into_inner);
    match spill.failed {
        Some(error) => Err(error),
        None => Ok(spill.written.into_iter().flatten().collect()),
    }
}

/// `sorted` returns the run of `chunk` in the order of `sort_run`.
fn sorted<S>(chunk: Chunk, terminator: u8, threads: usize, sort_run: &S) -> Run
where
    S: Fn(&[&[u8]], usize) -> Vec<u64>,
{
    let Chunk { text, cut, .. } = chunk;
    let all = lines::split(&text[..cut], terminator, threads);
    let bound = |&position: &u64| {
        let line = all[position as usize];
        let start = line.as_ptr().addr() - text.as_ptr().addr();
        (start as u32, (start + line.len()) as u32)
    };
    let bounds = sort_run(&all, threads).iter().map(bound).collect();
    Run { text, bounds }
}

/// One read of the inputs.
struct Chunk {
    text: Vec<u8>,
    /// The end of the last whole line.
    cut: usize,
    /// Whether the read filled the buffer, `should_continue` of the reference. Otherwise the
    /// inputs ended.
    full: bool,
}

/// The inputs of a sort, in the reads of the reference.
struct Chunks {
    feeder: Feeder,
    terminator: u8,
    budget: Budget,
    /// The open line behind the last whole line of the read in front.
    carry: Vec<u8>,
    /// The lengths of the two buffers of the reference, which take turns. A buffer grows for a
    /// long line, and the length decides the end of a read.
    lengths: [usize; READS],
    reads: usize,
}

impl Chunks {
    /// `next` reads one run into the buffer `text`, or returns None at the end of the inputs.
    ///
    /// Each of the first [`READS`] reads starts with a new buffer of at most [`START`] bytes, with
    /// the budget as the cap. Each later read starts with the length of the buffer two reads in
    /// front, without a cap.
    fn next(&mut self, mut text: Vec<u8>) -> Result<Option<Chunk>, Error> {
        let turn = self.reads % READS;
        let budget = self.budget.get();
        let mut read = match self.reads < READS {
            true => Reading::new(Some(budget), budget.min(START), self.carry.len()),
            false => Reading::new(None, self.lengths[turn], self.carry.len()),
        };
        self.reads += 1;

        text.resize(read.room(), 0);
        text[..self.carry.len()].copy_from_slice(&self.carry);
        self.carry.clear();
        let (filled, cut, full) = self.read_run(&mut text, &mut read)?;
        self.lengths[turn] = read.room();
        if cut == 0 {
            return Ok(None);
        }
        // The positions of the lines of a run have 32 bits.
        if u32::try_from(cut).is_err() {
            let too_long = io::Error::new(io::ErrorKind::OutOfMemory, "a line is too long");
            return Err(Error::Read(too_long));
        }
        self.carry.extend_from_slice(&text[cut..filled]);
        Ok(Some(Chunk { text, cut, full }))
    }

    /// `read_run` reads one run into `text`, and returns the count of read bytes, the end of the
    /// last whole line, and whether the read filled the buffer.
    fn read_run(
        &mut self,
        text: &mut Vec<u8>,
        read: &mut Reading,
    ) -> Result<(usize, usize, bool), Error> {
        let terminator = self.terminator;
        self.feeder.begin_read();
        let mut filled = read.carried();
        loop {
            text.resize(read.room(), 0);
            filled = self.feeder.fill(text, filled)?;
            let buffer = Buffer {
                read: &text[..filled],
                spent: self.feeder.spent(),
                unplaced: self.feeder.unplaced(),
                terminator,
            };
            match read.look(&buffer) {
                Stepping::More => {}
                Stepping::Full { cut } => return Ok((filled, cut, true)),
                Stepping::Ended { cut } => {
                    // The last line of the inputs can stand without a terminator. The run adds
                    // one, so each line of a run ends at a terminator.
                    let cut = cut.unwrap_or(filled);
                    if cut == filled && filled != 0 && text[filled - 1] != terminator {
                        text.truncate(filled);
                        text.push(terminator);
                        return Ok((filled + 1, filled + 1, false));
                    }
                    return Ok((filled, cut, false));
                }
            }
        }
    }
}

/// `fits` tells whether `reads`, the first reads of an input, hold the whole input, and whether
/// `most` hands back such an input.
fn fits<C>(most: HandBack, reads: &[Chunk], merging: &Merging<'_, C>) -> bool {
    let (names, terminator) = (&merging.by_pairs, merging.format.terminator);
    let by_pairs = |read: &Chunk| {
        let parts = lines::parts(&read.text[..read.cut], terminator, merging.threads);
        lines::map_parts(&parts, |part| names.holds(part)).contains(&true)
    };
    match (most, reads) {
        (HandBack::OneBuffer, [only]) => !only.full,
        (HandBack::TwoBuffers, [_]) => true,
        (HandBack::TwoBuffers, [_, last]) => !last.full && !reads.iter().any(by_pairs),
        _ => false,
    }
}

/// `sort` sorts the lines of `inputs` into `output` with less memory than the inputs need.
///
/// Each run holds at most `budget` bytes of line text. `sort_run` returns the places of the lines
/// of one run in order, on at most the count of threads of the second argument. The runs go to
/// temporary files of `scratch`, and a merge writes the output by `merging`, as
/// [`merge`](merge::run). An input of at most two runs makes no temporary file. A run is written
/// without `print`, as `write_lines` of the reference, and the merge of the runs writes with
/// `print`, as the reference merges through the writer of the result.
///
/// With `hand_back`, an input of at most the named count of buffers comes back unsorted, each
/// input with a terminator at the end, and nothing is written. That serves a caller with a
/// faster sort in memory. None stands for a written output, also for inputs without a byte.
///
/// # Errors
///
/// The errors of [`merge`](merge::run).
#[allow(
    clippy::too_many_arguments,
    reason = "a sort needs the inputs, the output, the order, the budget and the temporary files"
)]
pub fn sort<C, S>(
    inputs: &[Input],
    output: &mut Output,
    merging: &Merging<'_, C>,
    budget: Budget,
    batch: Batch,
    scratch: &Scratch,
    sort_run: S,
    hand_back: Option<HandBack>,
) -> Result<Option<Vec<u8>>, Error>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
    S: Fn(&[&[u8]], usize) -> Vec<u64> + Sync,
{
    let terminator = merging.format.terminator;
    let mut temp = Temp::new();
    let mut chunks = Chunks {
        feeder: Feeder::new(
            inputs.iter().cloned().map(Source::Input).collect(),
            terminator,
        ),
        terminator,
        budget,
        carry: Vec::new(),
        lengths: [0; READS],
        reads: 0,
    };
    // The first two reads. A read that leaves room in the buffer is the last read.
    let mut reads: Vec<Chunk> = Vec::with_capacity(READS);
    while reads.len() < READS
        && reads.last().is_none_or(|read| read.full)
        && let Some(read) = chunks.next(Vec::new())?
    {
        reads.push(read);
    }
    if hand_back.is_some_and(|most| fits(most, &reads, merging)) {
        let mut reads = reads.into_iter();
        let mut text = Vec::new();
        if let Some(first) = reads.next() {
            text = first.text;
            text.truncate(first.cut);
        }
        reads.for_each(|second| text.extend_from_slice(&second.text[..second.cut]));
        return Ok(Some(text));
    }
    // With two full buffers, the reference asks for the folder of the temporary files, and merges
    // as files.
    let spills = reads.get(1).is_some_and(|second| second.full);
    let mut third = None;
    if spills {
        temp.reserve(scratch)?;
        third = chunks.next(Vec::new())?;
    }
    // The first write comes after the last read, so an output file that is an input needs no copy.
    let Some(third) = third else {
        // The first write empties the output file, so an input without a line leaves the file,
        // as the reference does.
        let mut sink = Sink::output(output);
        let sorted = |read| sorted(read, terminator, merging.threads, &sort_run);
        let mut runs = reads.into_iter().map(sorted);
        let runs = [(); READS].map(|()| runs.next().unwrap_or_default());
        let pair = Pair {
            runs: &runs,
            merging,
            as_files: spills,
        };
        pair.write(&mut sink)?;
        return sink.flush().map(|()| None);
    };
    reads.push(third);
    reads.reverse();
    let spill = Spill {
        ahead: reads,
        chunks,
        temp: &mut temp,
        scratch,
        written: Vec::new(),
        failed: None,
    };
    let sources = spilled(spill, budget, merging.threads, &sort_run)?;
    let merged = merge::merge(sources, output, merging, batch, scratch, &mut temp, false);
    merged.map(|()| None)
}
