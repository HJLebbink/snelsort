//! A sort of byte strings in the order of `[u8]`: byte by byte, and a string in front of every
//! longer string with the same start.
//!
//! [`sorted_positions`] reads 8 bytes of each string as one `u64`, and sorts the numbers with the
//! key-value sort of `sortnet-mlir`, which moves the position of each string with the number.
//! Strings with one number sort again by the next 8 bytes, without the bytes that all strings of
//! the group share.
//!
//! [`ordered_by_partitioning`] and [`ordered_by_merging`] are the unstable sort and the stable sort
//! of the reference, which ask the pairs of an order in the order of the reference. An order that
//! is not transitive needs the same pairs for the same output.
//!
//! [`lines`] splits a text into lines, builds a key for each line, and checks the order of the
//! lines of an input. [`different`] numbers the different lines of a text. [`mod@file`] reads and
//! checks a regular file on several threads.

pub mod different;
pub mod file;
pub mod lines;
mod merging;
pub(crate) mod partition;
pub(crate) mod tasks;

pub use merging::ordered_by_merging;
pub use partition::ordered_by_partitioning;

use std::cmp::{Ordering, Reverse};
use std::thread::ScopedJoinHandle;

use sortnet_mlir::{sort_kv_unstable, sort_unstable};

/// The bytes of a string in one number.
const NUMBER_BYTES: usize = 8;

/// The place of a length of up to `NUMBER_BYTES + 1` above a position.
const LENGTH_SHIFT: u32 = 60;

/// The bits of a position.
const POSITION: u64 = (1 << LENGTH_SHIFT) - 1;

/// The most strings of a group that sort by a compare of the strings.
const COMPARE_AT_MOST: usize = 32;

/// The fewest strings for each thread. A sort of fewer strings takes less time than the starts of a
/// thread.
const STRINGS_PER_THREAD: usize = 1 << 14;

/// The count of strings that a search for the shared start reads in front of the start of the
/// threads.
const FIRST_STRINGS: usize = 64;

/// The buckets for each thread. A thread that ends one bucket takes the next.
const BUCKETS_PER_THREAD: usize = 8;

/// The sampled numbers for each bucket, which place the bounds of the buckets.
const SAMPLES_PER_BUCKET: usize = 16;

/// `sorted_positions` returns the positions of `strings` in ascending order, on at most `threads`
/// threads. Equal strings keep the order of the positions.
#[must_use]
pub fn sorted_positions(strings: &[&[u8]], threads: usize) -> Vec<u64> {
    let count = strings.len();
    if count < 2 {
        return (0..count as u64).collect();
    }
    let threads = threads.min(count / STRINGS_PER_THREAD).max(1);
    let depth = depth_of_all(strings, threads);
    if threads >= 2 {
        return sort_in_buckets(strings, depth, threads);
    }
    let mut positions: Vec<u64> = (0..count as u64).collect();
    let number = |string: &&[u8]| number_at(string, depth);
    let mut numbers: Vec<u64> = strings.iter().map(number).collect();
    sort_group(strings, &mut numbers, &mut positions, depth);
    positions
}

/// `bytes` returns the order of two byte strings. The first 8 bytes of each string,
/// read as one big-endian number, answer most pairs without a call of `memcmp`. A merge compares
/// about four pairs for each line.
///
/// ```
/// use std::cmp::Ordering;
/// use snelsort::strsort::bytes;
///
/// assert_eq!(bytes(b"apple pie", b"apply pie"), Ordering::Less);
/// assert_eq!(bytes(b"eight bytes", b"eight bytes!"), Ordering::Less);
/// ```
#[must_use]
#[inline]
pub fn bytes(left: &[u8], right: &[u8]) -> Ordering {
    if let (Some(&one), Some(&two)) = (left.first_chunk(), right.first_chunk()) {
        let (one, two) = (u64::from_be_bytes(one), u64::from_be_bytes(two));
        if one != two {
            return one.cmp(&two);
        }
    }
    left.cmp(right)
}

