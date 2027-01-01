//! The merge of plain files on several threads, for lines of a transitive order.
//!
//! Lines of the inputs, the splitters, cut the output into parts. A search in each file finds the
//! lines in front of a splitter, so each part reads one range of each file, and the threads merge
//! the parts at the same time.
//!
//! The splitters come from samples of the lines, which stand in memory. So a first search cuts the
//! output into segments, and one search for the parts of a segment runs at a time ([`Search`]).
//!
//! A merge never sorts: from a file out of order, `sort` of uutils takes each next line. So each
//! thread checks the order of the ranges. A part with a range out of order or with a failed read is
//! not written, and a merge on one thread goes on from the start of the part ([`Left`]).

use std::cmp::Ordering;
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::ops::{Range, RangeInclusive};
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::strsort::file::read_at;
use crate::strsort::lines::map_parts;
use memchr::{memchr, memrchr};

use crate::extsort::ahead::in_order;
use crate::extsort::cursor::{AheadCursor, Cursor, Next};
use crate::extsort::feeder::{Prepared, Room};
use crate::extsort::heap::write_merged;
use crate::extsort::{ByPairs, Error, Merging};

/// The fewest files, or the fewest bytes, of a merge in parts. In a merge of few files, the threads
/// of the files do most of the work, and one thread merges as fast.
const MANY_FILES: usize = 8;
const MANY_BYTES: u64 = 32 * 1024 * 1024;

/// The bytes of one part for each file, so the search in a file stays short beside the merge.
const BYTES_PER_FILE: usize = 16 * 1024;

/// The fewest and the most bytes of one part. Merged parts wait in memory for the write.
const PART: Range<usize> = 256 * 1024..4 * 1024 * 1024;

/// The bytes of the pieces of every file that one thread reads at a time. The pieces stay in the
/// cache of a core.
const IN_WORK: usize = 256 * 1024;

/// The fewest and the most bytes of one piece of a file.
const PIECE: Range<usize> = 4 * 1024..64 * 1024;

/// The fewest and the most samples for each part. The samples of the files decide the splitters. A
/// part has one sample for each file, because many samples shorten the search in a file.
const SAMPLES: RangeInclusive<usize> = 8..=256;

/// The bytes between two samples of a file, for each byte of the sample in front. So the samples of
/// long lines hold at most one byte in `SPACING` of the files.
const SPACING: u64 = 16;

/// A part of more than `MOST` times the planned bytes goes to the merge on one thread.
const MOST: usize = 16;

/// The bytes of one read of a search.
const PROBE: usize = 4 * 1024;

/// The limits of the memory of one search for splitters, for files of any size and for lines of any
/// length.
#[derive(Clone, Copy)]
struct Search {
    /// The bytes of the output whose parts one search finds.
    segment: u64,
    /// The most bytes of the samples. More bytes go to the merge on one thread.
    samples: usize,
}

const SEARCH: Search = Search {
    segment: 1 << 30,
    samples: 128 * 1024 * 1024,
};

/// The place where a merge on one thread goes on.
pub(crate) struct Left {
    /// The place of the next line of each file.
    pub(crate) places: Vec<u64>,
    /// The compared bytes of the line taken last, for `-u`.
    pub(crate) before: Option<Vec<u8>>,
    /// The bytes of the merged lines from `places` on that the parts wrote. The merge drops the
    /// bytes.
    pub(crate) written: u64,
}

impl Left {
    /// `all` returns the start of `files` files.
    fn all(files: usize) -> Left {
        Left {
            places: vec![0; files],
            before: None,
            written: 0,
        }
    }
}

/// A line of an input.
struct Sample {
    file: usize,
    place: u64,
    /// The compared bytes of the line.
    ordered: Vec<u8>,
}

/// The merged lines of one part.
struct Part {
    text: Vec<u8>,
    /// The compared bytes of the last line, for `-u`.
    last: Option<Vec<u8>>,
}

/// Plain files, and the order of the lines.
struct Ranges<'files, C> {
    files: &'files [(&'files File, u64)],
    merging: &'files Merging<'files, C>,
    /// The planned bytes of one part.
    part: usize,
    search: Search,
    /// The buffers of written parts. New memory for each part costs more time than the copy of the
    /// lines.
    spare: Mutex<Vec<Vec<u8>>>,
}

