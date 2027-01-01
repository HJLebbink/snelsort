//! The version order of `-V`.
//!
//! [`compare_version`] follows `version_cmp`, `version_non_digit_cmp` and `remove_file_ending` of
//! `src/lib/features/version_cmp.rs` of `uucore` 0.10.0 (commit 28b6856d, MIT license).
//!
//! The order compares the runs of non-digits and the runs of digits of two lines in turn. A run of
//! non-digits puts `~` in front of the end of the run, then the letters, then the other bytes. A
//! run of digits counts by the length without the zeros in front, then by the digits.
//!
//! [`append_key`] writes the key of a text, whose bytes hold the order. One kind of group has no
//! such order. Two lines compare without the file endings, unless the bytes in front of the endings
//! are equal, so zeros in front of a number can turn three lines in a circle:
//!
//! ```text
//! a1.tar and a01.tar   equal: a1 and a01
//! a01.tar and a1.gz    equal: a01 and a1
//! a1.gz and a1.tar     apart: a1 and a1 are equal, so the endings count
//! ```
//!
//! A circle needs two lines that differ in zeros, and two lines with different endings.
//! [`Difference::of`] finds both.

use std::cmp::Ordering;

/// `compare_version` returns the order of two texts under `-V`.
#[inline]
#[must_use]
pub(crate) fn compare_version(a: &[u8], b: &[u8]) -> Ordering {
    let (form_a, form_b) = (form_of(a), form_of(b));
    if a == b || form_a != form_b {
        return form_a.cmp(&form_b);
    }
    let (cut_a, cut_b) = (file_ending(a), file_ending(b));
    let dot = usize::from(form_a == DOTTED);
    let (a, b) = (&a[dot..], &b[dot..]);
    match a[..cut_a] == b[..cut_b] {
        true => compare_runs(a, b),
        false => compare_runs(&a[..cut_a], &b[..cut_b]),
    }
}

/// `ending_place` returns the place of the file ending in `text`, a text of `-V`.
pub(crate) fn ending_place(text: &[u8]) -> usize {
    usize::from(form_of(text) == DOTTED) + file_ending(text)
}

/// `compare_in_group` answers [`compare_version`] for two texts with equal runs in front of the
/// file endings, each text beside the [`ending_place`]. The endings count only where the bytes in
/// front are the same.
#[inline]
pub(crate) fn compare_in_group((a, place): (&[u8], usize), (b, other): (&[u8], usize)) -> Ordering {
    match a[..place] == b[..other] {
        true => compare_runs(&a[place..], &b[other..]),
        false => Ordering::Equal,
    }
}

/// `compare_runs` compares two texts run by run.
fn compare_runs(mut a: &[u8], mut b: &[u8]) -> Ordering {
    while !a.is_empty() || !b.is_empty() {
        let (text_a, number_a, rest_a) = next_runs(a);
        let (text_b, number_b, rest_b) = next_runs(b);
        let order = compare_non_digits(text_a, text_b)
            .then_with(|| number_a.len().cmp(&number_b.len()))
            .then_with(|| number_a.cmp(number_b));
        if order != Ordering::Equal {
            return order;
        }
        (a, b) = (rest_a, rest_b);
    }
    Ordering::Equal
}

/// `next_runs` returns the run of non-digits at the front of `text`, the next run of digits
/// without the zeros in front, and the rest.
#[inline]
fn next_runs(text: &[u8]) -> (&[u8], &[u8], &[u8]) {
    let digit = text.iter().position(u8::is_ascii_digit);
    let (non_digits, rest) = text.split_at(digit.unwrap_or(text.len()));
    let end = rest.iter().position(|byte| !byte.is_ascii_digit());
    let (digits, rest) = rest.split_at(end.unwrap_or(rest.len()));
    let zeros = digits.iter().take_while(|&&byte| byte == b'0').count();
    (non_digits, &digits[zeros..], rest)
}

/// `compare_non_digits` compares two runs of non-digits: the ranks of the first two bytes that
/// differ, or of a byte and the end of the other run.
#[inline]
fn compare_non_digits(a: &[u8], b: &[u8]) -> Ordering {
    let same = a.iter().zip(b).take_while(|(one, two)| one == two).count();
    let rank = |run: &[u8]| {
        run.get(same)
            .map_or(RUN_END, |&byte| RUN_OF[usize::from(byte)])
    };
    rank(a).cmp(&rank(b))
}

