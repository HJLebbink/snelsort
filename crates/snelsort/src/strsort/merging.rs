// The functions below follow the functions of `src/slice/sort.rs` of the crate `rayon`,
// release 1.12.0, one for one. That file of `rayon` follows the stable sort of the Rust standard
// library. `rayon` is distributed under the MIT license or the Apache License, Version 2.0. The
// notice of the MIT license of `rayon` reads:
//
// Copyright (c) 2010 The Rust Project Developers
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software
// and associated documentation files (the "Software"), to deal in the Software without
// restriction, including without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
// Software is furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all copies or
// substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
// BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

//! The sort that the reference calls with `-s` or `-u` on: the stable merge sort that `rayon`
//! runs behind `par_sort_by`.
//!
//! An order that no key gives has no single answer for a circle of lines: where the sort leaves
//! each line depends on the pairs the sort asks, so a run of `-V` writes the bytes of the
//! reference only when the run asks the pairs of the reference in the order of the reference.
//! [`ordered_by_merging`] asks the pairs in the order of the reference, item for item, compare
//! for compare, copy for copy.
//!
//! The thread count stands outside the walk. The chunks of the walk and the merges of one round are
//! tasks for free threads, and a merge finds the split point of the merge below by a binary search,
//! so every question of the walk follows the count of items and the answers of the compares. No
//! question of the walk follows the count of threads: `rayon_core::join` hands the half of a merge
//! to another thread and asks nothing of that thread. The count of chunks follows the count of
//! items alone, because the reference cuts the items into pieces of `CHUNK_LENGTH` items whatever
//! the thread count, and the walk sorts every piece apart from the other pieces.

use crate::strsort::partition::insertion_sort_shift_left;
use crate::strsort::tasks::{self, Tasks};

/// The most items one insertion sort takes, which is the most items the whole walk takes without
/// a buffer.
const MAX_INSERTION: usize = 20;

/// The count of items one chunk of the walk holds, which is the count of items one run of the
/// run stack is built for.
const CHUNK_LENGTH: usize = 2000;

/// The fewest items that the sorted run of [`provide_sorted_batch`] may hold. An insertion sort
/// lengthens a streak of fewer items to `MIN_INSERTION_RUN` items, because an insertion sort
/// costs less than a merge for so few items.
const MIN_INSERTION_RUN: usize = 10;

/// The most items that both sides of one merge may hold while one thread merges the two sides
/// alone, without a split into two merges of the two halves.
const MAX_SEQUENTIAL_MERGE: usize = 5000;

/// What [`ordered_by_runs`] found in one chunk of the walk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The items of the chunk stood in order already.
    Ordered,
    /// The items of the chunk stood in the order behind the order of the walk, which the walk
    /// turns around.
    Backwards,
    /// The walk put the items of the chunk into order.
    Sorted,
}

