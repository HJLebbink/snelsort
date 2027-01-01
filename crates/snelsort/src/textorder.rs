//! `textorder` turns a line into a key: a byte string whose byte order is the order that
//! `sort` of uutils 0.10.0 gives the line under a set of options. One sort of byte strings then
//! sorts the lines.
//!
//! The filters of `-d`, `-f` and `-i` follow `filter_char` and `cmp_chars` of
//! `src/custom_str_cmp.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license).
//!
//! # Key layout
//!
//! No key starts another key, so the keys of several fields join into one key. `-r` inverts every
//! bit of a key.
//!
//! - [`Compare::Bytes`]: the text behind the filters. A zero byte of the text is `00 FF`, and
//!   `00 00` ends the text. Under a collation and without a filter, the text is the sort key of
//!   the collation.
//! - [`Compare::Numeric`]: a sign byte, the exponent, the digits and `00`. The sign byte is `00`
//!   for a negative number, `80` for zero and for a line without a number, and `FF` for a positive
//!   number. The digits start at the first digit that is not zero and end before the last zeros.
//!   A negative number inverts every bit behind the sign byte.
//! - [`Compare::HumanNumeric`]: the key of a number with the rank of the unit behind the sign
//!   byte, `00` without a unit and `01` for `K` to `0A` for `Q`.
//! - [`Compare::Month`]: one byte, `00` without a month and `01` to `0C` for January to December.
//! - [`Compare::GeneralNumeric`]: the class of the line, and for a number the sign byte, the
//!   exponent, the digits and `00`.
//! - [`Compare::Random`]: the eight bytes of the hash of the text and of the salt.
//!
//! An exponent `e` from -127 to 126 is one byte, `e + 128`. A smaller exponent is `00` and the
//! eight inverted bytes of `-e - 127`. A larger exponent is `FF` and the eight bytes of `e - 127`.
//!
//! The bytes of a key do not hold three orders, because the orders are not transitive. [`RunOrder`]
//! compares two lines by what the order reads of each line:
//!
//! - `-V`: the runs of the text. The bytes order all lines but few, and `compare_version` tells
//!   the order of the others.
//! - `-R` beside `-d`, `-f` or `-i`: the hash of the text, and the text behind the filters.
//! - `-n` of a whole line that is a number of the C language: the number, in front of the keys.

pub mod fields;
pub mod quote;

mod ascii;
mod collate;
mod general;
mod locale;
mod mark;
mod months;
mod number;
mod random;
mod runorder;
mod version;

use std::cmp::Ordering;
use std::ops::Range;

use crate::strsort::shared_length;
use sortnet_mlir::Order;

pub use collate::Collator;
pub use locale::{Locale, NumberFormat, collating_name, collation_failed};
pub use mark::{Marks, marked, selectors};
pub use months::MonthNames;
pub use random::salt_from;
pub use runorder::RunOrder;

/// How the lines compare.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Compare {
    /// The order of the bytes behind the filters, or of the collation.
    #[default]
    Bytes,
    /// `-n`: the value of the leading number.
    Numeric,
    /// `-h`: the value of the leading number with a unit.
    HumanNumeric,
    /// `-M`: the month that the text starts with.
    Month,
    /// `-g`: the value of the leading number, read with any precision.
    GeneralNumeric,
    /// `-R`: the hash of the text and of the salt.
    Random,
}

/// The count of bytes of the salt of `-R`.
pub const SALT_LEN: usize = 16;

/// The options of one order: of the whole line, or of one key of `-k`.
///
/// The reference refuses `-d` and `-i` beside `-n`, `-h`, `-M` and `-g`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Options {
    pub compare: Compare,
    /// `-b`: skip the blanks in front of the text.
    pub ignore_leading_blanks: bool,
    /// `-d`: keep only the ASCII letters, digits and blanks.
    pub dictionary: bool,
    /// `-f`: read a lower-case ASCII letter as the upper-case letter.
    pub ignore_case: bool,
    /// `-i`: keep only the printing ASCII bytes.
    pub ignore_nonprinting: bool,
    /// `-r`: reverse the order.
    pub reverse: bool,
    pub locale: Locale,
    /// The salt of `-R`. The reference draws the salt once for a run.
    pub random_salt: [u8; SALT_LEN],
}

