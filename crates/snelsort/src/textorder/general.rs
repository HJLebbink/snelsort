//! The leading number of a line, as `-g` reads the number: any precision, hexadecimal numbers,
//! infinities and `nan`.
//!
//! The cut follows `get_leading_gen` and `general_bd_parse` of `src/sort.rs` of `uu_sort`, and the
//! value follows `src/lib/features/parser/num_parser.rs` of `uucore`, both 0.10.0 (commit 28b6856d,
//! MIT license).
//!
//! A key starts with the class of the line. The classes are, in order: no number, `nan`, `-inf`, a
//! number, and `inf`. A decimal number keeps every digit. A hexadecimal number goes through the
//! crates of the reference, `bigdecimal` and `num-bigint`, which round some values.

use std::ops::Range;

use bigdecimal::BigDecimal;
use num_bigint::{BigInt, BigUint};

use crate::textorder::number::{append_magnitude, invert};
use crate::textorder::{starts_with_name, trim_blanks};

const NO_NUMBER: u8 = 0x00;
const NAN: u8 = 0x01;
const MINUS_INFINITY: u8 = 0x02;
const NUMBER: u8 = 0x80;
const INFINITY: u8 = 0xFF;

/// The key of zero. Minus zero is equal to zero.
const ZERO: [u8; 3] = [NUMBER, 0x80, 0x00];

/// The largest exponent that is read exactly. The reference asks of a larger exponent only the
/// sign.
const EXPONENT_CAP: i128 = 1 << 70;

/// `infinity` returns the key of the infinity with the sign of the number.
const fn infinity(negative: bool) -> u8 {
    if negative { MINUS_INFINITY } else { INFINITY }
}

/// `append_general_key` appends the key of the leading number of `line`.
pub(crate) fn append_general_key(line: &[u8], key: &mut Vec<u8>, decimal_point: u8) {
    let cut = &line[leading_gen_range(line, decimal_point)];
    let (negative, unsigned) = match cut {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, cut),
    };

    let (radix, body) = match unsigned {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        _ => (10, unsigned),
    };
    let digits = |text: &[u8]| {
        let digit = |byte: &&u8| char::from(**byte).is_digit(radix);
        text.iter().take_while(digit).count()
    };
    let (int, mut rest) = body.split_at(digits(body));
    let mut frac: &[u8] = &[];
    if let Some(behind) = rest.strip_prefix(&[decimal_point]) {
        (frac, rest) = behind.split_at(digits(behind));
    }
    if int.is_empty() && frac.is_empty() {
        match unsigned.first() {
            // A prefix `0x` without a digit is zero.
            Some(b'0') => key.extend_from_slice(&ZERO),
            _ if starts_with_name(unsigned, b"inf") => key.push(infinity(negative)),
            _ if starts_with_name(unsigned, b"nan") => key.push(NAN),
            _ => key.push(NO_NUMBER),
        }
        return;
    }
    if int.iter().chain(frac).all(|&byte| byte == b'0') {
        key.extend_from_slice(&ZERO);
        return;
    }
    let exponent = read_exponent(rest, if radix == 16 { b'p' } else { b'e' });
    if radix == 16 {
        append_hexadecimal(negative, int, frac, exponent, key);
        return;
    }
    let scale = frac.len() as i128 - exponent;
    match exponent != 0 && i32::try_from(scale).is_err() {
        true if scale < 0 => key.push(infinity(negative)),
        true => key.extend_from_slice(&ZERO),
        false => append_number(negative, int, frac, scale as i64, key),
    }
}

/// `append_number` appends the key of the number with the digits `int` and `frac`, read as one
/// integer, times 10 to the power of minus `scale`.
fn append_number(negative: bool, int: &[u8], frac: &[u8], scale: i64, key: &mut Vec<u8>) {
    let digits = || int.iter().chain(frac).skip_while(|&&byte| byte == b'0');
    key.extend_from_slice(&[NUMBER, if negative { 0x00 } else { 0xFF }]);
    let magnitude = key.len();
    append_magnitude(digits().count() as i64 - scale - 1, digits(), key);
    if negative {
        invert(&mut key[magnitude..]);
    }
}