/// `file_ending` returns the count of bytes of `line` in front of the file ending, without the dot
/// that a line can start with. The file ending is the last row of parts `.name` of letters, digits
/// and `~`, where each name starts with a letter or `~`.
#[must_use]
fn file_ending(line: &[u8]) -> usize {
    let line = line.strip_prefix(b".").unwrap_or(line);
    let mut ending = None;
    let mut after_dot = false;
    for (index, &byte) in line.iter().enumerate() {
        if byte == b'.' {
            if ending.is_none() || after_dot {
                ending = Some(index);
            }
            after_dot = true;
        } else {
            let in_a_name = match after_dot {
                true => byte.is_ascii_alphabetic(),
                false => byte.is_ascii_alphanumeric(),
            };
            if !in_a_name && byte != b'~' {
                ending = None;
            }
            after_dot = false;
        }
    }
    ending.filter(|_| !after_dot).unwrap_or(line.len())
}

/// The rank of each byte in a run of non-digits: `~`, then the end of the run, then the letters,
/// then the other bytes. A digit has the rank of the end of a run.
static RUN_OF: [u8; 256] = {
    let mut table = [RUN_END; 256];
    table[b'~' as usize] = 0;
    let mut rank = RUN_END;
    let mut letters = true;
    loop {
        let mut byte = 0;
        while byte < 256 {
            let found = byte as u8;
            let other = !found.is_ascii_alphanumeric() && found != b'~';
            if (letters && found.is_ascii_alphabetic()) || (!letters && other) {
                rank += 1;
                table[byte] = rank;
            }
            byte += 1;
        }
        if !letters {
            break;
        }
        letters = false;
    }
    table
};

/// The rank of the end of a run of non-digits in [`RUN_OF`].
const RUN_END: u8 = 1;

/// The form of a line, which the compare answers in front of the runs: the empty line, `.`, `..`,
/// a line with a dot in front, and every other line, in the order of `-V`.
type Form = u8;

/// The form of a line with a dot in front.
const DOTTED: Form = 3;

/// `form_of` returns the form of `line`.
#[inline]
fn form_of(line: &[u8]) -> Form {
    match line {
        b"" => 0,
        b"." => 1,
        b".." => 2,
        [b'.', ..] => DOTTED,
        _ => 4,
    }
}

/// The count of digits that a second number holds in a key.
const MANY_DIGITS: u8 = u8::MAX;

/// `append_key` appends the key of `text` to `key`: the form, the runs in front of the file ending,
/// and the runs of the ending. The byte order of two keys is the order of the texts, but for the
/// pairs that differ in zeros and in the endings. No key starts another key.
///
/// Two texts with one key up to the answer are texts of one group ([`Difference`]).
pub(crate) fn append_key(text: &[u8], key: &mut Vec<u8>) -> Ending {
    let form = form_of(text);
    key.push(form);
    let in_text = ending_place(text);
    if form < DOTTED {
        return Ending {
            in_text,
            in_key: key.len(),
        };
    }
    let (front, ending) = text.split_at(in_text);
    append_runs(&front[usize::from(form == DOTTED)..], key);
    let in_key = key.len();
    append_runs(ending, key);
    Ending { in_text, in_key }
}

/// The place of the file ending of a text of `-V`.
pub(crate) struct Ending {
    pub(crate) in_text: usize,
    /// The place in the key behind the runs in front of the ending.
    pub(crate) in_key: usize,
}

/// `append_runs` appends the runs of `text`: the ranks of a run of non-digits and [`RUN_END`], then
/// the count of the digits without the zeros in front, and the digits. A [`RUN_END`] ends the text.
/// An empty text has two empty runs, because a text can start with a digit.
fn append_runs(mut text: &[u8], key: &mut Vec<u8>) {
    loop {
        let (non_digits, digits, rest) = next_runs(text);
        key.extend(non_digits.iter().map(|&byte| RUN_OF[usize::from(byte)]));
        key.push(RUN_END);
        match u8::try_from(digits.len()) {
            Ok(count) if count < MANY_DIGITS => key.push(count),
            _ => {
                key.push(MANY_DIGITS);
                key.extend((digits.len() as u64).to_be_bytes());
            }
        }
        key.extend(digits);
        if rest.is_empty() {
            break;
        }
        text = rest;
    }
    key.push(RUN_END);
}

