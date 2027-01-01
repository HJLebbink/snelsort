//! The different lines of a text, and the number of the different line for each line.
//!
//! A sort of a text with many repeats builds one key for each different line, and not one key for
//! each line.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, RandomState};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::strsort::lines::{line_parts, map_parts};

/// The count of lines that is worth a sample, and the most lines of a sample.
const SAMPLE: usize = 1 << 14;

/// The different lines of a text.
pub struct Different<'text> {
    /// Each line once.
    pub lines: Vec<&'text [u8]>,
    /// The place in `lines` of each line of the text.
    pub numbers: Vec<u32>,
}

impl<'text> Different<'text> {
    /// `of` returns the different lines of `all`, on at most `threads` threads, or None for lines
    /// with fewer than `repeats` lines for each different line. The order of the different lines
    /// follows the count of threads.
    ///
    /// ```
    /// use snelsort::strsort::different::Different;
    ///
    /// let found = Different::of(&[b"b", b"a", b"b", b"b"], 2, 1).expect("two different lines");
    /// assert_eq!(found.lines, [b"b", b"a"]);
    /// assert_eq!(found.numbers, [0, 1, 0, 0]);
    /// assert!(Different::of(&[b"b", b"a", b"b"], 2, 1).is_none());
    /// ```
    #[must_use]
    pub fn of(all: &[&'text [u8]], repeats: usize, threads: usize) -> Option<Different<'text>> {
        let most = (all.len() / repeats.max(1)).min(u32::MAX as usize);
        if all.len() > SAMPLE && most > 0 {
            // Lines drawn from `most` different lines hold about so many different lines. A sample
            // with more different lines stands for a text with more.
            let state = BuildHasherDefault::<DefaultHasher>::default();
            let sample = (4 * all.len().isqrt()).min(SAMPLE);
            let places = (0..sample).map(|draw| state.hash_one(draw) as usize % all.len());
            let drawn = sample as f64 / most as f64;
            let different = most as f64 * -(-drawn).exp_m1();
            numbered(all, places, different as usize, |_, _| ())?;
        }
        let parts = line_parts(all.len(), threads);
        if parts.len() < 2 {
            let mut numbers = Vec::with_capacity(all.len());
            let lines = numbered(all, 0..all.len(), most, |_, number| numbers.push(number))?;
            return Some(Different { lines, numbers });
        }
        // The hash of a line names the thread of the line, so all repeats have one thread.
        let (state, count) = (RandomState::new(), parts.len());
        let shares = map_parts(&parts, |part| {
            let room = |_| Vec::with_capacity(part.len() / count * 2);
            let mut shares: Vec<Vec<usize>> = (0..count).map(room).collect();
            for place in part.clone() {
                shares[(state.hash_one(all[place]) % count as u64) as usize].push(place);
            }
            shares
        });
        let places = |share: usize| shares.iter().flat_map(move |part| &part[share]).copied();
        let numbers: Vec<AtomicU32> = (0..all.len()).map(|_| AtomicU32::new(0)).collect();
        let shares: Vec<usize> = (0..count).collect();
        let found = map_parts(&shares, |&share| {
            let hold = |place: usize, number| numbers[place].store(number, Ordering::Relaxed);
            numbered(all, places(share), most, hold)
        });
        let found = found.into_iter().collect::<Option<Vec<_>>>()?;
        // The numbers of a share start behind the numbers of the shares in front.
        let mut firsts = Vec::with_capacity(count);
        let mut lines = Vec::new();
        for (share, own) in found.into_iter().enumerate() {
            firsts.push((share, lines.len() as u32));
            lines.extend(own);
        }
        if lines.len() > most {
            return None;
        }
        map_parts(&firsts, |&(share, first)| {
            for place in places(share) {
                let number = numbers[place].load(Ordering::Relaxed);
                numbers[place].store(first + number, Ordering::Relaxed);
            }
        });
        let numbers = numbers.into_iter().map(AtomicU32::into_inner).collect();
        Some(Different { lines, numbers })
    }
}

/// `numbered` returns the different lines of the lines of `all` at `places`, or None for more than
/// `most` different lines. `hold` takes each place and the number of the line.
fn numbered<'text>(
    all: &[&'text [u8]],
    places: impl Iterator<Item = usize>,
    most: usize,
    mut hold: impl FnMut(usize, u32),
) -> Option<Vec<&'text [u8]>> {
    let mut known: HashMap<&[u8], u32> = HashMap::new();
    let mut lines = Vec::new();
    for place in places {
        let line = all[place];
        let number = match known.entry(line) {
            Entry::Occupied(found) => *found.get(),
            Entry::Vacant(_) if lines.len() == most => return None,
            Entry::Vacant(free) => {
                lines.push(line);
                *free.insert(lines.len() as u32 - 1)
            }
        };
        hold(place, number);
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED};

    use super::*;

    #[test]
    fn each_line_has_the_number_of_the_same_line() {
        for (count, different) in [(0, 1), (3, 1), (5_000, 7), (60_000, 300), (60_000, 12_000)] {
            let mut rng = Rng::new(SEED);
            let texts: Vec<String> = (0..count)
                .map(|_| rng.below(different).to_string())
                .collect();
            let all: Vec<&[u8]> = texts.iter().map(String::as_bytes).collect();
            let mut wanted = all.clone();
            wanted.sort_unstable();
            wanted.dedup();
            for threads in [1, 2, 3, 8] {
                let found = Different::of(&all, 3, threads).expect("enough repeats");
                let named = found.numbers.iter().map(|&at| found.lines[at as usize]);
                assert!(named.eq(all.iter().copied()), "{count}, {threads} threads");
                let mut lines = found.lines;
                lines.sort_unstable();
                assert!(lines == wanted, "{count}, {threads} threads");
            }
        }
    }

    #[test]
    fn lines_with_few_repeats_have_no_numbers() {
        // The second half of the last text holds each line once, and the first half one line.
        let once = |place: usize| place.to_string();
        let half = |place: usize| place.saturating_sub(30_000).to_string();
        for line in [&once as &dyn Fn(usize) -> String, &half] {
            let texts: Vec<String> = (0..60_000).map(line).collect();
            let all: Vec<&[u8]> = texts.iter().map(String::as_bytes).collect();
            for threads in [1, 3, 8] {
                assert!(Different::of(&all, 3, threads).is_none());
                assert!(Different::of(&all[..10_000], 10_001, threads).is_none());
            }
        }
    }
}
