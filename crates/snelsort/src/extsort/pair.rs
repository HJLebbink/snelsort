//! The merge of the two runs of a sort in memory, on several threads.
//!
//! Each step of the merge takes one line, so the merge stands at one [`Place`] after each count of
//! steps. A thread guesses the place by a search and takes the steps behind the place. Under an
//! order that is not transitive, the merge can reach another place. The merge then goes on from the
//! reached place, until the merge and the thread meet at one place. So the output is the output of
//! the merge on one thread, which asks the pairs of the reference.

use std::cmp::Ordering;
use std::io::{self, Write};

use crate::strsort::lines::LINES_PER_THREAD;

use crate::extsort::ahead::in_order;
use crate::extsort::merge::Sink;
use crate::extsort::run::Run;
use crate::extsort::{Build, Error, Merging};

/// The most steps of one thread between two writes. The merged lines of a thread wait in memory for
/// the write.
const MOST_LINES: usize = 1 << 16;

/// The count of steps from one place that a thread notes to the next.
const STEPS: usize = 1 << 8;

/// The count of the taken lines of each run.
type Place = [usize; 2];

/// Two runs, and the order of the lines.
pub(crate) struct Pair<'run, C> {
    pub(crate) runs: &'run [Run; 2],
    pub(crate) merging: &'run Merging<'run, C>,
    /// Whether the reference merges the runs as files, which decides the lines that `-u` drops
    /// ([`crate::extsort::heap::write_merged`]). The merge of two buffers in memory drops a line
    /// equal to the line written last, as `ext_sort/threaded.rs` of the reference.
    pub(crate) as_files: bool,
}

/// The lines that a thread merged from a guessed place.
struct Ahead {
    /// The places in front of each [`STEPS`] steps, each with the length of `text` at the place.
    noted: Vec<(Place, usize)>,
    text: Vec<u8>,
    /// The place behind the last step.
    end: Place,
}

/// The next line of one run, with the key of the line.
struct Head<'run> {
    run: &'run Run,
    index: usize,
    key: Vec<u8>,
    build: Build<'run>,
}

impl<'run> Head<'run> {
    /// `step_to` goes to the line `index`, or to the end of the run.
    #[inline]
    fn step_to(&mut self, index: usize) {
        self.index = index;
        if let Some(build) = self.build
            && index < self.run.lines()
        {
            self.key.clear();
            build(self.run.line(index), &mut self.key);
        }
    }

    /// `ordered` returns the bytes that the merge compares, or None at the end of the run.
    #[inline]
    fn ordered(&self) -> Option<&[u8]> {
        let line = (self.index < self.run.lines()).then(|| self.run.line(self.index))?;
        Some(match self.build {
            Some(_) => &self.key,
            None => line,
        })
    }
}

