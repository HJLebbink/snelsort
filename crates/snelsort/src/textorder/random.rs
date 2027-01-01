//! The random order of `-R`: the order of a hash of the text and of a salt.
//!
//! The hash and the salt follow `get_hash`, `random_shuffle` and `salt_from_random_source` of
//! `src/sort.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license), so one file of
//! `--random-source` gives one order in both programs.
//!
//! With `-d`, `-f` or `-i`, the reference asks the filters whether two texts belong to one group,
//! and orders two groups by the hash of the unfiltered bytes. Texts of one group have different
//! hashes, so no key holds the order, and [`compare`] answers each pair.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};

use foldhash::SharedSeed;
use foldhash::fast::FoldHasher;

use crate::textorder::{Options, SALT_LEN, compare_filtered, filtered_byte, selected};

/// The bytes of one read of a random source.
const READ: usize = 8 * 1024;

/// The most bytes of a random source that the reference hashes.
const SOURCE_MAX: usize = 1024 * 1024;

/// The text that the reference hashes in front of the first half of a salt.
const SOURCE_TAG: &[u8] = b"uutils-sort-random-source";

/// `salt_from` returns the salt of `-R` for a random source. The reference hashes the bytes of each
/// read apart, and reads once more behind the last hashed byte, so the reads are part of the
/// answer.
///
/// # Errors
///
/// A failed read of `source`.
pub fn salt_from(mut source: impl Read) -> io::Result<[u8; SALT_LEN]> {
    let mut hasher = FoldHasher::with_seed(1, SharedSeed::global_fixed());
    let (mut piece, mut left) = ([0; READ], SOURCE_MAX);
    loop {
        let read = source.read(&mut piece)?;
        let hashed = read.min(left);
        if hashed > 0 {
            hasher.write(&piece[..hashed]);
            left -= hashed;
        }
        if hashed < read || read == 0 {
            break;
        }
    }
    let first = hasher.finish();
    let mut hasher = FoldHasher::with_seed(2, SharedSeed::global_fixed());
    hasher.write(SOURCE_TAG);
    hasher.write_u64(first);
    let second = hasher.finish();
    let mut salt = [0; SALT_LEN];
    salt[..8].copy_from_slice(&first.to_le_bytes());
    salt[8..].copy_from_slice(&second.to_le_bytes());
    Ok(salt)
}

/// `append_key` appends the hash of `line` to `key`, for a run without a filter.
pub(crate) fn append_key(options: &Options, line: &[u8], key: &mut Vec<u8>) {
    key.extend_from_slice(&rank(options, selected(options, line)).to_be_bytes());
}

/// `compare` returns the order of two texts.
pub(crate) fn compare(options: &Options, one: &[u8], two: &[u8]) -> Ordering {
    let (one, two) = (selected(options, one), selected(options, two));
    match compare_filtered(options, one, two) {
        Ordering::Equal => Ordering::Equal,
        Ordering::Less | Ordering::Greater => rank(options, one).cmp(&rank(options, two)),
    }
}

/// The hash of a text, and a hash of what the filters leave of the text.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    rank: u64,
    group: u64,
}

impl Mark {
    /// `of` returns the mark of `text`.
    pub(crate) fn of(options: &Options, text: &[u8]) -> Mark {
        let text = selected(options, text);
        let filtered = text.iter().filter_map(|&byte| filtered_byte(options, byte));
        // The hash of FNV-1a.
        let add = |hash: u64, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        Mark {
            rank: rank(options, text),
            group: filtered.fold(0xcbf2_9ce4_8422_2325, add),
        }
    }

    /// `to_bytes` returns the bytes that [`Mark::of_bytes`] reads.
    pub(crate) fn to_bytes(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.rank.to_ne_bytes());
        bytes[8..].copy_from_slice(&self.group.to_ne_bytes());
        bytes
    }

    /// `of_bytes` returns the mark at the front of `bytes`, and the rest.
    #[inline]
    pub(crate) fn of_bytes(bytes: &[u8]) -> (Mark, &[u8]) {
        let (rank, rest) = bytes.split_first_chunk().expect("a mark");
        let (group, rest) = rest.split_first_chunk().expect("a mark");
        let (rank, group) = (u64::from_ne_bytes(*rank), u64::from_ne_bytes(*group));
        (Mark { rank, group }, rest)
    }

    /// `apart` returns the order of two texts of two groups. Two texts with one hash of the groups
    /// need [`compare`]. The hash of the reference is equal for some short texts of two groups, and
    /// the next key then answers.
    #[inline]
    pub(crate) fn apart(self, other: Mark) -> Option<Ordering> {
        let apart = self.group != other.group && self.rank != other.rank;
        apart.then(|| self.rank.cmp(&other.rank))
    }
}

/// `rank` returns the hash of `text` and of the salt.
fn rank(options: &Options, text: &[u8]) -> u64 {
    let mut hasher = FoldHasher::with_seed(0, SharedSeed::global_fixed());
    (text, &options.random_salt[..]).hash(&mut hasher);
    hasher.finish()
}