impl Options {
    /// `needs_key` tells whether the order differs from the byte order of the whole line.
    #[must_use]
    fn needs_key(&self) -> bool {
        self.compare != Compare::Bytes
            || self.ignore_leading_blanks
            || self.filters()
            || self.reverse
            || self.locale.collation.is_some()
    }

    /// `compares_groups` tells whether the order is `-R` beside a filter. The filters then decide
    /// whether two texts are equal, and the hash of the unfiltered texts orders the other pairs,
    /// so the bytes of no key hold the order.
    #[must_use]
    fn compares_groups(&self) -> bool {
        self.compare == Compare::Random && self.filters()
    }

    /// `whole_line` returns how the bytes of the whole line order two lines with equal keys, or
    /// None when such lines keep the order of the input. `last_resort` is the answer of
    /// [`Choice::has_last_resort`](fields::Choice::has_last_resort).
    ///
    /// A line that the reference compares by the collation alone gets the descending bytes, also
    /// without a last resort.
    fn whole_line(&self, last_resort: bool) -> Option<Order> {
        let collated = self.collation().is_some() && !self.ignore_leading_blanks;
        match collated {
            true => Some(Order::Descending),
            false => last_resort.then_some(Order::Ascending),
        }
    }

    /// `collation` returns the collation, for an order that reads the collation.
    fn collation(&self) -> Option<&Collator> {
        let reads = self.compare == Compare::Bytes && !self.filters();
        self.locale.collation.as_ref().filter(|_| reads)
    }

    /// `filters` tells whether `-d`, `-f` or `-i` is set.
    fn filters(&self) -> bool {
        self.filter() != 0
    }

    /// `filter` returns the place of the filters in [`FILTERED`].
    #[inline]
    fn filter(&self) -> usize {
        let bit = |set: bool, bit: usize| if set { bit } else { 0 };
        bit(self.dictionary, DICTIONARY)
            | bit(self.ignore_case, IGNORE_CASE)
            | bit(self.ignore_nonprinting, IGNORE_NONPRINTING)
    }

    /// `drops_bytes` tells whether `-d` or `-i` is set.
    fn drops_bytes(&self) -> bool {
        self.dictionary || self.ignore_nonprinting
    }
}

/// `append_key` appends the key of `line` to `key`.
///
/// The byte order of two keys is the order that the reference gives two lines before the last
/// resort, the compare of the whole lines. Two keys are equal exactly when the reference takes
/// the lines for equal.
pub fn append_key(options: &Options, line: &[u8], key: &mut Vec<u8>) {
    let start = key.len();
    let numbers = &options.locale.numbers;
    match options.compare {
        Compare::Bytes => match options.collation() {
            Some(collator) => collator.append_sort_key(selected(options, line), key),
            None => append_text(options, line, key),
        },
        Compare::Numeric => number::append_number_key(line, key, false, numbers),
        Compare::HumanNumeric => number::append_number_key(line, key, true, numbers),
        Compare::Month => {
            let month = months::month_at(trim_blanks(line), options.locale.months.as_ref());
            key.push(month.map_or(0, |(month, _)| month));
        }
        Compare::GeneralNumeric => general::append_general_key(line, key, numbers.decimal_point),
        Compare::Random => random::append_key(options, line, key),
    }
    if options.reverse {
        number::invert(&mut key[start..]);
    }
}

/// `read_range` returns the part of `line` that the order reads, which is the part that `--debug`
/// marks: the whole text for the bytes and for `-R`, the number for `-n`, `-h` and `-g`, and the
/// month name for `-M`. An order that finds nothing returns an empty range at the place of the
/// search.
#[must_use]
fn read_range(options: &Options, line: &[u8]) -> Range<usize> {
    let text = selected(options, line);
    let blanks = line.len() - text.len();
    let point = options.locale.numbers.decimal_point;
    let read = match options.compare {
        Compare::Bytes | Compare::Random => 0..text.len(),
        Compare::Numeric => number::marked_range(text, false, point),
        Compare::HumanNumeric => number::marked_range(text, true, point),
        Compare::GeneralNumeric => general::leading_gen_range(text, point),
        Compare::Month => {
            let name = trim_blanks(text);
            let start = text.len() - name.len();
            let month = months::month_at(name, options.locale.months.as_ref());
            start..start + month.map_or(0, |(_, length)| length)
        }
    };
    read.start + blanks..read.end + blanks
}

/// `starts_with_name` tells whether `text` starts with `name`. The case does not count.
#[inline]
pub(crate) fn starts_with_name(text: &[u8], name: &[u8]) -> bool {
    let front = text.get(..name.len());
    front.is_some_and(|front| front.eq_ignore_ascii_case(name))
}

