//! The size of one run for a caller that names no size.
//!
//! The size is the smaller of two hints, each from [`FLOOR`] to [`CEILING`]: the hint of the
//! inputs, and a quarter of the usable memory of the machine. The hints follow the default of `-S`
//! in `src/buffer_hint.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license).

use std::fs;

/// The size of a run without a hint.
const FALLBACK: usize = 32 * 1024 * 1024;

/// The smallest size of a run that the caller does not name.
const FLOOR: u128 = 8 * 1024 * 1024;

/// The largest hint.
const CEILING: u128 = 1 << 30;

/// `buffer_bytes` returns the size of one run for inputs of the sizes `sizes`, where the caller
/// names no size. None stands for an input without a known size, such as a pipe.
///
/// ```
/// use snelsort::extsort::buffer_bytes;
///
/// assert_eq!(buffer_bytes(&[Some(1024)]), 8 * 1024 * 1024);
/// ```
#[must_use]
pub fn buffer_bytes(sizes: &[Option<u64>]) -> usize {
    automatic(sizes, usable_bytes)
}

/// `automatic` returns the smaller of the hint of the inputs and of a quarter of the memory that
/// `memory` returns, as `automatic_buffer_size` of the reference. The smallest hint of the inputs
/// asks for no memory.
fn automatic(sizes: &[Option<u64>], memory: impl FnOnce() -> Option<u128>) -> usize {
    let quarter = || memory().map(|bytes| clamped(bytes / 4));
    match file_hint(sizes) {
        None => quarter().unwrap_or(FALLBACK),
        Some(files) if files as u128 == FLOOR => files,
        Some(files) => quarter().map_or(files, |quarter| files.min(quarter)),
    }
}

/// `file_hint` returns the hint of the inputs: twelve times the known bytes up to [`CEILING`],
/// and a quarter of the bytes above. Inputs without a known byte give no hint.
fn file_hint(sizes: &[Option<u64>]) -> Option<usize> {
    let sizes = sizes.iter().flatten().map(|&size| u128::from(size));
    let total = sizes.fold(0u128, u128::saturating_add);
    let wanted = match total {
        0 => return None,
        1..=CEILING => total.saturating_mul(12).clamp(total, CEILING),
        _ => (total / 4).max(CEILING),
    };
    Some(clamped(wanted))
}

/// `memory_bytes` returns the whole memory of the machine in bytes, from `/proc/meminfo`, or None
/// for a machine without the file.
///
/// ```
/// use snelsort::extsort::memory_bytes;
///
/// assert!(memory_bytes().is_none_or(|bytes| bytes > 0));
/// ```
#[must_use]
pub fn memory_bytes() -> Option<u128> {
    whole(&fs::read_to_string("/proc/meminfo").ok()?)
}

/// `usable_bytes` returns the memory of the machine that a program can take, in bytes.
fn usable_bytes() -> Option<u128> {
    usable(&fs::read_to_string("/proc/meminfo").ok()?)
}

/// `whole` returns the whole memory that `text`, the text of `/proc/meminfo`, names.
fn whole(text: &str) -> Option<u128> {
    bytes_of(text, "MemTotal:")
}

/// `usable` returns the memory of `text` that a program can take: the available memory, or the free
/// memory with the buffers and the cache.
fn usable(text: &str) -> Option<u128> {
    let bytes = |name: &str| bytes_of(text, name);
    let available = bytes("MemAvailable:").filter(|&available| available > 0);
    // An old kernel has no line of the available memory.
    let free = || Some(bytes("MemFree:")? + bytes("Buffers:")? + bytes("Cached:")?);
    available.or_else(|| free().filter(|&free| free > 0))
}

/// `bytes_of` returns the bytes of the line of `text` that starts with `name`.
fn bytes_of(text: &str, name: &str) -> Option<u128> {
    let line = text.lines().find(|line| line.starts_with(name))?;
    let kib: u128 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib.saturating_mul(1024))
}

/// `clamped` returns `bytes`, at least [`FLOOR`] and at most [`CEILING`].
fn clamped(bytes: u128) -> usize {
    usize::try_from(bytes.clamp(FLOOR, CEILING)).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{FALLBACK, FLOOR, automatic, clamped, file_hint, usable, whole};

    /// The memory of a machine that limits the hint of a large input.
    const LITTLE: u128 = 1 << 30;

    /// The memory of a machine that limits no hint.
    const BIG: u128 = 64 << 30;

    /// A percentage of `-S` counts the whole memory, and the hint counts the usable memory.
    #[test]
    fn the_whole_memory_is_more_than_the_usable_memory() {
        let text =
            "MemTotal: 100 kB\nMemFree: 1 kB\nMemAvailable: 40 kB\nBuffers: 2 kB\nCached: 3 kB\n";
        assert_eq!((whole(text), usable(text)), (Some(102_400), Some(40_960)));
        let old = text.replace("MemAvailable: 40 kB\n", "");
        assert_eq!((whole(&old), usable(&old)), (Some(102_400), Some(6 * 1024)));
        assert_eq!((whole(""), usable("")), (None, None));
    }

    /// `asked` returns the size for `sizes` on a machine with `memory`, and whether the call
    /// asked for the memory.
    fn asked(sizes: &[Option<u64>], memory: Option<u128>) -> (usize, bool) {
        let asked = Cell::new(false);
        let size = automatic(sizes, || {
            asked.set(true);
            memory
        });
        (size, asked.get())
    }

    #[test]
    fn a_hint_at_the_floor_asks_for_no_memory() {
        // The hint is twelve times the bytes.
        let most = FLOOR as u64 / 12;
        for (total, asks) in [(1, false), (most, false), (most + 1, true)] {
            for sizes in [
                vec![Some(total)],
                vec![Some(total / 2), Some(total - total / 2)],
            ] {
                let (size, asked_memory) = asked(&sizes, Some(BIG));
                assert_eq!(asked_memory, asks, "inputs of {total} bytes");
                assert_eq!(Some(size), file_hint(&sizes), "inputs of {total} bytes");
                assert_eq!(size as u128 > FLOOR, asks, "inputs of {total} bytes");
            }
        }
    }

    #[test]
    fn a_hint_above_the_floor_is_the_smaller_of_the_two_hints() {
        // An input of 64 MiB asks for 768 MiB.
        let sizes = [Some(64 << 20)];
        assert_eq!(asked(&sizes, Some(LITTLE)), (clamped(LITTLE / 4), true));
        assert_eq!(Some(asked(&sizes, Some(BIG)).0), file_hint(&sizes));
    }

    #[test]
    fn an_input_without_a_known_size_takes_the_hint_of_the_memory_or_the_fallback() {
        assert_eq!(asked(&[None], Some(LITTLE)).0, clamped(LITTLE / 4));
        assert_eq!(asked(&[None], None).0, FALLBACK);
    }
}