/// `number_at` returns the 8 bytes of `string` from `depth` on as a big-endian number, with zeros
/// behind the end of the string. Two strings with different numbers have the order of the numbers.
#[must_use]
fn number_at(string: &[u8], depth: usize) -> u64 {
    let rest = &string[depth.min(string.len())..];
    match rest.first_chunk::<NUMBER_BYTES>() {
        Some(&chunk) => u64::from_be_bytes(chunk),
        None => {
            let mut bytes = [0; NUMBER_BYTES];
            bytes[..rest.len()].copy_from_slice(rest);
            u64::from_be_bytes(bytes)
        }
    }
}

/// `shared_length` returns the count of bytes that `a` and `b` share at the front.
///
/// ```
/// use snelsort::strsort::shared_length;
///
/// assert_eq!(shared_length(b"apple pie", b"apple sauce"), 6);
/// ```
#[must_use]
#[inline]
pub fn shared_length(a: &[u8], b: &[u8]) -> usize {
    let words = a.as_chunks::<NUMBER_BYTES>().0.iter();
    let words = words.zip(b.as_chunks::<NUMBER_BYTES>().0);
    let words = NUMBER_BYTES * words.take_while(|(a, b)| a == b).count();
    let bytes = a[words..].iter().zip(&b[words..]);
    words + bytes.take_while(|(a, b)| a == b).count()
}

/// `shared_depth` returns the count of bytes that all of `strings` share at the front. Each
/// string has at least `depth` bytes, which all strings share, and `strings` holds a string.
fn shared_depth<'a>(mut strings: impl Iterator<Item = &'a [u8]>, depth: usize) -> usize {
    let first = &strings.next().expect("at least one string")[depth..];
    let mut shared = first.len();
    for other in strings {
        if shared == 0 {
            break;
        }
        shared = shared_length(&first[..shared], &other[depth..]);
    }
    depth + shared
}

/// `depth_of_all` returns the count of bytes that all of `strings` share at the front, on `threads`
/// threads.
fn depth_of_all(strings: &[&[u8]], threads: usize) -> usize {
    // The first strings answer for most texts, without a thread.
    let first = &strings[..strings.len().min(FIRST_STRINGS)];
    if shared_depth(first.iter().copied(), 0) == 0 {
        return 0;
    }
    let parts: Vec<&[&[u8]]> = strings.chunks(strings.len().div_ceil(threads)).collect();
    let shared = |part: &&[&[u8]]| shared_depth(strings[..1].iter().chain(*part).copied(), 0);
    let depths = lines::map_parts(&parts, shared);
    depths.into_iter().min().unwrap_or(0)
}

/// A part of the positions, whose strings share the first `depth` bytes.
struct Group {
    start: usize,
    end: usize,
    depth: usize,
}

/// `sort_group` sorts `positions`, whose strings share the first `depth` bytes. `numbers` holds
/// the number at `depth` of each string, in the order of `positions`.
fn sort_group(strings: &[&[u8]], numbers: &mut [u64], positions: &mut [u64], depth: usize) {
    let compare = |depth: usize| {
        move |&a: &u64, &b: &u64| {
            let (one, two) = (&strings[a as usize][depth..], &strings[b as usize][depth..]);
            one.cmp(two).then(a.cmp(&b))
        }
    };
    if positions.len() <= COMPARE_AT_MOST {
        positions.sort_unstable_by(compare(depth));
        return;
    }
    let mut pending = vec![Group {
        start: 0,
        end: positions.len(),
        depth,
    }];
    while let Some(Group { start, end, depth }) = pending.pop() {
        let numbers_of_group = &mut numbers[start..end];
        let group = &mut positions[start..end];
        sort_kv_unstable(numbers_of_group, group);
        let next = depth + NUMBER_BYTES;
        let mut run_start = 0;
        let mut deeper = Vec::new();
        for run in numbers_of_group.chunk_by(|a, b| a == b) {
            let range = run_start..run_start + run.len();
            run_start = range.end;
            let members = &mut group[range.clone()];
            if members.len() <= COMPARE_AT_MOST {
                members.sort_unstable_by(compare(depth));
                continue;
            }
            // A string that ends in the number comes in front of every longer string with the
            // number, the shortest string first. The sort reads the length of the string behind
            // `depth` in the high bits of the position.
            for position in &mut *members {
                let length = strings[*position as usize].len().min(next + 1) - depth;
                *position |= (length as u64) << LENGTH_SHIFT;
            }
            sort_unstable(members);
            let longest = (NUMBER_BYTES as u64) << LENGTH_SHIFT | POSITION;
            let ended = members.partition_point(|&position| position <= longest);
            members
                .iter_mut()
                .for_each(|position| *position &= POSITION);
            if members.len() - ended > 1 {
                let longer = members[ended..].iter();
                let depth = shared_depth(longer.map(|&position| strings[position as usize]), next);
                deeper.push(Group {
                    start: start + range.start + ended,
                    end: start + range.end,
                    depth,
                });
            }
        }
        for group in deeper {
            let range = group.start..group.end;
            for (number, &position) in numbers[range.clone()].iter_mut().zip(&positions[range]) {
                *number = number_at(strings[position as usize], group.depth);
            }
            pending.push(group);
        }
    }
}