/// `selected` returns `line` without the blanks that `-b` skips.
pub(crate) fn selected<'a>(options: &Options, line: &'a [u8]) -> &'a [u8] {
    match options.ignore_leading_blanks {
        true => trim_blanks(line),
        false => line,
    }
}

/// `trim_blanks` returns `line` without the ASCII blanks in front.
#[must_use]
fn trim_blanks(line: &[u8]) -> &[u8] {
    line.trim_ascii_start()
}

/// `filtered_byte` returns what the filters leave of `byte`, or None for a dropped byte.
pub(crate) fn filtered_byte(options: &Options, byte: u8) -> Option<u8> {
    let kept = FILTERED[options.filter()][usize::from(byte)];
    // Every filter that drops bytes drops the zero byte.
    (kept != 0 || !options.drops_bytes()).then_some(kept)
}

/// What the filters leave of each byte, for each [`Options::filter`]. A dropped byte is zero.
static FILTERED: [[u8; 256]; 8] = {
    let mut tables = [[0; 256]; 8];
    let mut at = 0;
    while at < 8 * 256 {
        let (filter, byte) = (at / 256, at as u8);
        let word = byte.is_ascii_alphanumeric() || byte.is_ascii_whitespace();
        let printing = byte.is_ascii() && !byte.is_ascii_control();
        if (filter & DICTIONARY == 0 || word) && (filter & IGNORE_NONPRINTING == 0 || printing) {
            tables[filter][at % 256] = match filter & IGNORE_CASE {
                0 => byte,
                _ => byte.to_ascii_uppercase(),
            };
        }
        at += 1;
    }
    tables
};

/// The bits of [`Options::filter`].
const DICTIONARY: usize = 1;
const IGNORE_CASE: usize = 2;
const IGNORE_NONPRINTING: usize = 4;

/// The bytes that end a text, which put a text in front of every longer text with the same start.
pub(crate) const TEXT_END: [u8; 2] = [0x00, 0x00];

/// `append_text_byte` appends one byte of a text. A zero byte gets `FF` behind, which keeps the
/// zero byte apart from the end of a text.
#[inline]
pub(crate) fn append_text_byte(byte: u8, key: &mut Vec<u8>) {
    key.push(byte);
    if byte == 0 {
        key.push(0xFF);
    }
}

/// `compare_texts` returns the order of the keys of two texts, for the order of the bytes behind
/// the filters or of a collation. The compare stops at the first difference and builds no key.
pub(crate) fn compare_texts(options: &Options, one: &[u8], two: &[u8]) -> Ordering {
    let (one, two) = (selected(options, one), selected(options, two));
    match options.collation() {
        Some(collator) => collator.compare(one, two),
        None if options.filters() => compare_filtered(options, one, two),
        None => one.cmp(two),
    }
}

/// `compare_filtered` returns the order of what the filters leave of two texts.
pub(crate) fn compare_filtered(options: &Options, one: &[u8], two: &[u8]) -> Ordering {
    let same = shared_length(one, two);
    let left = one[same..].iter();
    let right = two[same..].iter();
    let kept = |&byte: &u8| filtered_byte(options, byte);
    left.filter_map(kept).cmp(right.filter_map(kept))
}

/// `append_text` appends the text of `line` behind the filters.
fn append_text(options: &Options, line: &[u8], key: &mut Vec<u8>) {
    let text = selected(options, line);
    if options.drops_bytes() {
        let kept = &FILTERED[options.filter()];
        let mut end = key.len();
        key.resize(end + text.len(), 0);
        for &byte in text {
            let kept = kept[usize::from(byte)];
            key[end] = kept;
            end += usize::from(kept != 0);
        }
        key.truncate(end);
    } else if text.contains(&0) {
        for byte in text.iter().filter_map(|&byte| filtered_byte(options, byte)) {
            append_text_byte(byte, key);
        }
    } else {
        // No byte drops out and no byte takes two bytes: the text is copied at once.
        let start = key.len();
        key.extend_from_slice(text);
        if options.ignore_case {
            key[start..].make_ascii_uppercase();
        }
    }
    key.extend_from_slice(&TEXT_END);
}