/// `merge` writes the lines of `files` to `sink`. The answer names the lines that a merge on one
/// thread writes: every line for few files of few bytes, for a file that is not plain, and for
/// `--debug`, and no line for None.
///
/// # Errors
///
/// A failed write to `sink`.
pub(crate) fn merge<C>(
    files: &[&File],
    merging: &Merging<'_, C>,
    sink: &mut impl Write,
) -> io::Result<Option<Left>>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    let all = Left::all(files.len());
    let every_line = matches!(merging.by_pairs, ByPairs::EveryLine);
    if every_line || merging.print.is_some() || merging.threads < 2 {
        return Ok(Some(all));
    }
    // A file of `/proc` names no size.
    let sized = |file: &&'_ File| {
        let metadata = file.metadata().ok()?;
        (metadata.is_file() && metadata.len() > 0).then_some(metadata.len())
    };
    let Some(sizes) = files.iter().map(sized).collect::<Option<Vec<u64>>>() else {
        return Ok(Some(all));
    };
    let bytes: u64 = sizes.iter().sum();
    if files.len() < MANY_FILES && bytes < MANY_BYTES || bytes < 2 * part_of(files.len()) as u64 {
        return Ok(Some(all));
    }
    let files: Vec<(&File, u64)> = files.iter().copied().zip(sizes).collect();
    in_parts(&files, merging, SEARCH, sink)
}

/// `part_of` returns the planned bytes of one part of a merge of `files` files.
fn part_of(files: usize) -> usize {
    (files * BYTES_PER_FILE).clamp(PART.start, PART.end)
}

/// `span` returns the bytes between the places `from` and `to` of the files, or None where the
/// places of a file cross, which only a file out of order gives.
fn span(from: &[u64], to: &[u64]) -> Option<u64> {
    let bytes = |(from, to): (&u64, &u64)| to.checked_sub(*from);
    from.iter().zip(to).map(bytes).sum()
}

/// `map_all` returns the answer of `map` for each of `items`, on at most `threads` threads, or None
/// where one answer is None.
fn map_all<Item: Sync, Answer: Send>(
    items: &[Item],
    threads: usize,
    map: impl Fn(&Item) -> Option<Answer> + Sync,
) -> Option<Vec<Answer>> {
    let shares: Vec<&[Item]> = items.chunks(items.len().div_ceil(threads).max(1)).collect();
    let answers = map_parts(&shares, |share| share.iter().map(&map).collect());
    let answers: Option<Vec<Vec<Answer>>> = answers.into_iter().collect();
    Some(answers?.into_iter().flatten().collect())
}

/// `in_parts` merges `files`, each with the size, as [`merge`].
fn in_parts<C>(
    files: &[(&File, u64)],
    merging: &Merging<'_, C>,
    search: Search,
    sink: &mut impl Write,
) -> io::Result<Option<Left>>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    let ranges = Ranges {
        files,
        merging,
        part: part_of(files.len()),
        search,
        spare: Mutex::new(Vec::new()),
    };
    let mut left = Left::all(files.len());
    let ends: Vec<u64> = files.iter().map(|&(_, size)| size).collect();
    let Some(segments) = ranges.cuts(&left.places, &ends, search.segment) else {
        return Ok(Some(left));
    };
    for segment in segments.windows(2) {
        left.places.clone_from(&segment[0]);
        let Some(cuts) = ranges.cuts(&segment[0], &segment[1], ranges.part as u64) else {
            return Ok(Some(ranges.rest(left)));
        };
        if let Some(places) = ranges.write(&cuts, &mut left, sink)? {
            left.places = places;
            return Ok(Some(ranges.rest(left)));
        }
    }
    Ok(None)
}