impl<C> Pair<'_, C>
where
    C: Fn(&[u8], &[u8]) -> Ordering + Sync,
{
    /// `write` writes the merged lines to `sink` on several threads. A merge with `-u` runs on
    /// one thread, because the dropped lines depend on the lines in front.
    ///
    /// # Errors
    ///
    /// A failed write, as [`Sink::wrote`] returns the error.
    pub(crate) fn write(&self, sink: &mut Sink<'_>) -> Result<(), Error> {
        let lines = self.runs.iter().map(Run::lines).sum();
        let threads = self.merging.threads.min(lines / LINES_PER_THREAD);
        let written = match threads < 2 || self.merging.format.unique {
            true => self.walk([0, 0], lines, sink.write()).map(drop),
            false => self.write_parts(lines, threads, sink.write()),
        };
        written.map_err(|source| sink.wrote(source))
    }

    /// `write_parts` writes the `lines` lines of both runs in parts that `threads` threads merge.
    fn write_parts(&self, lines: usize, threads: usize, sink: &mut impl Write) -> io::Result<()> {
        let most = lines.div_ceil(threads).min(MOST_LINES);
        let steps = |start: usize| most.min(lines - start);
        let parts = lines.div_ceil(most);
        let merged = |part: usize| {
            let start = part * most;
            let mut ahead = Ahead {
                noted: Vec::new(),
                text: Vec::new(),
                end: self.guess(start),
            };
            for step in (0..steps(start)).step_by(STEPS) {
                ahead.noted.push((ahead.end, ahead.text.len()));
                let steps = STEPS.min(steps(start) - step);
                ahead.end = self.walk(ahead.end, steps, &mut ahead.text)?;
            }
            Ok(ahead)
        };
        let mut place = [0, 0];
        let failed = in_order(parts, threads, merged, |part, ahead: io::Result<Ahead>| {
            let steps = steps(part * most);
            let reached = ahead.and_then(|ahead| self.join(place, steps, &ahead, sink));
            place = *reached.as_ref().unwrap_or(&place);
            reached.err()
        });
        failed.map_or(Ok(()), Err)
    }

    /// `join` writes the lines of the next `steps` steps from `place` to `sink`, and returns the
    /// reached place. `ahead` holds the same steps from a guessed place.
    fn join(
        &self,
        mut place: Place,
        steps: usize,
        ahead: &Ahead,
        sink: &mut impl Write,
    ) -> io::Result<Place> {
        for (step, &(guessed, start)) in (0..steps).step_by(STEPS).zip(&ahead.noted) {
            if guessed == place {
                return sink.write_all(&ahead.text[start..]).map(|()| ahead.end);
            }
            place = self.walk(place, STEPS.min(steps - step), sink)?;
        }
        Ok(place)
    }

    /// `heads` returns the line of each run at `place`.
    fn heads(&self, place: Place) -> [Head<'_>; 2] {
        [0, 1].map(|side| {
            let mut head = Head {
                run: &self.runs[side],
                index: 0,
                key: Vec::new(),
                build: self.merging.key.as_deref(),
            };
            head.step_to(place[side]);
            head
        })
    }

    /// `takes_second` tells whether the merge takes the line of the second run. A line of the first
    /// run wins an equal compare.
    #[inline]
    fn takes_second(&self, [first, second]: &[Head<'_>; 2]) -> bool {
        match (first.ordered(), second.ordered()) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(first), Some(second)) => (self.merging.compare)(second, first) == Ordering::Less,
        }
    }

    /// `guess` returns the place of the merge after `steps` steps, for a transitive order.
    fn guess(&self, steps: usize) -> Place {
        let [first, second] = self.runs;
        let mut low = steps.saturating_sub(second.lines());
        let mut high = steps.min(first.lines());
        while low < high {
            let middle = low.midpoint(high);
            match self.takes_second(&self.heads([middle, steps - middle - 1])) {
                true => high = middle,
                false => low = middle + 1,
            }
        }
        [low, steps - low]
    }

    /// `walk` writes the lines of the next `steps` steps from `place` to `sink`, and returns the
    /// reached place. For `-u`, the walk starts in front of the first line of the merge.
    fn walk(&self, place: Place, steps: usize, sink: &mut impl Write) -> io::Result<Place> {
        let mut heads = self.heads(place);
        let unique = self.merging.format.unique;
        // The compared bytes of the line that `-u` compares the next line with.
        let mut before: Option<Vec<u8>> = None;
        for _ in 0..steps {
            let head = &mut heads[usize::from(self.takes_second(&heads))];
            let ordered = head.ordered().filter(|_| unique);
            let repeat = match (&before, ordered) {
                (Some(before), Some(line)) => {
                    (self.merging.compare)(before, line) == Ordering::Equal
                }
                _ => false,
            };
            if !repeat {
                match self.merging.print {
                    Some(print) => print(sink, head.run.line(head.index))?,
                    None => sink.write_all(head.run.written(head.index))?,
                }
            }
            if let Some(line) = ordered.filter(|_| !repeat || self.as_files) {
                line.clone_into(before.get_or_insert_default());
            }
            head.step_to(head.index + 1);
        }
        Ok(heads.map(|head| head.index))
    }
}

#[cfg(test)]
mod tests {
    use super::{LINES_PER_THREAD, MOST_LINES, Pair, Place};
    use crate::extsort::run::Run;
    use crate::extsort::{ByPairs, Format, Merging};
    use std::cmp::Ordering;
    use std::sync::Arc;