/// `ordered_by_merging` puts `items` in the order that `less` gives the items, on at most
/// `threads` threads, and asks the pairs of the stable merge sort of the reference in the order
/// of the reference.
///
/// The sort keeps two items that `less` calls equal in the order the two came in, which is what
/// the reference does with such a pair under `-s` and under `-u`. `less` has to give one answer
/// for a pair of items on every call, and the walk reads no item except through `less`.
pub fn ordered_by_merging<Item: Copy + Send + Sync, Less>(
    items: &mut [Item],
    threads: usize,
    less: Less,
) where
    Less: Fn(&Item, &Item) -> bool + Copy + Send + Sync,
{
    let len = items.len();
    if len <= MAX_INSERTION {
        if len >= 2 {
            insertion_sort_shift_left(items, 1, less);
        }
        return;
    }

    // The buffer of the walk, as long as the items. The chunks and the merges of the chunks write
    // into the buffer, and the walk writes every place of the buffer before reading the place.
    let mut buffer = items.to_vec();

    if len <= CHUNK_LENGTH {
        if ordered_by_runs(items, &mut buffer, less) == Order::Backwards {
            items.reverse();
        }
        return;
    }

    // The threads sort the chunks, and `orders` records what the sort of each chunk found,
    // because the merge of the chunks reads that answer.
    let count_of_chunks = len.div_ceil(CHUNK_LENGTH);
    let mut orders = vec![Order::Sorted; count_of_chunks];
    let chunks = items.chunks_mut(CHUNK_LENGTH);
    let chunks = chunks.zip(buffer.chunks_mut(CHUNK_LENGTH)).zip(&mut orders);
    tasks::run(
        chunks,
        threads.min(count_of_chunks),
        |((chunk, buffer), order), _| {
            *order = ordered_by_runs(chunk, buffer, less);
        },
    );

    // A chunk that stood in order, and a chunk that stood in the order behind the order of the
    // walk, reach the merge of the chunks as one chunk each when the two run on without a break,
    // which is what the reference does with such a pair. A chunk that the walk put into order
    // stands alone, because the walk wrote into the chunk and cannot tell any more what the
    // chunk held.
    let mut bounds: Vec<(usize, usize)> = Vec::with_capacity(count_of_chunks);
    let mut chunk = 0;
    while chunk < count_of_chunks {
        let start = chunk * CHUNK_LENGTH;
        let mut end = (start + CHUNK_LENGTH).min(len);
        let found = orders[chunk];
        if found != Order::Sorted {
            while chunk + 1 < count_of_chunks {
                let next = orders[chunk + 1];
                if next == found && (next == Order::Backwards) == less(&items[end], &items[end - 1])
                {
                    chunk += 1;
                    end = (chunk * CHUNK_LENGTH + CHUNK_LENGTH).min(len);
                } else {
                    break;
                }
            }
        }
        if found == Order::Backwards {
            items[start..end].reverse();
        }
        bounds.push((start, end));
        chunk += 1;
    }

    merge_chunks(items, &mut buffer, &bounds, threads, less);
}

/// `ordered_by_runs` puts `items` in the order that `less` gives the items by building the ordered
/// runs of `items` and merging the runs into one another, which is the sort of one chunk.
/// `buffer` holds the room that one merge of two runs needs, which is the shorter of the two
/// runs. The answer tells whether the whole of `items` stood in order, stood in the order behind
/// the order of the walk, or had to be put into order.
///
/// [`collapse`] holds the two rules of the run stack: each run holds more items than the run on
/// top of the run, and each run holds more items than the two runs above together. The two rules
/// keep the merges of the walk within a count of rounds that grows with the logarithm of the
/// count of items.
fn ordered_by_runs<Item: Copy, Less>(items: &mut [Item], buffer: &mut [Item], less: Less) -> Order
where
    Less: Fn(&Item, &Item) -> bool + Copy,
{
    let len = items.len();
    let mut runs: Vec<Run> = Vec::new();
    let mut end = 0;
    let mut start = 0;

    while end < len {
        let (streak_end, was_reversed) = find_streak(&items[start..], less);
        end += streak_end;
        if start == 0 && end == len {
            return if was_reversed {
                Order::Backwards
            } else {
                Order::Ordered
            };
        }
        if was_reversed {
            items[start..end].reverse();
        }

        // A run of a few items costs more to merge than to insert, so an insertion sort adds the
        // items behind a short streak to the streak.
        end = provide_sorted_batch(items, start, end, less);
        runs.push(Run {
            start,
            len: end - start,
        });
        start = end;

        while let Some(place) = collapse(&runs, len) {
            let left = runs[place];
            let right = runs[place + 1];
            merge_runs(
                &mut items[left.start..right.start + right.len],
                left.len,
                buffer,
                less,
            );
            runs[place + 1] = Run {
                start: left.start,
                len: left.len + right.len,
            };
            runs.remove(place);
        }
    }

    Order::Sorted
}