impl<C> Ranges<'_, C>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    /// `write` merges the parts between the places of `cuts` and writes the parts in order. The
    /// answer is the start of the first part that the threads cannot merge. `left` holds the
    /// compared bytes of the line in front of the parts, and then of the last written line, and
    /// counts the written bytes.
    fn write(
        &self,
        cuts: &[Vec<u64>],
        left: &mut Left,
        sink: &mut impl Write,
    ) -> io::Result<Option<Vec<u64>>> {
        let parts = cuts.len() - 1;
        let merged = |part: usize| self.merged(&cuts[part], &cuts[part + 1]);
        let ended = in_order(parts, self.merging.threads, merged, |part, merged| {
            let Some(Part { text, last }) = merged else {
                return Some(Ok(cuts[part].clone()));
            };
            let repeated = match &left.before {
                Some(before) => self.repeated(before, &text),
                None => 0,
            };
            // A part holds the splitter at the start, so a part has a last line.
            left.before = last;
            left.written += (text.len() - repeated) as u64;
            let written = sink.write_all(&text[repeated..]);
            self.spares().push(text);
            written.err().map(Err)
        });
        ended.transpose()
    }

    /// `rest` returns what one thread merges behind the parts of `left`. The place of a line of
    /// [`Merging::by_pairs`] depends on every pair of the merge, so such a merge starts again.
    fn rest(&self, left: Left) -> Left {
        match self.merging.by_pairs {
            ByPairs::NoLine => Left { written: 0, ..left },
            ByPairs::Named(_) | ByPairs::EveryLine => Left {
                written: left.written,
                ..Left::all(self.files.len())
            },
        }
    }

    /// `spares` returns the buffers of written parts.
    fn spares(&self) -> MutexGuard<'_, Vec<Vec<u8>>> {
        self.spare.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `repeated` returns the bytes of the first line of `text`, where `-u` drops the line behind
    /// the line `before`. A part holds no second line equal to the first line.
    fn repeated(&self, before: &[u8], text: &[u8]) -> usize {
        let Some(end) = memchr(self.merging.format.terminator, text) else {
            return 0;
        };
        match (self.merging.compare)(before, &self.ordered(&text[..end])) {
            Ordering::Equal => end + 1,
            Ordering::Less | Ordering::Greater => 0,
        }
    }

    /// `ordered` returns the bytes that the merge compares of `line`.
    fn ordered(&self, line: &[u8]) -> Vec<u8> {
        let mut ordered = Vec::new();
        match &self.merging.key {
            Some(key) => key(line, &mut ordered),
            None => ordered.extend_from_slice(line),
        }
        ordered
    }

    /// `merged` merges the lines of each file between the places `from` and `to`, or returns None
    /// for a failed read, a line out of order, a line of [`Merging::by_pairs`], or too many bytes.
    fn merged(&self, from: &[u64], to: &[u64]) -> Option<Part> {
        let bytes = span(from, to)?;
        if bytes > (MOST * self.part) as u64 {
            return None;
        }
        let mut cursors = Vec::with_capacity(self.files.len());
        for (number, (&from, &to)) in from.iter().zip(to).enumerate() {
            // A merge also compares the lines of the part with the line behind the range.
            if self.names_the_line_at(number, to)? {
                return None;
            }
            let (file, _) = self.files[number];
            let pieces = self.pieces(file, from..to);
            let mut cursor = AheadCursor::new(pieces);
            cursor.locate().ok()?;
            cursors.push(cursor);
        }
        // The last line of a file can stand without a terminator.
        let mut text = self.spares().pop().unwrap_or_default();
        text.clear();
        text.reserve(bytes as usize + cursors.len());
        let mut last = None;
        let read = write_merged(&mut cursors, self.merging, &mut last, &mut text);
        matches!(read, Ok(None)).then_some(Part { text, last })
    }

    /// `names_the_line_at` tells whether the line at `place` in the file `file` is a line of
    /// [`Merging::by_pairs`], or returns None for a failed read.
    fn names_the_line_at(&self, file: usize, place: u64) -> Option<bool> {
        if matches!(self.merging.by_pairs, ByPairs::NoLine) {
            return Some(false);
        }
        let mut probe = self.probe(file);
        let line = probe.line(place, self.files[file].1).ok()?;
        Some(line.is_some_and(|(_, line)| self.merging.by_pairs.holds(line)))
    }

    /// `pieces` returns the lines of `file` in `range`, one piece at a time. A line out of order
    /// and a line of [`Merging::by_pairs`] are errors, as a failed read.
    fn pieces<'part>(&'part self, file: &'part File, mut range: Range<u64>) -> Next<'part> {
        let terminator = self.merging.format.terminator;
        let (key, compare) = (self.merging.key.as_deref(), &self.merging.compare);
        let least = (IN_WORK / self.files.len()).clamp(PIECE.start, PIECE.end);
        let (mut before, mut sized): (Option<Vec<u8>>, _) = (None, Room::default());

        Box::new(move || {
            let mut room = least as u64;
            let bytes = loop {
                let left = range.end - range.start;
                let mut bytes = vec![0; room.min(left) as usize];
                fill(file, &mut bytes, range.start).map_err(Error::Read)?;
                if room >= left {
                    break bytes;
                }
                // A line longer than the piece doubles the piece.
                match memrchr(terminator, &bytes) {
                    Some(last) => {
                        bytes.truncate(last + 1);
                        break bytes;
                    }
                    None => room *= 2,
                }
            };
            if bytes.is_empty() {
                return Ok(None);
            }
            range.start += bytes.len() as u64;
            if self.merging.by_pairs.holds(&bytes) {
                return Err(Error::Read(ErrorKind::InvalidData.into()));
            }
            let too_long = || Error::Read(ErrorKind::InvalidInput.into());
            let held = Prepared::of(bytes, terminator, key, &mut sized).ok_or_else(too_long)?;
            let first = |before: &Vec<u8>| compare(before, held.ordered(0)) != Ordering::Greater;
            if !before.as_ref().is_none_or(first) || !held.in_order(compare) {
                return Err(Error::Read(ErrorKind::InvalidData.into()));
            }
            before = Some(held.ordered(held.lines() - 1).to_vec());
            Ok(Some(held))
        })
    }

    /// `cuts` returns the place of each file in front of each part of about `part` bytes, from the
    /// places `from` up to the places `to`, which stand at the end. None stands for a file out of
    /// order, for a failed read, for a line of [`Merging::by_pairs`] among the samples, which a
    /// sort cannot order, and for too many bytes of samples.
    fn cuts(&self, from: &[u64], to: &[u64], part: u64) -> Option<Vec<Vec<u64>>> {
        let threads = self.merging.threads;
        let bytes = span(from, to)?;
        let parts = bytes.div_ceil(part);
        if parts < 2 {
            return Some(vec![from.to_vec(), to.to_vec()]);
        }
        let each = self.files.len().clamp(*SAMPLES.start(), *SAMPLES.end());
        let step = bytes.div_ceil(parts * each as u64).max(1);
        let numbers: Vec<usize> = (0..self.files.len()).collect();
        let held = AtomicUsize::new(0);
        let sampled = map_all(&numbers, threads, |&file| {
            self.samples(file, from[file]..to[file], step, &held)
        })?;
        let places = |samples: &Vec<Sample>| samples.iter().map(|sample| sample.place).collect();
        let places: Vec<Vec<u64>> = sampled.iter().map(places).collect();
        let mut samples: Vec<Sample> = sampled.into_iter().flatten().collect();
        samples.sort_by(|one, two| self.order(one, two));
        // Long lines give fewer samples.
        let each = (samples.len() / parts as usize).clamp(*SAMPLES.start(), each);

        // Each splitter, with the count of the samples of each file in front.
        let mut splitters: Vec<(&Sample, Vec<usize>)> = Vec::new();
        let mut counts = vec![0; self.files.len()];
        for (number, sample) in samples.iter().enumerate() {
            if number > 0 && number % each == 0 {
                splitters.push((sample, counts.clone()));
            }
            // The samples of a file in order stand in the order of the places.
            if places[sample.file][counts[sample.file]] != sample.place {
                return None;
            }
            counts[sample.file] += 1;
        }
        let found = map_all(&splitters, threads, |(splitter, counts)| {
            let place = |file: usize| {
                let (places, count) = (&places[file], counts[file]);
                let low = count.checked_sub(1).map_or(from[file], |last| places[last]);
                let high = places.get(count).copied().unwrap_or(to[file]);
                self.place_of(splitter, file, low..high)
            };
            (0..self.files.len()).map(place).collect()
        })?;
        let mut cuts = vec![from.to_vec()];
        cuts.extend(found);
        cuts.push(to.to_vec());
        Some(cuts)
    }

    /// `order` returns the order of two lines in the output: a line of an earlier file, and an
    /// earlier line of a file, wins an equal compare.
    fn order(&self, one: &Sample, two: &Sample) -> Ordering {
        let places = || (one.file, one.place).cmp(&(two.file, two.place));
        (self.merging.compare)(&one.ordered, &two.ordered).then_with(places)
    }

    /// `samples` returns the first line behind every `step` bytes of the file `file` between the
    /// places of `between`, and fewer lines where the lines are long. `held` counts the bytes of
    /// the samples of all files.
    fn samples(
        &self,
        file: usize,
        between: Range<u64>,
        step: u64,
        held: &AtomicUsize,
    ) -> Option<Vec<Sample>> {
        let mut probe = self.probe(file);
        let mut samples: Vec<Sample> = Vec::new();
        // The middle of the first step, so a file of one step has a sample too.
        let mut from = between.start + step / 2;
        while from < between.end {
            let Some((place, line)) = probe.line(from, between.end).ok()? else {
                break;
            };
            from = place + step.max(SPACING * line.len() as u64);
            if self.merging.by_pairs.holds(line) {
                return None;
            }
            let ordered = self.ordered(line);
            let bytes = held.fetch_add(ordered.len(), Atomic::Relaxed) + ordered.len();
            if bytes > self.search.samples {
                return None;
            }
            samples.push(Sample {
                file,
                place,
                ordered,
            });
        }
        Some(samples)
    }

    /// `place_of` returns the place in the file `file` of the first line that does not stand in
    /// front of `splitter` in the output. The line at the end of `between` does not stand in front,
    /// or is the end of the file.
    fn place_of(&self, splitter: &Sample, file: usize, between: Range<u64>) -> Option<u64> {
        let mut probe = self.probe(file);
        let Range {
            start: mut low,
            end: mut found,
        } = between;
        // No line starts from `high` to `found`.
        let mut high = found;
        while low < high {
            let middle = low.midpoint(high);
            match probe.line(middle, found).ok()? {
                None => high = middle,
                Some((place, line)) => {
                    let behind = place + line.len() as u64 + 1;
                    let ordered = self.ordered(line);
                    let line = Sample {
                        file,
                        place,
                        ordered,
                    };
                    match self.order(&line, splitter) {
                        Ordering::Less => low = behind,
                        Ordering::Equal | Ordering::Greater => (high, found) = (middle, place),
                    }
                }
            }
        }
        Some(found)
    }

    /// `probe` returns the reader of single lines of the file `file`.
    fn probe(&self, file: usize) -> Probe<'_> {
        let (file, size) = self.files[file];
        Probe {
            file,
            size,
            terminator: self.merging.format.terminator,
            from: 0,
            bytes: Vec::new(),
        }
    }
}