    /// `run` returns the run of `numbers`, one number on each line.
    fn run(numbers: impl Iterator<Item = u32>) -> Run {
        let (mut text, mut bounds) = (Vec::new(), Vec::new());
        for number in numbers {
            let start = text.len() as u32;
            text.extend(format!("{number:06}").bytes());
            bounds.push((start, text.len() as u32));
            text.push(b'\n');
        }
        Run { text, bounds }
    }

    /// `merged` returns the merge of a queue of each run, the plain form of a merge.
    fn merged(runs: &[Run; 2], compare: impl Fn(&[u8], &[u8]) -> Ordering) -> Vec<u8> {
        let (mut place, mut text): (Place, _) = ([0, 0], Vec::new());
        while place != [runs[0].lines(), runs[1].lines()] {
            let line = |side: usize| {
                (place[side] < runs[side].lines()).then(|| runs[side].line(place[side]))
            };
            let side = match (line(0), line(1)) {
                (Some(first), Some(second)) => {
                    usize::from(compare(second, first) == Ordering::Less)
                }
                (first, _) => usize::from(first.is_none()),
            };
            text.extend(runs[side].written(place[side]));
            place[side] += 1;
        }
        text
    }

    /// `parts` merges `runs` in the parts of `threads` threads, and returns the merge and the count
    /// of the parts with a wrong guess.
    fn parts<C>(runs: &[Run; 2], compare: C, threads: usize) -> (Vec<u8>, usize)
    where
        C: Fn(&[u8], &[u8]) -> Ordering + Sync,
    {
        let merging = Merging {
            format: Format {
                terminator: b'\n',
                unique: false,
            },
            compare,
            key: Some(Arc::new(|line: &[u8], key: &mut Vec<u8>| key.extend(line))),
            print: None,
            by_pairs: ByPairs::EveryLine,
            threads,
        };
        let pair = Pair {
            runs,
            merging: &merging,
            as_files: false,
        };
        let lines = runs[0].lines() + runs[1].lines();
        let mut text = Vec::new();
        pair.write_parts(lines, threads, &mut text).unwrap();
        let most = lines.div_ceil(threads).min(MOST_LINES);
        let wrong = |&start: &usize| {
            let reached = pair.walk([0, 0], start, &mut std::io::sink()).unwrap();
            pair.guess(start) != reached
        };
        let wrong = (0..lines).step_by(most).filter(wrong).count();
        (text, wrong)
    }

    #[test]
    fn the_threads_write_the_merge_of_one_thread() {
        let lines = 3 * LINES_PER_THREAD as u32;
        let even = || run((0..lines).map(|number| number / 5 * 2));
        for runs in [
            [even(), run((0..lines).map(|number| number / 7 * 3))],
            [even(), run(0..0)],
            [run(0..0), even()],
            [run(0..lines), run(lines..2 * lines)],
            [run(lines..2 * lines), run(0..lines)],
            [run((0..lines).map(|_| 1)), run((0..lines).map(|_| 1))],
            [run(0..lines), run((0..3).map(|number| number * 1_000))],
            [run(0..100_000), run((0..150_000).map(|number| number / 2))],
        ] {
            let expected = merged(&runs, Ord::cmp);
            for threads in [2, 3, 8] {
                assert!(parts(&runs, Ord::cmp, threads) == (expected.clone(), 0));
            }
        }
    }

    /// The last digit decides like stone, scissors and paper, so the search for a place goes wrong.
    #[test]
    fn a_wrong_guess_changes_no_line() {
        let digit = |line: &[u8]| line[line.len() - 1] % 3;
        let compare = |one: &[u8], two: &[u8]| match (digit(one) + 3 - digit(two)) % 3 {
            0 => one[..3].cmp(&two[..3]),
            1 => Ordering::Less,
            _ => Ordering::Greater,
        };
        let lines = 3 * LINES_PER_THREAD as u32;
        let runs = [
            run((0..lines).map(|number| number * 7)),
            run((0..lines).map(|number| number * 5 + number / 9)),
        ];
        let expected = merged(&runs, compare);
        let mut wrong = 0;
        for threads in [2, 3, 8] {
            let (text, guesses) = parts(&runs, compare, threads);
            assert!(text == expected);
            wrong += guesses;
        }
        assert!(wrong > 0, "no guess was wrong");
    }
}