/// `sort_in_buckets` sorts `strings`, which share the first `depth` bytes, on `threads` threads.
/// The strings go into buckets of rising numbers, and equal numbers into one bucket, so the
/// sorted buckets need no merge.
fn sort_in_buckets(strings: &[&[u8]], depth: usize, threads: usize) -> Vec<u64> {
    let count = strings.len();
    let part = count.div_ceil(threads);
    let wanted = threads * BUCKETS_PER_THREAD;
    let step = (count / (wanted * SAMPLES_PER_BUCKET)).max(1);
    let sample = strings.iter().step_by(step);
    let mut sample: Vec<u64> = sample.map(|string| number_at(string, depth)).collect();
    sample.sort_unstable();
    let mut bounds: Vec<u64> = (1..wanted)
        .map(|bucket| sample[bucket * sample.len() / wanted])
        .collect();
    bounds.dedup();
    let buckets = bounds.len() + 1;

    // The number and the bucket of each string, and for each part the count of strings of each
    // bucket.
    let mut numbers = vec![0u64; count];
    let mut bucket_of = vec![0u16; count];
    let mut counts = vec![vec![0; buckets]; count.div_ceil(part)];
    let made = numbers.chunks_mut(part).zip(bucket_of.chunks_mut(part));
    let parts = strings.chunks(part).zip(made).zip(&mut counts);
    tasks::run(
        parts,
        threads,
        |((strings, (numbers, bucket_of)), counts), _| {
            let made = numbers.iter_mut().zip(bucket_of);
            for (string, (number, bucket)) in strings.iter().zip(made) {
                *number = number_at(string, depth);
                let found = bounds.partition_point(|bound| *bound <= *number);
                *bucket = found as u16;
                counts[found] += 1;
            }
        },
    );

    // Each part writes into one slice of each bucket.
    let mut placed_numbers = vec![0u64; count];
    let mut positions = vec![0u64; count];
    let mut slices: Vec<Vec<_>> = counts.iter().map(|_| Vec::with_capacity(buckets)).collect();
    let mut free = (&mut placed_numbers[..], &mut positions[..]);
    for bucket in 0..buckets {
        for (slices, counts) in slices.iter_mut().zip(&counts) {
            slices.push(split_off(&mut free, counts[bucket]));
        }
    }
    let parts = slices.into_iter().zip(bucket_of.chunks(part));
    let parts = parts.zip(numbers.chunks(part)).enumerate();
    tasks::run(
        parts,
        threads,
        |(index, ((mut slices, bucket_of), numbers)), _| {
            let mut filled = vec![0; buckets];
            let first = (index * part) as u64;
            for (offset, (&bucket, &number)) in bucket_of.iter().zip(numbers).enumerate() {
                let bucket = usize::from(bucket);
                let (numbers, positions) = &mut slices[bucket];
                numbers[filled[bucket]] = number;
                positions[filled[bucket]] = first + offset as u64;
                filled[bucket] += 1;
            }
        },
    );

    // The sort of the buckets reads neither list.
    drop((numbers, bucket_of));
    let mut free = (&mut placed_numbers[..], &mut positions[..]);
    let size = |bucket| counts.iter().map(|counts| counts[bucket]).sum();
    let mut work: Vec<_> = (0..buckets)
        .map(|bucket| split_off(&mut free, size(bucket)))
        .collect();
    // The threads take the largest bucket first.
    work.sort_unstable_by_key(|(numbers, _)| Reverse(numbers.len()));
    tasks::run(work, threads, |(numbers, positions), _| {
        sort_group(strings, numbers, positions, depth);
    });
    positions
}

