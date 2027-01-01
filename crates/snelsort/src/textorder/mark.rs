//! The marks of `--debug`: below each line, one line of marks for each key of the run, and one more
//! for the last-resort compare of the whole line.
//!
//! The marks follow `Line::print_debug` of `src/sort.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT
//! license).

use std::io::{self, Write};

use crate::strsort::lines;

use crate::textorder::fields::{Choice, Fields, Global, Key, Run};
use crate::textorder::{Options, read_range};

/// The bytes of marked lines that one write takes.
const WRITE_FROM: usize = 1 << 16;

/// The mark of a key that reads no part of the line.
const NO_MATCH: &[u8] = b"^ no match for key";

/// The marks of one run.
///
/// ```
/// use snelsort::textorder::Marks;
/// use snelsort::textorder::fields::{Choice, Run};
///
/// let marks = Marks::of(&Run::default(), &Choice::default());
/// let mut written = Vec::new();
/// marks.write(&mut written, b"b\naa\n", b'\n').expect("a vector takes every byte");
/// assert_eq!(written, b"b\n_\naa\n__\n");
/// ```
pub struct Marks {
    /// The keys, each with the options that say which part of the selection counts.
    keys: Vec<(Key, Options)>,
    separator: Option<u8>,
    /// Whether the last-resort compare gets a line of marks.
    last_resort: bool,
}

impl Marks {
    /// `of` returns the marks of the run with the order `choice`.
    #[must_use]
    pub fn of(run: &Run, choice: &Choice) -> Marks {
        let keys = selectors(choice);
        // Only a run whose last key is the whole line in plain byte order has no last resort.
        let global = Global {
            reverse: false,
            ..choice.global
        };
        let plain = global == Global::default()
            && keys.last() == Some(&Key::whole_line(&Global::default()));
        Marks {
            last_resort: choice.has_last_resort() && !plain,
            keys: keys
                .into_iter()
                .map(|key| {
                    // `-V` reads the whole selection, as the byte order does.
                    let options = key.options(run).unwrap_or_default();
                    (key, options)
                })
                .collect(),
            separator: choice.separator,
        }
    }

    /// `write` writes every line of `text` with the marks. The bytes behind the last `terminator`
    /// are a line too.
    pub fn write(&self, writer: &mut impl Write, text: &[u8], terminator: u8) -> io::Result<()> {
        let mut rest = text;
        // One buffer for many lines: a buffer for each line was measured slower.
        let mut written = Vec::with_capacity(2 * WRITE_FROM);
        while let Some(line) = lines::first_line(rest, terminator) {
            self.append_line(&mut written, line);
            if written.len() >= WRITE_FROM {
                writer.write_all(&written)?;
                written.clear();
            }
            rest = rest.get(line.len() + 1..).unwrap_or_default();
        }
        writer.write_all(&written)
    }

    /// `append_line` appends one line and the marks. A newline ends the line also under `-z`.
    fn append_line(&self, written: &mut Vec<u8>, line: &[u8]) {
        let shown = |&byte: &u8| if byte == b'\t' { b'>' } else { byte };
        written.extend(line.iter().map(shown));
        written.push(b'\n');
        // The reference counts no zero byte of the line.
        let width = |part: &[u8]| part.iter().filter(|&&byte| byte != 0).count();
        let mut fields = Fields::new(line, self.separator);
        for (key, options) in &self.keys {
            let selection = key.selection_range_of(&mut fields);
            let read = read_range(options, &line[selection.clone()]);
            let (start, end) = (selection.start + read.start, selection.start + read.end);
            written.resize(written.len() + width(&line[..start]), b' ');
            match start == end {
                true => written.extend_from_slice(NO_MATCH),
                false => written.resize(written.len() + width(&line[start..end]), b'_'),
            }
            written.push(b'\n');
        }
        if self.last_resort {
            match line.is_empty() {
                true => written.extend_from_slice(NO_MATCH),
                false => written.resize(written.len() + line.len(), b'_'),
            }
            written.push(b'\n');
        }
    }
}

/// `marked` returns the function that writes one line of a merge with the marks.
pub fn marked(marks: &Marks) -> impl Fn(&mut dyn Write, &[u8]) -> io::Result<()> + Sync {
    |writer, line| {
        let mut written = Vec::with_capacity(4 * line.len());
        marks.append_line(&mut written, line);
        writer.write_all(&written)
    }
}

/// `selectors` returns the keys that a run reads: the keys of `-k`, or the whole line with the
/// global options.
#[must_use]
pub fn selectors(choice: &Choice) -> Vec<Key> {
    match choice.keys.is_empty() {
        true => vec![Key::whole_line(&choice.global)],
        false => choice.keys.clone(),
    }
}