/// One run of the run stack of [`ordered_by_runs`]: the place the run starts at and the count of
/// items of the run.
#[derive(Clone, Copy)]
struct Run {
    start: usize,
    len: usize,
}

/// `collapse` returns the place of the run that has to merge with the run behind that run, or None
/// while the run stack stands within the two rules of the reference. `stop` is the end of the
/// chunk, which the last run has to reach before the last two runs may stand beside each other on
/// the stack.
fn collapse(runs: &[Run], stop: usize) -> Option<usize> {
    let count = runs.len();
    if count >= 2
        && (runs[count - 1].start + runs[count - 1].len == stop
            || runs[count - 2].len <= runs[count - 1].len
            || (count >= 3 && runs[count - 3].len <= runs[count - 2].len + runs[count - 1].len)
            || (count >= 4 && runs[count - 4].len <= runs[count - 3].len + runs[count - 2].len))
    {
        if count >= 3 && runs[count - 3].len < runs[count - 1].len {
            Some(count - 3)
        } else {
            Some(count - 2)
        }
    } else {
        None
    }
}

/// `provide_sorted_batch` returns the end of the ordered run from `start` to `end` of `items`. An
/// insertion sort lengthens a run of fewer than [`MIN_INSERTION_RUN`] items to that count when
/// more items stand behind the run.
fn provide_sorted_batch<Item: Copy, Less>(
    items: &mut [Item],
    start: usize,
    mut end: usize,
    less: Less,
) -> usize
where
    Less: Fn(&Item, &Item) -> bool + Copy,
{
    let len = items.len();
    let streak = end - start;
    if streak < MIN_INSERTION_RUN && end < len {
        // The ordered run stays in place and the insertion sort shifts the items behind the run
        // into place, which costs less than turning the run of the streak.
        end = (start + MIN_INSERTION_RUN).min(len);
        insertion_sort_shift_left(&mut items[start..end], streak.max(1), less);
    }
    end
}

/// `find_streak` returns the count of items of the streak of ordered items that begins at the
/// front of `items`, and whether the streak runs down instead of up. The walk reads the first two
/// items of the streak before reading any other pair.
fn find_streak<Item: Copy, Less>(items: &[Item], less: Less) -> (usize, bool)
where
    Less: Fn(&Item, &Item) -> bool + Copy,
{
    let len = items.len();
    if len < 2 {
        return (len, false);
    }
    let mut end = 2;
    if less(&items[1], &items[0]) {
        while end < len && less(&items[end], &items[end - 1]) {
            end += 1;
        }
        (end, true)
    } else {
        while end < len && !less(&items[end], &items[end - 1]) {
            end += 1;
        }
        (end, false)
    }
}

/// `merge_runs` merges the two ordered runs `items[..middle]` and `items[middle..]` into `items`,
/// using the front of `buffer` as the room of the shorter of the two runs. The walk copies the
/// shorter run aside and traces both runs towards the end of the shorter side, which is what
/// keeps the copies of the merge to the shorter run.
fn merge_runs<Item: Copy, Less>(items: &mut [Item], middle: usize, buffer: &mut [Item], less: Less)
where
    Less: Fn(&Item, &Item) -> bool + Copy,
{
    let len = items.len();
    if middle <= len - middle {
        // The run in front is the shorter run, so the merge reads both runs from the front.
        buffer[..middle].copy_from_slice(&items[..middle]);
        let mut taken = 0;
        let mut written = 0;
        let mut back = middle;
        while taken < middle && back < len {
            if less(&items[back], &buffer[taken]) {
                items[written] = items[back];
                back += 1;
            } else {
                items[written] = buffer[taken];
                taken += 1;
            }
            written += 1;
        }
        items[written..written + middle - taken].copy_from_slice(&buffer[taken..middle]);
    } else {
        // The run behind is the shorter run, so the merge reads both runs from the end and writes
        // `items` from the end.
        buffer[..len - middle].copy_from_slice(&items[middle..]);
        let mut left = middle;
        let mut right = len - middle;
        let mut written = len;
        while left > 0 && right > 0 {
            if less(&buffer[right - 1], &items[left - 1]) {
                left -= 1;
                items[written - 1] = items[left];
            } else {
                right -= 1;
                items[written - 1] = buffer[right];
            }
            written -= 1;
        }
        items[left..left + right].copy_from_slice(&buffer[..right]);
    }
}

