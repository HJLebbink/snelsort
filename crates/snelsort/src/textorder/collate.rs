//! The collation of a UTF-8 locale.
//!
//! The options and the sort key follow `src/lib/features/i18n/collator.rs` of `uucore` 0.10.0
//! (commit 28b6856d, MIT license).

use std::cmp::Ordering;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering as Atomic};

use icu_collator::options::{AlternateHandling, CollatorOptions, Strength};
use icu_collator::{CollationKeySink, CollatorBorrowed};
use icu_locale::{Locale as LocaleTag, locale};

use crate::strsort::shared_length;

use crate::textorder::{TEXT_END, append_text_byte, ascii};

/// The start of the sort key of a text without a letter and without an accent: the ends of the
/// first two levels.
const NO_LETTER_NO_ACCENT: [u8; 2] = [1, 1];

/// The languages whose collation gives every ASCII text the key of the root collation. A collation
/// of another language has one letter of two ASCII letters, such as `ch`, or moves a
/// letter.
const ASCII_AS_ROOT: [&str; 43] = [
    "af", "ar", "be", "bg", "ca", "de", "el", "en", "eo", "es", "eu", "fa", "fi", "fr", "ga", "gd",
    "gl", "he", "id", "is", "it", "ja", "kl", "la", "lb", "mk", "ms", "nl", "oc", "pl", "pt", "ro",
    "ru", "sl", "sr", "sv", "sw", "th", "tl", "uk", "vi", "xh", "zu",
];

/// The count of characters whose weights a collation remembers. A weight costs two sort keys, and
/// most texts repeat few characters.
const REMEMBERED: usize = 1 << 12;

/// The bits of the character in a remembered weight. The weight stands above the bits.
const LETTER_BITS: u32 = 21;

/// `can_start_an_accent` tells whether a character with the first byte `byte` can be an accent. No
/// letter of the Latin, the Greek and the Cyrillic script is an accent, not even a letter with an
/// accent. No Han character and no Hangul syllable is an accent.
const fn can_start_an_accent(byte: u8) -> bool {
    byte >= 0xcc && !matches!(byte, 0xce..=0xd1 | 0xe4..=0xe9 | 0xeb..=0xee)
}

/// What a character weighs, by the first level of the collation that has a weight.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    /// No level, as for a soft hyphen.
    Nothing,
    /// The last level alone, as for a blank and a punctuation.
    Blank,
    /// A level between the first and the last, as for an accent.
    Accent,
    /// The first level, as for a letter.
    Letter,
}

impl Weight {
    const ALL: [Weight; 4] = [
        Weight::Nothing,
        Weight::Blank,
        Weight::Accent,
        Weight::Letter,
    ];
}

/// The collation of one locale. Two collations of one name give one order.
#[derive(Clone, Debug)]
pub struct Collator {
    name: String,
    collator: Arc<CollatorBorrowed<'static>>,
    /// Whether the key of an ASCII text is the key of the root collation.
    ascii_as_root: bool,
    /// The collation `fr` beside the collation `fr-CA`, which reads the accents from the back.
    forward: Option<Arc<CollatorBorrowed<'static>>>,
    /// The remembered weights, each beside the character in one number. The threads share the
    /// numbers, and a number of another character only costs a new look. The number 0 is the
    /// character of the code 0, which has no weight.
    weights: Arc<[AtomicU32]>,
}

impl Collator {
    /// `of` returns the collation of the locale `tag`, or None without data for the locale.
    pub(crate) fn of(tag: &LocaleTag) -> Option<Collator> {
        let mut options = CollatorOptions::default();
        options.alternate_handling = Some(AlternateHandling::Shifted);
        options.strength = Some(Strength::Quaternary);
        let of = |tag: LocaleTag| CollatorBorrowed::try_new(tag.into(), options).ok();
        let name = tag.to_string();
        let forward = name.starts_with("fr-CA").then(|| of(locale!("fr")));
        let id = &tag.id;
        let plain = id.script.is_none() && id.variants.is_empty() && tag.extensions.is_empty();
        let as_root = ASCII_AS_ROOT.contains(&id.language.as_str());
        Some(Collator {
            ascii_as_root: plain && as_root && forward.is_none(),
            name,
            collator: Arc::new(of(tag.clone())?),
            forward: forward.flatten().map(Arc::new),
            weights: (0..REMEMBERED).map(|_| AtomicU32::new(0)).collect(),
        })
    }

