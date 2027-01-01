//! The memory of a run (`-S`) and the count of files that one merge opens (`--batch-size`).
//!
//! The values and the refusals follow `GlobalSettings::parse_byte_count` and the options of
//! `uu_sort` 0.10.0 (`src/sort.rs`, commit 28b6856d, MIT license).

use std::ffi::{OsStr, OsString};
use std::fs;
use std::num::IntErrorKind;

use snelsort::extsort::{Batch, buffer, buffer_bytes, descriptor_limit, memory_bytes};
use snelsort::textorder::quote::named;

use crate::cli::Cli;
use crate::{Failure, value_in_a_message};

/// The units of `-S` from the first power of 1024 on.
const UNITS: [&str; 10] = ["kK", "mM", "gG", "tT", "P", "E", "Z", "Y", "R", "Q"];

/// The bytes of a block, the unit `b` in front of the last `b` of a size.
const BLOCK: u128 = 512;

/// The sizes of one run.
pub(crate) struct Sizes {
    /// The bytes of text that one buffer of the reference holds. The count of the buffers and the
    /// reads that fill the buffers both use the number.
    pub(crate) room: usize,
    /// The count of files that one merge opens.
    pub(crate) batch: Batch,
    /// The bytes of all inputs, or None when the size of an input is not known before the read.
    pub(crate) read: Option<usize>,
}

/// `sizes` returns the sizes that `cli` names. Without `-S` the memory depends on the size of
/// `files`. A refusal of `--batch-size` ends with `hint`.
pub(crate) fn sizes(
    cli: &Cli,
    program: &str,
    hint: &str,
    files: &[OsString],
) -> Result<Sizes, Failure> {
    let read: Vec<Option<u64>> = files.iter().map(|file| bytes_of(file)).collect();
    let budget = match &cli.buffer_size {
        Some(text) => byte_count(text).map_err(Failure::Message)?,
        None => buffer_bytes(&read),
    };
    let batch = match &cli.batch_size {
        Some(text) => batch_size(text, program, hint).map_err(Failure::Message)?,
        None => Batch::default(),
    };
    let read = read.into_iter().sum::<Option<u64>>();
    Ok(Sizes {
        room: buffer(budget),
        batch,
        read: read.and_then(|bytes| usize::try_from(bytes).ok()),
    })
}

/// `bytes_of` returns the size of the regular file `file`.
fn bytes_of(file: &OsStr) -> Option<u64> {
    if file == "-" {
        return None;
    }
    let meta = fs::metadata(file).ok()?;
    meta.is_file().then_some(meta.len())
}

/// `byte_count` returns the count of bytes that `text` names: a decimal, octal, hexadecimal or
/// binary number with a unit. Without a unit the number counts units of 1024 bytes.
fn byte_count(text: &str) -> Result<usize, String> {
    let quoted = named(OsStr::new(text));
    let invalid = || format!("invalid --buffer-size argument {quoted}");
    let too_large = || format!("--buffer-size argument {quoted} too large");
    let number = |digits: &str, radix: u32| {
        u128::from_str_radix(digits, radix).map_err(|error| {
            match *error.kind() == IntErrorKind::PosOverflow {
                true => too_large(),
                false => invalid(),
            }
        })
    };
    let counted = |bytes: u128| usize::try_from(bytes).map_err(|_| too_large());

    let size = text.trim();
    if size.is_empty() {
        return Err(invalid());
    }
    let (start, radix) = base(size);
    let behind = &size[start..];
    // The reference takes `8` and `9` behind an octal zero as digits, and then refuses the number.
    let digit = |letter: char| letter.is_digit(if radix == 8 { 10 } else { radix });
    let end = start + behind.find(|letter| !digit(letter)).unwrap_or(behind.len());
    let (digits, mut unit) = size.split_at(end);
    if unit.is_empty() {
        unit = "K";
    }
    // A `b` behind a unit changes nothing, and a `b` behind a `b` makes a block.
    if let Some(before) = unit.strip_suffix('b') {
        if digits.is_empty() {
            return Err(invalid());
        }
        unit = before;
    }
    if unit == "%" {
        // The reference divides first, so every part below 100 % is no memory at all.
        let memory = memory_bytes().ok_or_else(invalid)?;
        return counted((number(digits, 10)? / 100).saturating_mul(memory));
    }
    let factor = match unit {
        "" => Some(1),
        "b" => Some(BLOCK),
        _ if unit.len() > 1 => None,
        _ => UNITS
            .iter()
            .position(|letters| letters.contains(unit))
            .map(|power| 1024 << (10 * power)),
    };
    let Some(factor) = factor else {
        return Err(match digits.is_empty() {
            true => invalid(),
            false => format!("invalid suffix in --buffer-size argument {quoted}"),
        });
    };
    let count = match digits.is_empty() {
        true => 1,
        // The reference drops the zeros of an octal number, so `00K` is no number.
        false if radix == 8 => number(digits.trim_start_matches('0'), radix)?,
        false => number(&digits[start..], radix)?,
    };
    let bytes = count.checked_mul(factor).ok_or_else(too_large)?;
    counted(bytes)
}

/// `base` returns the length of the prefix that names the base of the number `size`, and the base.
fn base(size: &str) -> (usize, u32) {
    let digits = size.len()
        - size
            .trim_start_matches(|letter: char| letter.is_ascii_digit())
            .len();
    if size.starts_with("0x") {
        (2, 16)
    } else if size.starts_with("0b") && size.len() > 2 {
        (2, 2)
    } else if size.starts_with('0') && digits > 1 && !size.chars().all(|letter| letter == '0') {
        (0, 8)
    } else {
        (0, 10)
    }
}

/// `batch_size` returns the batch that `text` names. A refusal has several lines. `main` writes the
/// name of the program in front of the first line alone.
fn batch_size(text: &str, program: &str, hint: &str) -> Result<Batch, String> {
    let value = value_in_a_message(text);
    match text.parse().map(Batch::new) {
        Ok(Some(batch)) => Ok(batch),
        Ok(None) => Err(format!(
            "invalid --batch-size argument '{value}'\n\
             {program}: minimum --batch-size argument is '2'\n{hint}"
        )),
        Err(error) if *error.kind() == IntErrorKind::PosOverflow => {
            let limit = descriptor_limit().map_or_else(String::new, |limit| {
                format!("{program}: maximum --batch-size argument with current rlimit is {limit}\n")
            });
            let quoted = named(OsStr::new(text));
            Err(format!(
                "--batch-size argument {quoted} too large\n{limit}{hint}"
            ))
        }
        Err(_) => Err(format!("invalid --batch-size argument '{value}'\n{hint}")),
    }
}
