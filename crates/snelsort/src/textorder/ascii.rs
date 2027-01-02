//! The sort key of a text of ASCII bytes under a collation that orders ASCII text as the root
//! collation of Unicode.
//!
//! [`append_sort_key`] writes the bytes of the collator, without the collator. The key has four
//! levels, each behind a [`LEVEL_END`] and with a [`LEVEL_END`] at the end:
//!
//! 1. the weights of the letters, the digits and the symbols,
//! 2. the accents, which no ASCII text has,
//! 3. the capitals,
//! 4. the weights of the marks: the blanks and the punctuation.
//!
//! A control character that is no blank stands in no level. The levels behind the first level write
//! a run of equal weights as a count.

use std::cmp::Ordering;
use std::iter::repeat_n;

use crate::strsort::shared_length;

/// The byte in front of a level and behind a level.
const LEVEL_END: u8 = 1;

/// The weights of the symbols in the first level.
const SYMBOLS: [(u8, [u8; 2]); 9] = [
    (b'`', [0x0C, 0x04]),
    (b'^', [0x0C, 0x0A]),
    (b'+', [0x0C, 0x7B]),
    (b'<', [0x0C, 0x85]),
    (b'=', [0x0C, 0x87]),
    (b'>', [0x0C, 0x89]),
    (b'|', [0x0C, 0x8D]),
    (b'~', [0x0C, 0x91]),
    (b'$', [0x0D, 0xA9]),
];

/// The weights of the marks in the last level. A weight of one byte ends with a zero.
const MARKS: [(u8, [u8; 2]); 29] = [
    (b'\t', [0x03, 0x04]),
    (b'\n', [0x03, 0x06]),
    (0x0B, [0x03, 0x08]),
    (0x0C, [0x03, 0x0A]),
    (b'\r', [0x03, 0x0C]),
    (b' ', [0x04, 0]),
    (b'_', [0x05, 0x0A]),
    (b'-', [0x05, 0x0E]),
    (b',', [0x06, 0]),
    (b';', [0x07, 0x2A]),
    (b':', [0x07, 0x36]),
    (b'!', [0x07, 0x5A]),
    (b'?', [0x07, 0x64]),
    (b'.', [0x08, 0]),
    (b'\'', [0x09, 0x70]),
    (b'"', [0x09, 0x76]),
    (b'(', [0x09, 0x7C]),
    (b')', [0x09, 0x7E]),
    (b'[', [0x09, 0x80]),
    (b']', [0x09, 0x82]),
    (b'{', [0x09, 0x84]),
    (b'}', [0x09, 0x86]),
    (b'@', [0x0A, 0x7C]),
    (b'*', [0x0A, 0x7E]),
    (b'/', [0x0A, 0x88]),
    (b'\\', [0x0A, 0x8A]),
    (b'&', [0x0A, 0x8E]),
    (b'#', [0x0A, 0x94]),
    (b'%', [0x0A, 0x96]),
];

/// What one byte adds to a key. Two zeros stand for no weight.
#[derive(Clone, Copy)]
struct Row {
    /// The weight in the first level.
    first: [u8; 2],
    /// The weight in the last level.
    mark: [u8; 2],
}

/// The row of each byte.
static ROWS: [Row; 256] = {
    let none = Row {
        first: [0; 2],
        mark: [0; 2],
    };
    let mut rows = [none; 256];
    let mut index = 0;
    while index < SYMBOLS.len() {
        rows[SYMBOLS[index].0 as usize].first = SYMBOLS[index].1;
        index += 1;
    }
    let mut index = 0;
    while index < MARKS.len() {
        rows[MARKS[index].0 as usize].mark = MARKS[index].1;
        index += 1;
    }
    let mut digit = 0;
    while digit < 10 {
        rows[(b'0' + digit) as usize].first[0] = 0x12 + 2 * digit;
        digit += 1;
    }
    let mut letter = 0;
    while letter < 26 {
        rows[(b'a' + letter) as usize].first[0] = 0x2B + 2 * letter;
        rows[(b'A' + letter) as usize].first[0] = 0x2B + 2 * letter;
        letter += 1;
    }
    rows
};