/// `merge_chunks` merges the ordered chunks of `items`, whose bounds are `chunks`. `buffer` is as
/// long as `items`.
///
/// The reference merges the two halves of the chunks by one call each, and then the two results.
/// The calls of one depth read and write disjoint places, so the walk takes one round for each
/// depth, the deepest round first. A round reads the array that the round before wrote, and the
/// last round writes `items`.
fn merge_chunks<Item: Copy + Send + Sync, Less>(
    items: &mut [Item],
    buffer: &mut [Item],
    chunks: &[(usize, usize)],
    threads: usize,
    less: Less,
) where
    Less: Fn(&Item, &Item) -> bool + Copy + Send + Sync,
{
    let threads = threads.min(items.len() / MAX_SEQUENTIAL_MERGE);
    let mut rounds = Vec::new();
    plan(chunks, 0, &mut rounds);
    for (depth, round) in rounds.iter().enumerate().rev() {
        let (source, mut target) = match depth % 2 == 0 {
            true => (&*buffer, &mut *items),
            false => (&*items, &mut *buffer),
        };
        let mut at = 0;
        let merges = round.iter().map(|&(start, middle, end)| {
            let behind = std::mem::take(&mut target).split_at_mut(start - at).1;
            let (own, behind) = behind.split_at_mut(end - start);
            (target, at) = (behind, end);
            Merge {
                left: &source[start..middle],
                right: &source[middle..end],
                target: own,
            }
        });
        tasks::run(merges, threads, |merge, tasks| {
            merge_ordered(merge, tasks, less)
        });
    }
}

/// `plan` adds the start, the middle and the end of each merge of `chunks` to the round of the
/// `depth` of the merge in `rounds`. A chunk without a partner goes into the array that the round
/// above reads, by a merge with an empty run. A chunk at an even depth stands there already.
fn plan(chunks: &[(usize, usize)], depth: usize, rounds: &mut Vec<Vec<(usize, usize, usize)>>) {
    if rounds.len() == depth {
        rounds.push(Vec::new());
    }
    let (start, end) = (chunks[0].0, chunks[chunks.len() - 1].1);
    if chunks.len() == 1 {
        if depth % 2 == 1 {
            rounds[depth].push((start, end, end));
        }
        return;
    }
    let (left, right) = chunks.split_at(chunks.len() / 2);
    rounds[depth].push((start, right[0].0, end));
    plan(left, depth + 1, rounds);
    plan(right, depth + 1, rounds);
}

/// The merge of two ordered runs into `target`, which holds place for both.
struct Merge<'walk, Item> {
    left: &'walk [Item],
    right: &'walk [Item],
    target: &'walk mut [Item],
}

/// `merge_ordered` runs `merge`. Two runs that together hold fewer items than
/// [`MAX_SEQUENTIAL_MERGE`] are merged by one thread, which is the point where the room that the
/// split costs stands above the room that the two halves save. The back half of a longer merge
/// becomes one of `tasks`.
fn merge_ordered<'walk, Item: Copy, Less>(
    mut merge: Merge<'walk, Item>,
    tasks: &Tasks<Merge<'walk, Item>>,
    less: Less,
) where
    Less: Fn(&Item, &Item) -> bool + Copy,
{
    loop {
        let Merge {
            left,
            right,
            target,
        } = merge;
        if left.is_empty() || right.is_empty() || target.len() < MAX_SEQUENTIAL_MERGE {
            return merge_two(left, right, target, less);
        }
        let (left_middle, right_middle) = split_for_merge(left, right, less);
        let (left, left_back) = left.split_at(left_middle);
        let (right, right_back) = right.split_at(right_middle);
        let (target, back) = target.split_at_mut(left_middle + right_middle);
        tasks.add(Merge {
            left: left_back,
            right: right_back,
            target: back,
        });
        merge = Merge {
            left,
            right,
            target,
        };
    }
}