/// What two texts differ in, or the texts of a group: texts with equal runs in front of the file
/// endings. The key bytes hold the order of a group that does not differ in both.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Difference {
    /// The zeros in front of a number, in front of the file endings.
    pub(crate) zeros: bool,
    /// The runs of the file endings.
    pub(crate) endings: bool,
}

impl Difference {
    /// `of` returns what `a` and `b` differ in, or None where the runs in front of the file endings
    /// order the two texts.
    pub(crate) fn of(a: &[u8], b: &[u8]) -> Option<Difference> {
        let form = form_of(a);
        if form != form_of(b) {
            return None;
        }
        if form < DOTTED {
            return Some(Difference::default());
        }
        let dot = usize::from(form == DOTTED);
        let (one, ending) = a[dot..].split_at(file_ending(a));
        let (two, other) = b[dot..].split_at(file_ending(b));
        (compare_runs(one, two) == Ordering::Equal).then(|| Difference {
            zeros: one != two,
            endings: compare_runs(ending, other) != Ordering::Equal,
        })
    }

    /// `and` returns what the texts of `self` and of `other` differ in together.
    pub(crate) fn and(self, other: Difference) -> Difference {
        Difference {
            zeros: self.zeros || other.zeros,
            endings: self.endings || other.endings,
        }
    }

    /// `can_circle` tells whether a group with the difference can hold a circle.
    pub(crate) fn can_circle(self) -> bool {
        self.zeros && self.endings
    }
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED};

    use super::*;

    /// `drawn` returns lines of digits, letters, dots, `~` and blanks, and lines with a run of
    /// digits near the count that one byte holds.
    fn drawn(count: usize) -> Vec<Vec<u8>> {
        const ALPHABET: &[u8] = b"0123456789abcXZ.-~ \t";
        const MARKED: [&str; 14] = [
            "",
            ".",
            "..",
            ".tar",
            "..tar",
            ".1",
            "a1.tar",
            "a01.tar",
            "a1.gz",
            "~1",
            "a~",
            "0",
            "00",
            "1.2.3.4.5.6.7.8.9.0.tar.gz",
        ];
        let mut rng = Rng::new(SEED);
        let line = |_| snelsort_testkit::line(&mut rng, ALPHABET, 0, 30);
        let mut lines: Vec<Vec<u8>> = (0..count).map(line).collect();
        lines.extend(MARKED.iter().map(|line| line.as_bytes().to_vec()));
        for digits in [253, 254, 255, 256, 400] {
            for last in ['1', '0', '9'] {
                lines.push(format!("{}{last}.tar", "0".repeat(digits)).into_bytes());
                lines.push(format!("{}{last}.tar", "7".repeat(digits)).into_bytes());
            }
        }
        lines
    }

    #[test]
    fn the_key_holds_the_order_but_for_pairs_that_differ_in_zeros_and_endings() {
        let lines = drawn(400);
        let key = |line: &Vec<u8>| {
            let mut key = Vec::new();
            append_key(line, &mut key);
            key
        };
        let keys: Vec<Vec<u8>> = lines.iter().map(key).collect();
        let mut apart = 0;
        for (one, key_one) in lines.iter().zip(&keys) {
            for (two, key_two) in lines.iter().zip(&keys) {
                let wanted = compare_version(one, two);
                let difference = Difference::of(one, two);
                if difference.is_some_and(Difference::can_circle) {
                    assert_eq!(wanted, Ordering::Equal, "{one:?} and {two:?}");
                    apart += 1;
                } else {
                    assert_eq!(key_one.cmp(key_two), wanted, "{one:?} and {two:?}");
                }
                assert!(key_one == key_two || !key_two.starts_with(key_one));
            }
        }
        assert!(apart > 10, "{apart} pairs");
    }

    #[test]
    fn the_order_is_not_transitive() {
        let equal = |one: &[u8], two: &[u8]| compare_version(one, two) == Ordering::Equal;
        assert!(equal(b"a1.tar", b"a01.tar"));
        assert!(equal(b"a01.tar", b"a1.gz"));
        assert_eq!(compare_version(b"a1.gz", b"a1.tar"), Ordering::Less);
        let difference = |one: &[u8], two: &[u8]| Difference::of(one, two).expect("one group");
        let zeros = difference(b"a1.tar", b"a01.tar");
        let endings = difference(b"a1.tar", b"a1.gz");
        assert!(!zeros.can_circle() && !endings.can_circle() && zeros.and(endings).can_circle());
        assert_eq!(Difference::of(b"a1.tar", b"a2.tar"), None);
    }
}