/// `append_whole_line` appends the bytes of `line` to `key` for the last resort. The descending
/// form inverts every byte, writes a zero byte as `FF 00` and ends with `FF FF`, so a longer line
/// comes first.
fn append_whole_line(line: &[u8], order: Order, key: &mut Vec<u8>) {
    match order {
        Order::Ascending => key.extend_from_slice(line),
        Order::Descending => {
            key.reserve(line.len() + 2);
            if line.contains(&0) {
                for &byte in line {
                    key.push(!byte);
                    if byte == 0 {
                        key.push(0x00);
                    }
                }
            } else {
                key.extend(line.iter().map(|byte| !byte));
            }
            key.extend_from_slice(&[0xFF, 0xFF]);
        }
    }
}

#[cfg(test)]
mod tests {
    use icu_locale::locale;
    use snelsort_testkit::Rng;

    use super::{
        Collator, Compare, NumberFormat, Options, Order, SALT_LEN, append_key, append_whole_line,
        filtered_byte, selected,
    };

    /// `flags` returns the options of `compare` with one flag for each bit of `bits`.
    fn flags(compare: Compare, bits: u8) -> Options {
        Options {
            compare,
            ignore_leading_blanks: bits & 1 != 0,
            ignore_case: bits & 2 != 0,
            reverse: bits & 4 != 0,
            dictionary: bits & 8 != 0,
            ignore_nonprinting: bits & 16 != 0,
            ..Options::default()
        }
    }

    /// `collated` returns `options` with the collation of American English.
    fn collated(mut options: Options) -> Options {
        options.locale.collation = Collator::of(&locale!("en-US"));
        assert!(options.locale.collation.is_some(), "no data for en-US");
        options
    }

    /// `option_sets` returns every set of options that the reference accepts for one order, in
    /// the C locale and under a collation.
    fn option_sets() -> Vec<Options> {
        let mut sets = Vec::new();
        for bits in 0..32 {
            sets.push(flags(Compare::Bytes, bits));
            sets.push(Options {
                random_salt: [bits ^ 0x5E; SALT_LEN],
                ..flags(Compare::Random, bits)
            });
        }
        let comma = NumberFormat {
            decimal_point: b',',
            thousands: None,
        };
        for bits in 0..8 {
            let numbers = [
                Compare::Numeric,
                Compare::HumanNumeric,
                Compare::GeneralNumeric,
            ];
            for compare in numbers.into_iter().chain([Compare::Month]) {
                sets.push(flags(compare, bits));
            }
            for compare in numbers {
                let mut options = flags(compare, bits);
                options.locale.numbers = comma;
                sets.push(options);
            }
        }
        let under_a_collation: Vec<_> = sets.iter().cloned().map(collated).collect();
        sets.extend(under_a_collation);
        sets
    }

    /// `drawn_lines` returns `count` lines of the bytes that count for an order.
    fn drawn_lines(seed: u64, count: usize) -> Vec<Vec<u8>> {
        const ALPHABETS: [&[u8]; 8] = [
            b"ab \t",
            b"0123456789.-+KkM",
            b"JAanFeb ru\t\x00\x7f\xff",
            b" jan\x00\x0b\x0c\r\n-_.,0OoKQi",
            b"caf\xc3\xa9Caf\xcc\x81\xc3\x84\x00\xe9\0",
            b"\xe2\x80\x8b\xef\xac\x81aA_- 01,.\x00",
            b"0123456789.eExXpP+-",
            b"infnanINF01 \t\x00",
        ];
        let mut rng = Rng::new(seed);
        let line = |_| {
            let alphabet = *rng.pick(&ALPHABETS);
            snelsort_testkit::line(&mut rng, alphabet, 0, 39)
        };
        (0..count).map(line).collect()
    }

    /// `key_of` returns the key of `line`.
    fn key_of(options: &Options, line: &[u8]) -> Vec<u8> {
        let mut key = Vec::new();
        append_key(options, line, &mut key);
        key
    }

    #[test]
    fn no_key_starts_another_key() {
        let lines = drawn_lines(0x0005_EED1, 600);
        for options in option_sets() {
            let mut keys: Vec<_> = lines.iter().map(|line| key_of(&options, line)).collect();
            keys.sort();
            keys.dedup();
            for pair in keys.windows(2) {
                assert!(!pair[1].starts_with(&pair[0]), "{pair:?} for {options:?}");
            }
        }
    }