/// `append_hexadecimal` appends the key of a hexadecimal number. The value is the digits divided by
/// 16 for each digit of `frac`, times 2 to the power of `exponent`. The steps are the steps of the
/// reference, because each step can round.
fn append_hexadecimal(negative: bool, int: &[u8], frac: &[u8], exponent: i128, key: &mut Vec<u8>) {
    let Ok(places) = u32::try_from(frac.len()) else {
        // The reference refuses a number of so many digits.
        key.push(NO_NUMBER);
        return;
    };
    let value = |digits: &[u8]| BigUint::parse_bytes(digits, 16).unwrap_or_default();
    let digits = value(int) * BigUint::from(16u32).pow(places) + value(frac);
    if places == 0 && exponent == 0 {
        append_number(negative, digits.to_str_radix(10).as_bytes(), &[], 0, key);
        return;
    }
    let Ok(power) = i64::try_from(exponent) else {
        match exponent > 0 {
            true => key.push(infinity(negative)),
            false => key.extend_from_slice(&ZERO),
        }
        return;
    };
    let divisor = BigDecimal::from_bigint(BigInt::from(16u32).pow(places), 0);
    let scaled = BigDecimal::from_bigint(BigInt::from(digits), 0) / divisor;
    let number = scaled * BigDecimal::from(2).powi(power);
    let (digits, scale) = number.into_bigint_and_exponent();
    let digits = digits.magnitude().to_str_radix(10);
    append_number(negative, digits.as_bytes(), &[], scale, key);
}

/// `read_exponent` returns the exponent at the front of `rest` behind the `letter`, or 0 without an
/// exponent.
fn read_exponent(rest: &[u8], letter: u8) -> i128 {
    let (minus, digits) = match rest {
        [first, rest @ ..] if first.eq_ignore_ascii_case(&letter) => match rest {
            [b'-', digits @ ..] => (true, digits),
            [b'+', digits @ ..] => (false, digits),
            _ => (false, rest),
        },
        _ => return 0,
    };
    let digits = digits.iter().take_while(|byte| byte.is_ascii_digit());
    let value = digits.fold(0, |value, &byte| {
        (value * 10 + i128::from(byte - b'0')).min(EXPONENT_CAP)
    });
    if minus { -value } else { value }
}

/// `leading_gen_range` returns the part of `line` that can begin a number of `-g`, which is also
/// the part that `--debug` marks: `inf`, `-inf`, `nan`, or a sign, digits, one point and an
/// exponent.
pub(crate) fn leading_gen_range(line: &[u8], decimal_point: u8) -> Range<usize> {
    let text = trim_blanks(line);
    let start = line.len() - text.len();
    for name in [&b"inf"[..], b"-inf", b"nan"] {
        if starts_with_name(text, name) {
            return start..start + name.len();
        }
    }
    let (mut hexadecimal, mut point, mut exponent) = (false, false, false);
    let mut index = usize::from(matches!(text.first(), Some(b'-' | b'+')));
    while let Some(&byte) = text.get(index) {
        let next = text.get(index + 1);
        let letter = if hexadecimal { b'p' } else { b'e' };
        if hexadecimal && byte.is_ascii_hexdigit() {
            index += 1;
        } else if byte == b'0' && matches!(next, Some(b'x' | b'X')) {
            hexadecimal = true;
            index += 2;
        } else if byte.is_ascii_digit() {
            index += 1;
        } else if byte == decimal_point && !point && !exponent {
            point = true;
            index += 1;
        } else if byte.eq_ignore_ascii_case(&letter) && !exponent {
            // The letter counts only in front of a digit, with or without a sign between.
            let digit = index + 1 + usize::from(matches!(next, Some(b'-' | b'+')));
            if !text.get(digit).is_some_and(u8::is_ascii_digit) {
                break;
            }
            exponent = true;
            index = digit;
        } else {
            break;
        }
    }
    start..start + index
}
