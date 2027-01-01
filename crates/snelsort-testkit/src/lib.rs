//! The shared parts of the tests and of the benchmark: the seeded generator of rule 12 of
//! `docs/design-rules.md`, the seed of a run, drawn lines, the split of a text into lines, a hash
//! that stays fixed, and in the module [`mod@reference`] the `sort` of uutils for every comparison.

pub mod reference;
mod rng;

use std::path::{Path, PathBuf};

pub use rng::Rng;

/// The seed of a random check. A test with random input prints the seed in the message of the
/// assertion, so a failed run repeats. The benchmark takes another seed with `--seed`.
pub const SEED: u64 = 0x5EED;

/// A new folder for the files of one test, which the end of the test removes, also after a failed
/// assertion.
pub struct Folder(PathBuf);

impl Folder {
    /// `new` makes the folder `name` in `parent`, with the number of the process in the name.
    ///
    /// # Panics
    ///
    /// A `parent` that takes no folder.
    #[must_use]
    pub fn new(parent: &Path, name: &str) -> Folder {
        let path = parent.join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a new folder");
        Folder(path)
    }

    /// `path` returns the path of the folder.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `line` returns one drawn line of `shortest` to `longest` bytes of `alphabet`. The length is
/// drawn first, and then each byte.
pub fn line(rng: &mut Rng, alphabet: &[u8], shortest: usize, longest: usize) -> Vec<u8> {
    let length = shortest + rng.below(longest.saturating_sub(shortest) + 1);
    (0..length).map(|_| *rng.pick(alphabet)).collect()
}

/// The 64-bit FNV-1a hash of no byte.
pub const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// `fnv1a` returns the 64-bit FNV-1a hash `hash` with `bytes` folded in. Files of the repository
/// keep the hash, and the hash of the standard library can change between releases of Rust.
#[must_use]
pub fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// `lines` returns the lines of `text`: the pieces between the `terminator` bytes, and the bytes
/// behind the last terminator where the text has such bytes.
#[must_use]
pub fn lines(text: &[u8], terminator: u8) -> Vec<&[u8]> {
    let mut pieces: Vec<&[u8]> = text.split(|&byte| byte == terminator).collect();
    pieces.pop_if(|piece| piece.is_empty());
    pieces
}

/// `joined` returns `lines` as one text, each line with the `terminator`.
pub fn joined<T: AsRef<[u8]>>(lines: &[T], terminator: u8) -> Vec<u8> {
    let mut text = Vec::new();
    for line in lines {
        text.extend_from_slice(line.as_ref());
        text.push(terminator);
    }
    text
}