    /// `append_sort_key` appends the sort key of `text` to `key`. The byte order of the keys is the
    /// order of the collation, and no key starts another key.
    pub(crate) fn append_sort_key(&self, text: &[u8], key: &mut Vec<u8>) {
        if self.ascii_as_root && text.is_ascii() {
            ascii::append_sort_key(text, key);
            key.extend_from_slice(&TEXT_END);
            return;
        }
        let mut collator = &self.collator;
        if let Some(forward) = &self.forward {
            // icu_collator 2.2.1 panics in the key of `fr-CA` for a text without a letter and
            // without an accent. The two collations give such a text one key.
            let mut front = Front::default();
            // The sink ends the key behind the front.
            let _ = forward.write_sort_key_utf8_to(text, &mut front);
            if front.bytes == NO_LETTER_NO_ACCENT {
                collator = forward;
            }
        }
        let Ok(()) = collator.write_sort_key_utf8_to(text, &mut Sink(key));
        key.extend_from_slice(&TEXT_END);
    }

    /// `compare` returns the order of two texts. The two sort keys have the same order, unless
    /// [`Collator::depends_on_pairs`] names one of the texts.
    pub(crate) fn compare(&self, one: &[u8], two: &[u8]) -> Ordering {
        match self.ascii_as_root && one.is_ascii() && two.is_ascii() {
            true => ascii::compare(one, two),
            false => self.collator.compare_utf8(one, two),
        }
    }

    /// `depends_on_pairs` tells whether the answers of [`Collator::compare`] for `text` can depend
    /// on the start that the text shares with the other text.
    ///
    /// An accent behind a blank has no weight, also behind a blank and characters without a weight.
    /// `compare` of icu_collator 2.2.1 skips the shared start of two texts. A blank at the end of
    /// the start does not take the weight of the accent then. A sort key has no shared start. The
    /// collation `fr-CA` reads the accents from the back, so an accent in the shared start counts
    /// behind every accent of the rest.
    pub(crate) fn depends_on_pairs(&self, text: &[u8]) -> bool {
        if text.is_ascii() {
            return false;
        }
        // A walk over every byte takes less time than a walk to the first such byte.
        let found = |found: bool, &byte: &u8| found | can_start_an_accent(byte);
        if !text.iter().fold(false, found) {
            return false;
        }
        let text = String::from_utf8_lossy(text);
        // Most other texts hold no accent apart from a letter.
        let accent = |letter: char| !letter.is_ascii() && self.weight(letter) == Weight::Accent;
        if !text.chars().any(accent) {
            return false;
        }
        let mut behind_a_blank = false;
        text.chars().any(|letter| {
            match self.weight(letter) {
                Weight::Letter => behind_a_blank = false,
                Weight::Blank => behind_a_blank = true,
                Weight::Accent => return behind_a_blank || self.forward.is_some(),
                Weight::Nothing => {}
            }
            false
        })
    }

    /// `needs_keys` tells whether the order of `one` and `two` can differ from the order of the two
    /// sort keys, as [`Collator::depends_on_pairs`] explains: whether a text goes on behind the
    /// shared start with an accent or with a character without a weight.
    pub(crate) fn needs_keys(&self, one: &[u8], two: &[u8]) -> bool {
        let mut shared = shared_length(one, two);
        // The first bytes of two characters can be equal.
        let inside = |text: &[u8], at: usize| text.get(at).is_some_and(|byte| byte & 0xc0 == 0x80);
        while shared > 0 && (inside(one, shared) || inside(two, shared)) {
            shared -= 1;
        }
        [one, two].iter().any(|text| {
            let first = &text[shared..text.len().min(shared + 4)];
            // Every printable ASCII character is a blank or has a weight of the first level.
            if first
                .first()
                .is_none_or(|byte| (b' '..=b'~').contains(byte))
            {
                return false;
            }
            // Bytes that are no text have a weight of the first level.
            let valid = first.utf8_chunks().next().map(|chunk| chunk.valid());
            let letter = valid.and_then(|valid| valid.chars().next());
            let weight = letter.map(|letter| self.weight(letter));
            matches!(weight, Some(Weight::Nothing | Weight::Accent))
        })
    }