    #[test]
    fn the_reverse_option_inverts_every_bit_of_the_key() {
        let lines = drawn_lines(0x0005_EED2, 400);
        for forward in option_sets().into_iter().filter(|options| !options.reverse) {
            let backward = Options {
                reverse: true,
                ..forward.clone()
            };
            for line in &lines {
                let inverted: Vec<u8> = key_of(&forward, line).iter().map(|byte| !byte).collect();
                assert_eq!(
                    key_of(&backward, line),
                    inverted,
                    "{line:?} for {forward:?}"
                );
            }
        }
    }

    #[test]
    fn the_key_of_a_collation_orders_two_lines_as_the_collation_and_the_reverse_bytes() {
        let mut lines = drawn_lines(0x0005_EED3, 200);
        let more = [
            "",
            " ",
            "-",
            "\u{1}",
            "\u{301}",
            "cote",
            "c\u{f4}te",
            "cot\u{e9}",
            "c\u{f4}t\u{e9}",
        ];
        lines.extend(more.map(|line| line.as_bytes().to_vec()));
        for tag in [locale!("en-US"), locale!("fr-CA")] {
            let mut options = Options::default();
            options.locale.collation = Collator::of(&tag);
            let order = options.whole_line(false).expect("a last resort");
            let collator = options.locale.collation.as_ref().expect("a collation");
            let key = |line: &Vec<u8>| {
                let mut key = key_of(&options, line);
                append_whole_line(line, order, &mut key);
                key
            };
            let keys: Vec<_> = lines.iter().map(key).collect();
            for (a, key_a) in lines.iter().zip(&keys) {
                for (b, key_b) in lines.iter().zip(&keys) {
                    let expected = collator.compare(a, b).then_with(|| b.cmp(a));
                    assert_eq!(key_a.cmp(key_b), expected, "{tag}: {a:?} and {b:?}");
                }
            }
        }
    }

    #[test]
    fn the_descending_bytes_of_two_lines_have_the_reverse_order_of_the_lines() {
        let lines = drawn_lines(0x0005_EED4, 200);
        assert!(lines.iter().any(|line| line.contains(&0)));
        assert!(
            lines
                .iter()
                .any(|line| !line.is_empty() && !line.contains(&0))
        );
        let descending = |line: &Vec<u8>| {
            let mut key = Vec::new();
            append_whole_line(line, Order::Descending, &mut key);
            key
        };
        for a in &lines {
            for b in &lines {
                assert_eq!(
                    descending(a).cmp(&descending(b)),
                    b.cmp(a),
                    "{a:?} and {b:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_line_compared_by_the_collation_alone_keeps_the_descending_bytes() {
        let alone = collated(Options::default());
        assert_eq!(alone.whole_line(true), Some(Order::Descending));
        assert_eq!(alone.whole_line(false), Some(Order::Descending));
        let others = [
            flags(Compare::Bytes, 0),
            collated(flags(Compare::Numeric, 0)),
            collated(flags(Compare::Bytes, 1)),
            collated(flags(Compare::Bytes, 2)),
            collated(flags(Compare::Bytes, 8)),
            collated(flags(Compare::Bytes, 16)),
        ];
        for options in others {
            assert_eq!(options.whole_line(true), Some(Order::Ascending));
            assert_eq!(options.whole_line(false), None, "{options:?}");
        }
    }

    #[test]
    fn only_the_byte_order_of_the_whole_line_needs_no_key() {
        for options in option_sets() {
            let plain = options == Options::default();
            assert_eq!(options.needs_key(), !plain, "{options:?}");
        }
    }

    #[test]
    fn the_copied_text_is_the_text_that_the_filters_write_byte_by_byte() {
        let mut lines = drawn_lines(0x0005_EED5, 600);
        lines.extend((0..=255).map(|byte| vec![byte]));
        lines.extend((0..=255).map(|byte| vec![byte, 0x00, byte]));
        for options in (0..32).map(|bits| flags(Compare::Bytes, bits)) {
            for line in &lines {
                let kept = selected(&options, line).iter();
                let mut key = Vec::new();
                for byte in kept.filter_map(|&byte| filtered_byte(&options, byte)) {
                    match byte {
                        0 => key.extend_from_slice(&[0x00, 0xFF]),
                        _ => key.push(byte),
                    }
                }
                key.extend_from_slice(&[0x00, 0x00]);
                if options.reverse {
                    key.iter_mut().for_each(|byte| *byte = !*byte);
                }
                assert_eq!(key_of(&options, line), key, "{line:?} under {options:?}");
            }
        }
    }
}
