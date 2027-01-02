//! The different lines of a text, with the count of each different line, or with the number of the
//! different line for each line.
//!
//! A sort of a text with many repeats builds one key for each different line, and not one key for
//! each line.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, RandomState};
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::strsort::lines::{line_parts, map_parts};

/// The count of lines that is worth a sample.
const FEW: usize = 1 << 10;

/// The most lines of a sample.
const SAMPLE: usize = 1 << 17;

/// The most slots for the last lines of a text, a power of two.
const SLOTS: usize = 1 << 11;

/// The different lines of a text, each with the count of the line.
pub struct Counted {
    /// The place of the first line of each group of equal lines, in the order of the text.
    pub places: Vec<usize>,
    /// How often the text holds each line of `places`.
    pub counts: Vec<usize>,
}

impl Counted {
    /// `of` returns the different lines of `all`, on at most `threads` threads, or None for lines
    /// with fewer than `repeats` lines for each different line. Each thread holds a table of all
    /// different lines, so `repeats` is large.
    ///
    /// ```
    /// use snelsort::strsort::different::Counted;
    ///
    /// let found = Counted::of(&[b"b", b"a", b"b", b"b"], 2, 1).expect("two different lines");
    /// assert_eq!(found.places, [0, 1]);
    /// assert_eq!(found.counts, [3, 1]);
    /// assert!(Counted::of(&[b"b", b"a", b"b"], 2, 1).is_none());
    /// ```
    #[must_use]
    pub fn of(all: &[&[u8]], repeats: usize, threads: usize) -> Option<Counted> {
        let found = estimate(all, repeats)?;
        let parts = line_parts(all.len(), threads);
        let count = |part: &Range<usize>| Counted::sum(all, part.clone(), found, |_| 1);
        if parts.len() < 2 {
            return count(&(0..all.len()));
        }
        let (mut places, mut counts) = (Vec::new(), Vec::new());
        for part in map_parts(&parts, count) {
            let part = part?;
            places.extend(part.places);
            counts.extend(part.counts);
        }
        let lines: Vec<&[u8]> = places.iter().map(|&place| all[place]).collect();
        let mut sum = Counted::sum(&lines, 0..lines.len(), found, |at| counts[at])?;
        for place in &mut sum.places {
            *place = places[*place];
        }
        Some(sum)
    }

    /// `sum` returns the different lines of the lines of `all` at `places`, each with the sum of
    /// `count` over the places of the line, or None for more different lines than `found` allows.
    fn sum(
        all: &[&[u8]],
        places: Range<usize>,
        found: Estimate,
        count: impl Fn(usize) -> usize,
    ) -> Option<Counted> {
        let (mut firsts, mut counts) = (Vec::new(), Vec::new());
        let Estimate { most, different } = found;
        numbered(all, places, most, different, |place, number| {
            match counts.get_mut(number as usize) {
                Some(sum) => *sum += count(place),
                None => {
                    firsts.push(place);
                    counts.push(count(place));
                }
            }
        })?;
        Some(Counted {
            places: firsts,
            counts,
        })
    }
}

/// The different lines of a text, and the number of the different line for each line.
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
        let Estimate { most, different } = estimate(all, repeats)?;
        let parts = line_parts(all.len(), threads);
        if parts.len() < 2 {
            let mut numbers = Vec::with_capacity(all.len());
            let hold = |_, number| numbers.push(number);
            let lines = numbered(all, 0..all.len(), most, different, hold)?;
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
            numbered(all, places(share), most, different / count, hold)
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

/// The count of the different lines of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Estimate {
    /// The most different lines of a text with enough repeats.
    most: usize,
    /// About how many different lines the text has.
    different: usize,
}

/// `estimate` returns the count of the different lines of `all`, or None where a sample of the lines
/// stands for a text with fewer than `repeats` lines for each different line.
///
/// The lines that the sample holds once and twice tell how many different lines the sample misses
/// (the estimate of Chao). The count of the different lines of the sample alone says little: a few
/// frequent lines hide that every other line of the text is different.
fn estimate(all: &[&[u8]], repeats: usize) -> Option<Estimate> {
    let most = (all.len() / repeats.max(1)).min(u32::MAX as usize);
    if all.len() <= FEW || most == 0 {
        let different = most.min(all.len());
        return Some(Estimate { most, different });
    }
    // A text with just enough repeats shows enough lines twice in such a sample.
    let sample = (4 * all.len().isqrt()).max(most / 16).min(SAMPLE);
    let state = BuildHasherDefault::<DefaultHasher>::default();
    let places = (0..sample).map(|draw| state.hash_one(draw) as usize % all.len());
    let mut counts: Vec<usize> = Vec::new();
    numbered(all, places, usize::MAX, sample, |_, number| {
        match counts.get_mut(number as usize) {
            Some(count) => *count += 1,
            None => counts.push(1),
        }
    });
    let lines_with = |count: usize| counts.iter().filter(|&&found| found == count).count();
    let (once, twice) = (lines_with(1), lines_with(2));
    let missed = once * once.saturating_sub(1) / (2 * (twice + 1));
    let different = counts.len() + missed;
    (different <= most).then_some(Estimate { most, different })
}