/// `merge_two` writes the two ordered runs `left` and `right` into `target`, which holds place for
/// both. Of a pair that `less` calls equal, the item of `left` goes first, which is what keeps the
/// merge stable. The rest of the run that stands behind the run that is read out first is copied
/// behind what the loop wrote.
fn merge_two<Item: Copy, Less>(left: &[Item], right: &[Item], target: &mut [Item], less: Less)
where
    Less: Fn(&Item, &Item) -> bool,
{
    let (mut taken_left, mut taken_right, mut written) = (0, 0, 0);
    while taken_left < left.len() && taken_right < right.len() {
        if less(&right[taken_right], &left[taken_left]) {
            target[written] = right[taken_right];
            taken_right += 1;
        } else {
            target[written] = left[taken_left];
            taken_left += 1;
        }
        written += 1;
    }
    let rest = if taken_left == left.len() {
        &right[taken_right..]
    } else {
        &left[taken_left..]
    };
    target[written..].copy_from_slice(rest);
}

/// `split_for_merge` returns the count of leading items of `left` and of `right` that the front of
/// the merge of the two holds. The two counts come from a binary search of the longer run for the
/// middle item of the other run, which is the split that lets two threads merge the two runs
/// without asking one another.
fn split_for_merge<Item: Copy, Less>(left: &[Item], right: &[Item], less: Less) -> (usize, usize)
where
    Less: Fn(&Item, &Item) -> bool,
{
    let left_len = left.len();
    let right_len = right.len();
    if left_len >= right_len {
        let left_middle = left_len / 2;
        // The count of leading items of `right` that stand below the middle item of `left`.
        let mut low = 0;
        let mut high = right_len;
        while low < high {
            let middle = low + (high - low) / 2;
            if less(&right[middle], &left[left_middle]) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        (left_middle, low)
    } else {
        let right_middle = right_len / 2;
        // The count of leading items of `left` that stand below the middle item of `right`.
        let mut low = 0;
        let mut high = left_len;
        while low < high {
            let middle = low + (high - low) / 2;
            if less(&right[right_middle], &left[middle]) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        (low, right_middle)
    }
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED};

    use super::*;
    use crate::strsort::ordered_by_partitioning;

    /// The counts of items give rounds with a chunk that has no partner, and rounds without one.
    #[test]
    fn both_sorts_order_the_items_on_every_count_of_threads() {
        let mut rng = Rng::new(SEED);
        for count in [0, 1, 20, 21, 2_000, 2_001, 6_000, 10_500, 14_001, 40_000] {
            for most in [3, 1 << 20] {
                let items: Vec<(usize, usize)> =
                    (0..count).map(|at| (rng.below(most), at)).collect();
                let mut wanted = items.clone();
                wanted.sort_by_key(|item| item.0);
                let keys = |items: &[(usize, usize)]| -> Vec<usize> {
                    items.iter().map(|item| item.0).collect()
                };
                for threads in [1, 2, 3, 8] {
                    let mut found = items.clone();
                    ordered_by_merging(&mut found, threads, |one, two| one.0 < two.0);
                    assert!(found == wanted, "{count} items, {threads} threads");
                    ordered_by_partitioning(&mut found, threads, |one, two| one.0 > two.0);
                    found.reverse();
                    assert!(keys(&found) == keys(&wanted), "{count}, {threads} threads");
                }
            }
        }
    }
}