    /// `weight` returns the weight of `letter`.
    fn weight(&self, letter: char) -> Weight {
        let remembered = &self.weights[letter as usize % REMEMBERED];
        let found = remembered.load(Atomic::Relaxed);
        if found & ((1 << LETTER_BITS) - 1) == u32::from(letter) {
            return Weight::ALL[(found >> LETTER_BITS) as usize];
        }
        let weight = self.weight_by_key(letter);
        let number = u32::from(letter) | (weight as u32) << LETTER_BITS;
        remembered.store(number, Atomic::Relaxed);
        weight
    }

    /// `weight_by_key` returns the weight of `letter` from the sort key.
    fn weight_by_key(&self, letter: char) -> Weight {
        // The collation `fr` gives each character the weight of `fr-CA`, and has a key for a text
        // without a letter.
        let collator = self.forward.as_ref().unwrap_or(&self.collator);
        let key = |text: &str| {
            let mut key = Vec::new();
            let Ok(()) = collator.write_sort_key_utf8_to(text.as_bytes(), &mut key);
            key
        };
        // The key of an empty text holds the end of each level alone.
        let (found, ends) = (key(letter.encode_utf8(&mut [0; 4])), key(""));
        let level = found.iter().zip(&ends).position(|(one, two)| one != two);
        match level {
            None => Weight::Nothing,
            Some(0) => Weight::Letter,
            Some(level) if level + 1 == ends.len() => Weight::Blank,
            Some(_) => Weight::Accent,
        }
    }
}

impl PartialEq for Collator {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Collator {}

/// The sink of a sort key, which writes a zero byte of the sort key as two bytes.
struct Sink<'a>(&'a mut Vec<u8>);

impl CollationKeySink for Sink<'_> {
    type Error = Infallible;
    type State = ();
    type Output = ();

    fn write(&mut self, _: &mut (), bytes: &[u8]) -> Result<(), Infallible> {
        for &byte in bytes {
            append_text_byte(byte, self.0);
        }
        Ok(())
    }

    fn finish(&mut self, _: ()) -> Result<(), Infallible> {
        Ok(())
    }
}

/// The sink of the front of a sort key, which refuses the bytes behind.
#[derive(Default)]
struct Front {
    bytes: [u8; NO_LETTER_NO_ACCENT.len()],
    filled: usize,
}

impl CollationKeySink for Front {
    type Error = ();
    type State = ();
    type Output = ();

    fn write(&mut self, _: &mut (), bytes: &[u8]) -> Result<(), ()> {
        for &byte in bytes {
            *self.bytes.get_mut(self.filled).ok_or(())? = byte;
            self.filled += 1;
        }
        Ok(())
    }