/// The bytes at both ends of a line. A line of at most [`Ends::WHOLE`] bytes has no other byte.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ends {
    front: u64,
    back: u64,
    length: usize,
}

impl Ends {
    const WHOLE: usize = 16;

    /// `of` returns the ends of `line`.
    #[inline]
    fn of(line: &[u8]) -> Ends {
        let length = line.len();
        let (front, back) =
            if let (Some(&front), Some(&back)) = (line.first_chunk(), line.last_chunk()) {
                (u64::from_ne_bytes(front), u64::from_ne_bytes(back))
            } else if let (Some(&front), Some(&back)) = (line.first_chunk(), line.last_chunk()) {
                let number = |bytes: [u8; 4]| u64::from(u32::from_ne_bytes(bytes));
                (number(front), number(back))
            } else if let (Some(&front), Some(&back)) = (line.first(), line.last()) {
                (
                    u64::from(front) << 8 | u64::from(line[length / 2]),
                    back.into(),
                )
            } else {
                (0, 0)
            };
        Ends {
            front,
            back,
            length,
        }
    }

    /// `slot` returns the slot of the line for `slots` slots, a power of two.
    #[inline]
    fn slot(self, slots: usize) -> usize {
        let ends = self.front ^ self.back.rotate_left(32) ^ self.length as u64;
        (ends.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & (slots - 1)
    }
}

/// `numbered` returns the different lines of the lines of `all` at `places`, or None for more than
/// `most` different lines. `hold` takes each place and the number of the line. The table starts with
/// room for `room` lines, because a table that grows hashes each line again.
///
/// A slot holds the number of the last line that came to the slot. So most lines of a text with many
/// repeats need one compare, and no hash of the whole line. The table answers for every other line,
/// also where a text sends many lines to one slot.
fn numbered<'text>(
    all: &[&'text [u8]],
    places: impl Iterator<Item = usize>,
    most: usize,
    room: usize,
    mut hold: impl FnMut(usize, u32),
) -> Option<Vec<&'text [u8]>> {
    let mut known: HashMap<&[u8], u32> = HashMap::with_capacity(room);
    let mut lines: Vec<&[u8]> = Vec::new();
    // A short walk does not pay for many slots.
    let count = (places.size_hint().0 / 16 + 1)
        .next_power_of_two()
        .min(SLOTS);
    let mut slots: Vec<Option<(Ends, u32)>> = vec![None; count];
    for place in places {
        let line = all[place];
        let ends = Ends::of(line);
        let slot = &mut slots[ends.slot(count)];
        if let Some((last, number)) = *slot
            && last == ends
            && (ends.length <= Ends::WHOLE || lines[number as usize] == line)
        {
            hold(place, number);
            continue;
        }
        let number = match known.entry(line) {
            Entry::Occupied(found) => *found.get(),
            Entry::Vacant(_) if lines.len() == most => return None,
            Entry::Vacant(free) => {
                lines.push(line);
                *free.insert(lines.len() as u32 - 1)
            }
        };
        *slot = Some((ends, number));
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

                let counted = Counted::of(&all, 3, threads).expect("enough repeats");
                let mut first: HashMap<&[u8], (usize, usize)> = HashMap::new();
                for (place, line) in all.iter().enumerate() {
                    first.entry(line).or_insert((place, 0)).1 += 1;
                }
                let mut groups: Vec<(usize, usize)> = first.into_values().collect();
                groups.sort_unstable();
                let found = counted.places.into_iter().zip(counted.counts);
                assert!(found.eq(groups), "{count}, {threads} threads");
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
                assert!(Counted::of(&all, 3, threads).is_none());
                assert!(Counted::of(&all[..10_000], 10_001, threads).is_none());
            }
        }
    }

    /// A tenth of the lines are five short lines, and every other line is different.
    #[test]
    fn a_few_frequent_lines_hide_no_different_lines() {
        let line = |place: usize| match place % 10 {
            0 => (place / 10 % 5).to_string(),
            _ => format!("line {place}"),
        };
        for count in [2_000, 60_000, 1_000_000] {
            let texts: Vec<String> = (0..count).map(line).collect();
            let all: Vec<&[u8]> = texts.iter().map(String::as_bytes).collect();
            assert!(estimate(&all, 4).is_none(), "{count} lines");
            let all: Vec<&[u8]> = (0..count).map(|place| all[place / 5]).collect();
            let found = estimate(&all, 2).expect("each line stands five times");
            let near = count / 8..count / 3;
            assert!(near.contains(&found.different), "{count} lines: {found:?}");
        }
    }
}