/// The numbers and the positions of some strings.
type Pairs<'a> = (&'a mut [u64], &'a mut [u64]);

/// `split_off` takes the first `count` numbers and positions out of `free`.
fn split_off<'a>((numbers, positions): &mut Pairs<'a>, count: usize) -> Pairs<'a> {
    let taken = (
        numbers.split_off_mut(..count),
        positions.split_off_mut(..count),
    );
    (
        taken.0.expect("the numbers"),
        taken.1.expect("the positions"),
    )
}

/// `joined` waits for the end of `worker` and returns the value. A panic of the thread goes on in
/// the calling thread.
///
/// Every scoped thread of the package gets the call. The drop of a handle calls `pthread_detach`,
/// and the `pthread_detach` of glibc before 2.43 can read memory of a thread that just ended, which
/// ends the program by a signal (glibc bug 19951).
pub(crate) fn joined<T>(worker: ScopedJoinHandle<'_, T>) -> T {
    let ended = worker.join();
    ended.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED};

    use super::*;

    /// `draw` returns `count` strings: `prefix`, and `shortest` to `longest` bytes of `alphabet`.
    fn draw(
        count: usize,
        prefix: &[u8],
        alphabet: &[u8],
        shortest: usize,
        longest: usize,
    ) -> Vec<Vec<u8>> {
        let mut rng = Rng::new(SEED);
        let mut string = |_| {
            let drawn = snelsort_testkit::line(&mut rng, alphabet, shortest, longest);
            [prefix, &drawn].concat()
        };
        (0..count).map(&mut string).collect()
    }

    /// `check` compares the sort of `strings` with the stable sort of the standard library.
    fn check(strings: &[Vec<u8>], what: &str) {
        let strings: Vec<&[u8]> = strings.iter().map(Vec::as_slice).collect();
        let mut expected: Vec<u64> = (0..strings.len() as u64).collect();
        expected.sort_by_key(|&position| strings[position as usize]);
        for threads in [1, 2, 7] {
            let found = sorted_positions(&strings, threads);
            assert!(
                found == expected,
                "{what}, {} strings, {threads} threads",
                strings.len()
            );
        }
    }

    #[test]
    fn the_sort_orders_strings_as_the_standard_library() {
        let all_bytes: Vec<u8> = (0..=255).collect();
        check(&[], "no string");
        check(&[b"a".to_vec()], "one string");
        for count in [2, 31, 33, 200] {
            check(&draw(count, b"", b"ab\0", 0, 4), "short strings");
        }
        check(&draw(40_000, b"", b"\0a", 0, 20), "zero bytes and a");
        check(&draw(5_000, b"", b"\0", 0, 40), "zero bytes");
        check(
            &draw(40_000, &[b'p'; 100], b"abcdefgh", 0, 24),
            "one long prefix",
        );
        // The strings of one thread share more bytes than all strings.
        let halves = |front: &[u8], back: &[u8]| {
            let half = |prefix: &[u8]| draw(20_000, prefix, b"ab", 0, 9);
            [half(front), half(back)].concat()
        };
        check(&halves(b"shared-and-more", b"shared"), "a longer prefix");
        check(&halves(b"qqqq", b"pppp"), "a prefix for each half");
        check(
            &draw(40_000, b"", b"a", 0, 100),
            "strings that start other strings",
        );
        check(&draw(40_000, b"", b"ab", 0, 3), "few different strings");
        check(
            &vec![b"the same line, longer than one number".to_vec(); 40_000],
            "one string",
        );
        check(&draw(100_000, b"", &all_bytes, 0, 40), "all bytes");
    }

    #[test]
    fn the_compare_by_numbers_answers_as_the_compare_of_the_bytes() {
        for prefix in [&b""[..], b"shared prefix", b"\0\0"] {
            let strings = draw(120, prefix, b"ab\0", 0, 14);
            for left in &strings {
                for right in &strings {
                    assert_eq!(
                        bytes(left, right),
                        left.cmp(right),
                        "{left:?} and {right:?}"
                    );
                }
            }
        }
    }
}