/// How a level writes a run of common weights.
struct Common {
    /// The byte of a run of one weight in front of a lower weight or of the end.
    low: u8,
    /// The byte of a run of one weight in front of a higher weight.
    high: u8,
    /// The byte of `most` weights.
    middle: u8,
    most: usize,
}

const ACCENTS: Common = Common {
    low: 0x05,
    high: 0x45,
    middle: 0x25,
    most: 0x21,
};

const CAPITALS: Common = Common {
    low: 0x05,
    high: 0xC5,
    middle: 0x65,
    most: 0x61,
};

const LAST: Common = Common {
    low: 0x1C,
    high: 0xFC,
    middle: 0x8C,
    most: 0x71,
};

impl Common {
    /// `append` appends a run of `count` common weights to `key`. `rises` tells whether a higher
    /// weight follows the run.
    #[inline]
    fn append(&self, count: usize, rises: bool, key: &mut Vec<u8>) {
        let Some(count) = count.checked_sub(1) else {
            return;
        };
        key.extend(repeat_n(self.middle, count / self.most));
        let rest = (count % self.most) as u8;
        key.push(match rises {
            true => self.high - rest,
            false => self.low + rest,
        });
    }
}

/// `compare` returns the order of the sort keys of two texts of ASCII bytes. The first weight that
/// differs answers most pairs, and the other pairs need the keys.
pub(crate) fn compare(one: &[u8], two: &[u8]) -> Ordering {
    if one == two {
        return Ordering::Equal;
    }
    let same = shared_length(one, two);
    fn weights(text: &[u8]) -> impl Iterator<Item = [u8; 2]> + '_ {
        let first = text.iter().map(|&byte| ROWS[usize::from(byte)].first);
        first.filter(|weight| weight[0] != 0)
    }
    weights(&one[same..])
        .cmp(weights(&two[same..]))
        .then_with(|| {
            let (mut key, mut other) = (Vec::new(), Vec::new());
            append_sort_key(one, &mut key);
            append_sort_key(two, &mut other);
            key.cmp(&other)
        })
}

/// `append_sort_key` appends the sort key of `text` to `key`. Every byte of `text` is ASCII.
pub(crate) fn append_sort_key(text: &[u8], key: &mut Vec<u8>) {
    let row = |byte: u8| ROWS[usize::from(byte)];
    let mut end = key.len();
    // The room for the longest first level. The walk writes both bytes of each weight, and steps
    // only over the bytes that are not zero.
    key.resize(end + 2 * text.len(), 0);
    let (mut weights, mut capitals, mut marks) = (0, false, false);
    for &byte in text {
        let Row { first, mark } = row(byte);
        key[end] = first[0];
        end += usize::from(first[0] != 0);
        key[end] = first[1];
        end += usize::from(first[1] != 0);
        weights += usize::from(first[0] != 0);
        capitals |= byte.is_ascii_uppercase();
        marks |= mark[0] != 0;
    }
    key.truncate(end);

    key.push(LEVEL_END);
    ACCENTS.append(weights, false, key);
    key.extend([LEVEL_END; 2]);
    let mut run = weights;
    if capitals {
        run = 0;
        for &byte in text {
            if byte.is_ascii_uppercase() {
                CAPITALS.append(run, true, key);
                key.push(if byte == b'W' { 0xE0 } else { 0xDC });
                run = 0;
            } else {
                run += usize::from(row(byte).first[0] != 0);
            }
        }
    }
    CAPITALS.append(run, false, key);
    key.extend([LEVEL_END; 2]);
    let mut run = weights;
    if marks {
        run = 0;
        for &byte in text {
            let Row { first, mark } = row(byte);
            if mark[0] != 0 {
                LAST.append(run, false, key);
                key.extend(mark.into_iter().filter(|&byte| byte != 0));
                run = 0;
            } else {
                run += usize::from(first[0] != 0);
            }
        }
    }
    LAST.append(run, false, key);
    key.push(LEVEL_END);
}