/// `fill` fills `bytes` with the bytes of `file` from `place` on. A file that became shorter is an
/// error.
fn fill(file: &File, bytes: &mut [u8], place: u64) -> io::Result<()> {
    match read_at(file, bytes, place)? == bytes.len() {
        true => Ok(()),
        false => Err(ErrorKind::UnexpectedEof.into()),
    }
}

/// The reader of single lines of a file.
struct Probe<'files> {
    file: &'files File,
    size: u64,
    terminator: u8,
    /// The place of the last read.
    from: u64,
    bytes: Vec<u8>,
}

impl Probe<'_> {
    /// `line` returns the first line that starts at `from` or behind and in front of `below`: the
    /// place and the bytes without the terminator.
    fn line(&mut self, from: u64, below: u64) -> io::Result<Option<(u64, &[u8])>> {
        let start = match from {
            0 => 0,
            // The byte in front of a line is a terminator.
            _ => self
                .terminator_from(from - 1)?
                .map_or(self.size, |found| found + 1),
        };
        if start >= below {
            return Ok(None);
        }
        let end = self.terminator_from(start)?.unwrap_or(self.size);
        let line = (start - self.from) as usize..(end - self.from) as usize;
        Ok(Some((start, &self.bytes[line])))
    }

    /// `terminator_from` returns the place of the first terminator from `place` on. The read bytes
    /// then hold every byte from `place` to the terminator.
    fn terminator_from(&mut self, place: u64) -> io::Result<Option<u64>> {
        let mut room = PROBE;
        loop {
            let held = self.from..self.from + self.bytes.len() as u64;
            if held.contains(&place) {
                let bytes = &self.bytes[(place - self.from) as usize..];
                if let Some(found) = memchr(self.terminator, bytes) {
                    return Ok(Some(place + found as u64));
                }
                if held.end == self.size {
                    return Ok(None);
                }
            }
            let end = (place + room as u64).min(self.size);
            self.from = place;
            self.bytes.resize((end - place) as usize, 0);
            fill(self.file, &mut self.bytes, place)?;
            room *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::fs::{self, File};
    use std::sync::{Arc, Mutex};

    use snelsort_testkit::Folder;

    use super::{PIECE, Ranges, SEARCH, Search, in_parts};
    use crate::extsort::cursor::{AheadCursor, Cursor};
    use crate::extsort::feeder::{Prepared, Room};
    use crate::extsort::heap::write_merged;
    use crate::extsort::{ByPairs, Format, Merging};

    /// A question about two keys.
    type Asks = fn(&[u8], &[u8]) -> Ordering;

    /// `merging` returns the order of the text in front of the first space, so lines with one key
    /// show the order of the files.
    fn merging(unique: bool, by_pairs: ByPairs) -> Merging<'static, Asks> {
        Merging {
            format: Format {
                terminator: b'\n',
                unique,
            },
            compare: |one, two| one.cmp(two),
            key: Some(Arc::new(|line: &[u8], key: &mut Vec<u8>| {
                key.extend(line.split(|&byte| byte == b' ').next().unwrap_or_default());
            })),
            print: None,
            by_pairs,
            threads: 4,
        }
    }

    /// A search of short segments, which few samples fill.
    const SHORT: Search = Search {
        segment: 700_000,
        samples: 1 << 20,
    };

    /// `named` returns the lines with an exclamation mark.
    fn named() -> ByPairs {
        ByPairs::Named(Arc::new(|text| text.contains(&b'!')))
    }

    /// `check` returns the answer of [`check_by`], which is one answer with and without the names
    /// of lines that `texts` do not hold.
    fn check(name: &str, texts: &[Vec<u8>]) -> bool {
        let whole = check_by(name, texts, &ByPairs::NoLine);
        assert_eq!(whole, check_by(name, texts, &named()), "{name}");
        whole
    }

    /// `check_by` merges `texts` as files, finishes the merge on one thread, and compares the
    /// output with a merge on one thread. The answer tells whether the ranges gave the whole
    /// output, for one segment and for short segments.
    fn check_by(name: &str, texts: &[Vec<u8>], by_pairs: &ByPairs) -> bool {
        let folder = Folder::new(&std::env::temp_dir(), &format!("ranges-{name}"));
        let file = |(number, text): (usize, &Vec<u8>)| {
            let path = folder.path().join(number.to_string());
            fs::write(&path, text).unwrap();
            File::open(path).unwrap()
        };
        let files: Vec<File> = texts.iter().enumerate().map(file).collect();
        let sizes = texts.iter().map(|text| text.len() as u64);
        let files: Vec<(&File, u64)> = files.iter().zip(sizes).collect();
        let mut whole = [true; 2];
        for (unique, short) in [(false, false), (true, false), (false, true), (true, true)] {
            let merging = merging(unique, by_pairs.clone());
            let from = |places: &[u64], before: &mut Option<Vec<u8>>, sink: &mut Vec<u8>| {
                let rest = |(text, &place): (&Vec<u8>, &u64)| {
                    let rest = text[place as usize..].to_vec();
                    let held =
                        Prepared::of(rest, b'\n', merging.key.as_deref(), &mut Room::default())
                            .unwrap();
                    let mut held = Some(held).filter(|held| held.lines() > 0);
                    let mut cursor = AheadCursor::new(Box::new(move || Ok(held.take())));
                    cursor.locate().unwrap();
                    cursor
                };
                let mut cursors: Vec<_> = texts.iter().zip(places).map(rest).collect();
                write_merged(&mut cursors, &merging, before, sink).unwrap();
            };
            let (mut expected, mut merged) = (Vec::new(), Vec::new());
            from(&vec![0; texts.len()], &mut None, &mut expected);
            let search = if short { SHORT } else { SEARCH };
            if let Some(mut left) = in_parts(&files, &merging, search, &mut merged).unwrap() {
                let mut rest = Vec::new();
                from(&left.places, &mut left.before, &mut rest);
                merged.extend(&rest[left.written as usize..]);
                whole[usize::from(short)] = false;
            }
            assert!(
                merged == expected,
                "{name}, -u {unique}, short segments {short}"
            );
        }
        assert_eq!(whole[0], whole[1], "{name}");
        whole[0]
    }

    /// `text` returns the lines of `numbers`, each with the number of the file behind.
    fn text(file: usize, numbers: impl Iterator<Item = usize>) -> Vec<u8> {
        let lines = numbers.map(|number| format!("{number:07} file {file}\n"));
        lines.collect::<String>().into_bytes()
    }

    #[test]
    fn the_parts_give_the_merge_of_one_thread() {
        let every = |step: usize| (0..200_000).step_by(step);
        assert!(check("two", &[text(0, every(5)), text(1, every(3))]));
        assert!(check("one", &[text(0, every(2))]));
        // Whole files behind each other, and a file of one line.
        assert!(check(
            "apart",
            &[text(0, 0..40_000), text(1, 5..6), text(2, 40_000..80_000)]
        ));
        // Few keys, so a splitter stands in the middle of equal lines of every file.
        let few = |file: usize| text(file, (0..30_000).map(|number| number / 7_000));
        assert!(check("few", &[few(0), few(1), few(2)]));
        let many: Vec<Vec<u8>> = (0..40).map(|file| text(file, every(20 + file))).collect();
        assert!(check("many", &many));
        // The last line of a file ends without a terminator.
        let mut open = [text(0, every(4)), text(1, every(3))];
        for text in &mut open {
            text.pop();
        }
        assert!(check("open", &open));
        // A line longer than every read of a search.
        let mut long = [text(0, every(4)), text(1, every(3))];
        long[1].extend([vec![b'x'; 100_000], b"\n".to_vec()].concat());
        long[0].extend(b"y\n");
        assert!(check("long", &long));
    }

    /// The samples stand in memory, so the samples of lines longer than a step must not hold the
    /// files.
    #[test]
    fn the_samples_of_long_lines_hold_a_small_part_of_the_files() {
        let folder = Folder::new(&std::env::temp_dir(), "ranges-samples");
        let file = |number: usize| {
            let line = |line: usize| format!("{:07}{}\n", 2 * line + number, "x".repeat(40_000));
            let path = folder.path().join(number.to_string());
            fs::write(&path, (0..200).map(line).collect::<String>()).unwrap();
            let file = File::open(path).unwrap();
            let size = file.metadata().unwrap().len();
            (file, size)
        };
        let files = [file(0), file(1)];
        let files: Vec<(&File, u64)> = files.iter().map(|(file, size)| (file, *size)).collect();
        let bytes: u64 = files.iter().map(|(_, size)| size).sum();
        let merging = Merging {
            key: None,
            ..merging(false, ByPairs::NoLine)
        };
        let ranges = |samples: usize| Ranges {
            files: &files,
            merging: &merging,
            part: super::part_of(files.len()),
            search: Search { samples, ..SEARCH },
            spare: Mutex::default(),
        };
        let cuts = |samples: usize| {
            let ends = [files[0].1, files[1].1];
            ranges(samples).cuts(&[0, 0], &ends, PIECE.end as u64)
        };
        assert!(cuts(bytes as usize / 10).is_some_and(|cuts| cuts.len() > 2));
        assert!(
            cuts(bytes as usize / 100).is_none(),
            "a full memory of samples"
        );
    }

    #[test]
    fn a_line_of_the_named_lines_goes_to_one_thread() {
        let lines = [0, 1, 2].map(|file| text(file, 0..60_000));
        // A byte behind the key of a line, in the first file and in the last part.
        for (file, line) in [(0, 0), (1, 30_000), (2, 59_990)] {
            let mut texts = lines.clone();
            texts[file][line * 15 + 9] = b'!';
            assert!(check_by("no names", &texts, &ByPairs::NoLine));
            assert!(!check_by("names", &texts, &named()));
        }
    }

    #[test]
    fn a_file_out_of_order_goes_to_one_thread() {
        let lines = |file| text(file, 0..60_000);
        let mut late = [lines(0), lines(1)];
        late[1].extend(b"0000003 late\n");
        assert!(!check("late", &late));
        let mut middle = [lines(0), lines(1), lines(2)];
        let place = middle[1].len() / 2 / 15 * 15;
        middle[1][place] = b'9';
        assert!(!check("middle", &middle));
        // The first line of the second piece is out of order.
        let edge = PIECE.end / 15;
        let numbers = (0..60_000).map(|number| if number == edge { number - 3 } else { number });
        assert!(!check("edge", &[lines(0), text(1, numbers)]));
        // Two halves, each in order.
        let twice = text(1, (0..60_000).chain(0..60_000));
        assert!(!check("twice", &[lines(0), twice]));
        assert!(!check("back", &[lines(0), text(1, (0..60_000).rev())]));
        // Each place of a sample is in order, and other lines are not.
        let turned = (0..60_000).map(|number| if number % 50 == 7 { number - 5 } else { number });
        assert!(!check("turned", &[lines(0), text(1, turned)]));
    }
}
