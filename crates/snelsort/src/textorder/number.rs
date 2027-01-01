//! The leading number of a line, as `-n` and `-h` read the number, and the weight of a whole line
//! under `-n`.
//!
//! The parser follows `NumInfo::parse`, `numeric_str_cmp` and `human_numeric_str_cmp` of
//! `src/numeric_str_cmp.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license).

use std::ops::Range;

use crate::textorder::locale::NumberFormat;
use crate::textorder::trim_blanks;

/// The units of `-h`, the smallest unit first. The rank of a unit is the place in the list, from
/// one.
const UNITS: &[u8] = b"KMGTPEZYRQ";

/// The leading number of a line.
struct Number {
    negative: bool,
    /// The power of ten of the first digit that is not zero.
    exponent: i64,
    /// The bytes from the first digit that is not zero to the end of the number, with the unit of
    /// `-h`. For a zero, the empty range behind the last digit, and for a line without a digit the
    /// empty range at the start of the line.
    range: Range<usize>,
}

/// `append_number_key` appends the key of the leading number of `line`: the sign, the rank of the
/// unit for `human`, the exponent, the digits, and a zero byte. A zero and a line without a number
/// have one key.
pub(crate) fn append_number_key(
    line: &[u8],
    key: &mut Vec<u8>,
    human: bool,
    format: &NumberFormat,
) {
    let number = parse(line, human, format.decimal_point, format.thousands);
    let digits = &line[number.range];
    if digits.is_empty() {
        key.push(0x80);
        return;
    }
    key.push(if number.negative { 0x00 } else { 0xFF });
    let magnitude = key.len();
    if human {
        key.push(digits.last().map_or(0, |&byte| unit_rank(byte)));
    }
    append_magnitude(number.exponent, digits.iter(), key);
    if number.negative {
        invert(&mut key[magnitude..]);
    }
}

/// `invert` inverts every bit, which reverses the order of the keys that differ in `bytes`.
pub(crate) fn invert(bytes: &mut [u8]) {
    for byte in bytes {
        *byte = !*byte;
    }
}

/// `append_magnitude` appends the exponent and the significant digits of a number, and a zero byte.
/// `digits` starts with a digit that is not zero. Bytes of `digits` that are no digits do not
/// count.
pub(crate) fn append_magnitude<'a>(
    exponent: i64,
    digits: impl Iterator<Item = &'a u8>,
    key: &mut Vec<u8>,
) {
    match exponent {
        -127..=126 => key.push((exponent + 128) as u8),
        127.. => {
            key.push(0xFF);
            key.extend_from_slice(&((exponent - 127) as u64).to_be_bytes());
        }
        _ => {
            key.push(0x00);
            key.extend_from_slice(&(!(exponent.unsigned_abs() - 127)).to_be_bytes());
        }
    }
    let mut end = key.len();
    for &byte in digits.filter(|byte| byte.is_ascii_digit()) {
        key.push(byte);
        if byte != b'0' {
            end = key.len();
        }
    }
    // The zeros behind the last digit that is not zero change no value.
    key.truncate(end);
    key.push(0x00);
}

/// `parse` reads the leading number of `line`: blanks, a minus sign, and digits with one
/// `decimal_point` and any `thousands`. A unit of `-h` ends the number for `human`.
fn parse(line: &[u8], human: bool, decimal_point: u8, thousands: Option<u8>) -> Number {
    let blanks = line.len() - trim_blanks(line).len();
    let negative = line.get(blanks) == Some(&b'-');
    let (mut exponent, mut point, mut digit) = (-1, false, false);
    let mut start = None;
    let mut end = line.len();
    let first = blanks + usize::from(negative);
    for (index, &byte) in line.iter().enumerate().skip(first) {
        if Some(byte) == thousands {
            continue;
        }
        if byte == decimal_point && !point {
            point = true;
            continue;
        }
        if !byte.is_ascii_digit() {
            end = index;
            break;
        }
        digit = true;
        if start.is_none() && byte == b'0' {
            exponent -= i64::from(point);
        } else {
            exponent += i64::from(!point);
            start.get_or_insert(index);
        }
    }
    let range = match start {
        Some(start) => start..end + usize::from(human && has_unit(line, end)),
        None if digit => end..end,
        None => 0..0,
    };
    Number {
        negative,
        exponent,
        range,
    }
}

/// `marked_range` returns the part of `line` that `--debug` marks for the leading number: the sign,
/// the digits and the unit. The marks of the reference know no thousands separator.
pub(crate) fn marked_range(line: &[u8], human: bool, decimal_point: u8) -> Range<usize> {
    let mut range = parse(line, human, decimal_point, None).range;
    if range == (0..0) {
        return range;
    }
    range.end += usize::from(human && has_unit(line, range.end));
    let front = line[..range.start].iter().rev();
    range.start -= front.take_while(|byte| b"-0.".contains(byte)).count();
    range
}

/// `unit_rank` returns the rank of the unit `byte`, or 0 for a byte that is no unit.
fn unit_rank(byte: u8) -> u8 {
    let unit = if byte == b'k' { b'K' } else { byte };
    let place = UNITS.iter().position(|&held| held == unit);
    place.map_or(0, |place| place as u8 + 1)
}

/// `has_unit` tells whether a unit stands at `index` of `line`.
fn has_unit(line: &[u8], index: usize) -> bool {
    line.get(index).is_some_and(|&byte| unit_rank(byte) != 0)
}

/// `whole_line_weight` returns the number that the whole of `line` is in the C locale. Under `-n`
/// the reference keeps the number of each line, and compares two such numbers before the keys. A
/// line with a letter, or with a plus sign in front, has no weight.
pub(crate) fn whole_line_weight(line: &[u8]) -> Option<f64> {
    if line.iter().any(u8::is_ascii_alphabetic) || trim_blanks(line).starts_with(b"+") {
        return None;
    }
    std::str::from_utf8(line).ok()?.parse().ok()
}