    fn finish(&mut self, _: ()) -> Result<(), ()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED, line};

    use super::*;

    #[test]
    fn the_first_byte_of_every_accent_can_start_an_accent() {
        for tag in ["en", "ar", "fr-CA"] {
            let collator = Collator::of(&tag.parse().expect("a language")).expect("a collation");
            assert!(collator.weight('\u{300}') == Weight::Accent, "{tag}");
            let first = |letter: char| letter.encode_utf8(&mut [0; 4]).as_bytes()[0];
            let others = |letter: &char| !can_start_an_accent(first(*letter));
            for letter in ('\0'..='\u{ffff}').filter(others) {
                assert!(
                    collator.weight(letter) != Weight::Accent,
                    "{tag}: {letter:?}"
                );
            }
        }
    }

    /// A sort of the keys needs a test that names every text with another order.
    #[test]
    fn the_keys_order_each_text_that_does_not_depend_on_the_pair() {
        // Blanks, characters without a weight, accents, letters, and bytes that are no text.
        let parts: [&[u8]; 14] = [
            b" ",
            b",",
            "\u{2013}".as_bytes(),
            "\u{ad}".as_bytes(),
            b"\x1b",
            "\u{200b}".as_bytes(),
            "\u{301}".as_bytes(),
            "\u{20e3}".as_bytes(),
            "\u{64b}".as_bytes(),
            b"a",
            b"B",
            "\u{e4}".as_bytes(),
            "\u{4e2d}".as_bytes(),
            b"\xff",
        ];
        for tag in ["de", "ar", "th", "fr-CA"] {
            let collator = Collator::of(&tag.parse().expect("a language")).expect("a collation");
            let mut rng = Rng::new(SEED);
            let texts: Vec<_> = (0..400)
                .map(|_| {
                    let count = rng.below(5);
                    let text = (0..count).map(|_| *rng.pick(&parts)).collect::<Vec<_>>();
                    let text = text.concat();
                    let mut key = Vec::new();
                    collator.append_sort_key(&text, &mut key);
                    let depends = collator.depends_on_pairs(&text);
                    (text, key, depends)
                })
                .collect();
            let mut apart = 0;
            for (one, key, depends) in &texts {
                for (two, other, also) in &texts {
                    let agree = collator.compare(one, two) == key.cmp(other);
                    assert!(agree || *depends || *also, "{tag}: {one:?} and {two:?}");
                    let named = collator.needs_keys(one, two);
                    assert!(agree || named, "{tag}: the pair {one:?} and {two:?}");
                    apart += usize::from(!agree);
                }
            }
            assert!(apart > 0, "{tag}: the keys order every text");
        }
    }

    #[test]
    fn an_ascii_text_has_the_key_of_the_collator() {
        let every: Vec<u8> = (0..128).collect();
        let mut texts: Vec<Vec<u8>> = vec![Vec::new()];
        for &one in &every {
            texts.push(vec![one]);
            texts.extend(every.iter().map(|&two| vec![one, two]));
        }
        // The levels count a run of more than 113 bytes in two parts.
        for alphabet in [&every[..], b"ab", b"aB", b"a -", b"aB-$\x01"] {
            let mut rng = Rng::new(SEED);
            texts.extend((0..2_000).map(|_| line(&mut rng, alphabet, 0, 12)));
            texts.extend((0..200).map(|_| line(&mut rng, alphabet, 90, 400)));
        }
        for text in ["a", "A", "-"].map(|text| text.as_bytes()) {
            texts.extend((0..260).map(|count| [&text.repeat(count), &b"b"[..]].concat()));
        }
        let texts = &texts;
        std::thread::scope(|scope| {
            for language in ASCII_AS_ROOT {
                scope.spawn(move || {
                    let tag = language.parse().expect("a language");
                    let collator = Collator::of(&tag).expect("a collation");
                    assert!(collator.ascii_as_root, "{language}");
                    // Most collations share the data of the root, so one text in seven answers.
                    let step = if language == "en" { 1 } else { 7 };
                    for text in texts.iter().step_by(step) {
                        let (mut found, mut wanted) = (Vec::new(), Vec::new());
                        ascii::append_sort_key(text, &mut found);
                        let Ok(()) = collator.collator.write_sort_key_utf8_to(text, &mut wanted);
                        assert_eq!(found, wanted, "{language}, {text:?}");
                    }
                    for pair in texts.windows(2).step_by(step) {
                        assert_eq!(
                            ascii::compare(&pair[0], &pair[1]),
                            collator.collator.compare_utf8(&pair[0], &pair[1]),
                            "{language}, {pair:?}"
                        );
                    }
                });
            }
        });
    }
}
