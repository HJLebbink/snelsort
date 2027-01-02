//! The keys of `-k` and the separator of `-t`: the parse of a key definition, and the part of a
//! line that a key selects.
//!
//! The parse follows `FieldSelector::parse`, `parse_field_count`, `parse_ordering_options`,
//! `ordering_opts_string` and `ordering_incompatible`. The selection follows `tokenize_default`,
//! `tokenize_with_separator`, `resolve_index` and `get_range`. The old form `+POS1 -POS2` follows
//! `parse_legacy_part` and `legacy_key_to_k`. All are functions of `src/sort.rs` of `uu_sort`
//! 0.10.0 (commit 28b6856d, MIT license).
//!
//! A caller keeps the [`Options`] of each key and walks each line once for all keys:
//!
//! ```
//! use snelsort::textorder::append_key;
//! use snelsort::textorder::fields::{Fields, Global, Run, parse_key};
//!
//! let key = parse_key("2,2n", &Global::default()).expect("a valid definition");
//! let options = key.options(&Run::default()).expect("an order with a key");
//! let mut fields = Fields::new(b"a 10 c", None);
//! let mut bytes = Vec::new();
//! append_key(&options, key.selection_of(&mut fields), &mut bytes);
//! ```

use std::ffi::OsString;
use std::ops::Range;

use crate::textorder::quote::quoted;
use crate::textorder::{Compare, Locale, Options, SALT_LEN, trim_blanks};

/// The option letters of a key definition.
const LETTERS: &[u8] = b"bdfghiMnRrV";

/// The order of one key.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Order {
    #[default]
    Bytes,
    /// `-n`.
    Numeric,
    /// `-h`.
    HumanNumeric,
    /// `-M`.
    Month,
    /// `-g`.
    GeneralNumeric,
    /// `-V`, whose key bytes do not order every pair of lines.
    Version,
    /// `-R`.
    Random,
}

impl Order {
    /// `compare` returns the compare of the order, or None for `-V`.
    #[must_use]
    pub fn compare(self) -> Option<Compare> {
        match self {
            Self::Bytes => Some(Compare::Bytes),
            Self::Numeric => Some(Compare::Numeric),
            Self::HumanNumeric => Some(Compare::HumanNumeric),
            Self::Month => Some(Compare::Month),
            Self::GeneralNumeric => Some(Compare::GeneralNumeric),
            Self::Version => None,
            Self::Random => Some(Compare::Random),
        }
    }
}

/// What every key of a run reads from the run. The default is the C locale and an empty salt.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub locale: Locale,
    /// The salt of `-R`.
    pub random_salt: [u8; SALT_LEN],
}

/// The order that a command line names.
#[derive(Clone, Debug, Default)]
pub struct Choice {
    /// The ordering options in front of the keys.
    pub global: Global,
    /// `-s`.
    pub stable: bool,
    /// `-u`.
    pub unique: bool,
    /// The byte of `-t`.
    pub separator: Option<u8>,
    /// The keys of `-k`.
    pub keys: Vec<Key>,
}

impl Choice {
    /// `has_last_resort` tells whether the bytes of the whole lines order lines with equal keys.
    #[must_use]
    pub fn has_last_resort(&self) -> bool {
        !(self.global.modes.is_random() || self.stable || self.unique)
    }
}

/// One end of a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyPosition {
    /// The field, from one.
    pub field: usize,
    /// The byte of the field, from one. Zero is the end of the field, which only the end of a key
    /// can name.
    pub char: usize,
    /// Whether the position skips the blanks in front of the field.
    pub ignore_blanks: bool,
}

/// One key of `-k`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key {
    pub from: KeyPosition,
    /// The last position, or None for the end of the line.
    pub to: Option<KeyPosition>,
    pub order: Order,
    /// `d`.
    pub dictionary: bool,
    /// `f`.
    pub ignore_case: bool,
    /// `i`.
    pub ignore_nonprinting: bool,
    /// `r`.
    pub reverse: bool,
}

impl Key {
    /// `options` returns the options that order the selection of the key, or None for `-V`. The
    /// selection starts behind the blanks that the key skips.
    #[must_use]
    pub fn options(&self, run: &Run) -> Option<Options> {
        Some(Options {
            compare: self.order.compare()?,
            ignore_leading_blanks: false,
            dictionary: self.dictionary,
            ignore_case: self.ignore_case,
            ignore_nonprinting: self.ignore_nonprinting,
            reverse: self.reverse,
            locale: run.locale.clone(),
            random_salt: run.random_salt,
        })
    }

    /// `selection_of` returns the part of the line of `fields` that the key selects.
    #[must_use]
    pub fn selection_of<'a>(&self, fields: &mut Fields<'a>) -> &'a [u8] {
        &fields.line[self.selection_range_of(fields)]
    }

    /// `selection_range_of` returns the place of the selection in the line of `fields`.
    #[must_use]
    pub fn selection_range_of(&self, fields: &mut Fields<'_>) -> Range<usize> {
        let length = fields.line.len();
        let first = KeyPosition {
            field: 1,
            char: 1,
            ignore_blanks: false,
        };
        // The whole line needs no walk over the fields.
        if self.from == first && self.to.is_none() {
            return 0..length;
        }
        let from = match resolve(fields, &self.from) {
            Resolved::Start(index) => index,
            Resolved::TooHigh => return length..length,
            // No start of a key has the character zero.
            Resolved::TooLow | Resolved::End(_) => return 0..0,
        };
        let to = match self.to.as_ref().map(|to| resolve(fields, to)) {
            Some(Resolved::Start(index)) => index + 1,
            Some(Resolved::End(index)) => index,
            None | Some(Resolved::TooHigh) => length,
            Some(Resolved::TooLow) => return 0..0,
        };
        from..to.max(from)
    }

    /// `whole_line` returns the key of a run without `-k`: the whole line with the options of
    /// `global`.
    #[must_use]
    pub fn whole_line(global: &Global) -> Key {
        Key {
            from: KeyPosition {
                field: 1,
                char: 1,
                ignore_blanks: global.ignore_leading_blanks,
            },
            to: None,
            order: global.modes.to_order(),
            dictionary: global.dictionary,
            ignore_case: global.ignore_case,
            ignore_nonprinting: global.ignore_nonprinting,
            reverse: global.reverse,
        }
    }
}

/// `any_has` tells whether one of `keys` has `order`.
#[must_use]
pub fn any_has(keys: &[Key], order: Order) -> bool {
    keys.iter().any(|key| key.order == order)
}

/// The ordering options of a command, which a key without an option letter takes over.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Global {
    /// The orders that the options name.
    pub modes: ModeFlags,
    /// `-b`.
    pub ignore_leading_blanks: bool,
    /// `-d`.
    pub dictionary: bool,
    /// `-f`.
    pub ignore_case: bool,
    /// `-i`.
    pub ignore_nonprinting: bool,
    /// `-r`.
    pub reverse: bool,
}

/// `parse_key` parses one definition of `-k`, `F[.C][OPTS][,F[.C][OPTS]]`. The error is the
/// message of the reference. A definition with an option letter takes over no option of `global`.
pub fn parse_key(definition: &str, global: &Global) -> Result<Key, String> {
    let bytes = definition.as_bytes();
    let mut options = match bytes.iter().any(|byte| LETTERS.contains(byte)) {
        true => Global::default(),
        // The key takes over one order, also where the command names two.
        false => Global {
            modes: ModeFlags::from_order(global.modes.to_order()),
            ..*global
        },
    };
    let mut key = Key::whole_line(&options);
    let bad = |problem: &str| format!("{problem}: invalid field specification {}", quoted(bytes));
    let number = |input, place: &str| {
        let message = || format!("{place}: invalid count at start of {}", quoted(input));
        count(input).ok_or_else(message)
    };

    let (field, mut rest) = number(bytes, "invalid number at field start")?;
    if field == 0 {
        return Err(bad("field number is zero"));
    }
    key.from.field = field;
    if let Some(behind) = rest.strip_prefix(b".") {
        (key.from.char, rest) = number(behind, "invalid number after '.'")?;
        if key.from.char == 0 {
            return Err(bad("character offset is zero"));
        }
    }
    let blanks;
    (rest, blanks) = read_letters(rest, &mut options);
    key.from.ignore_blanks |= blanks;

    if let Some(behind) = rest.strip_prefix(b",") {
        let (field, behind) = number(behind, "invalid number after ','")?;
        if field == 0 {
            return Err(bad("field number is zero"));
        }
        let (char, behind) = match behind.strip_prefix(b".") {
            Some(behind) => number(behind, "invalid number after '.'")?,
            None => (0, behind),
        };
        let blanks;
        (rest, blanks) = read_letters(behind, &mut options);
        key.to = Some(KeyPosition {
            field,
            char,
            ignore_blanks: options.ignore_leading_blanks || blanks,
        });
    }
    if !rest.is_empty() {
        return Err(bad("stray character in field spec"));
    }
    match incompatible(&options) {
        Some(message) => Err(message),
        None => Ok(Key {
            from: key.from,
            to: key.to,
            ..Key::whole_line(&options)
        }),
    }
}

/// `parse_keys` parses the definitions of `-k` in order.
pub fn parse_keys(definitions: &[impl AsRef<str>], global: &Global) -> Result<Vec<Key>, String> {
    let keys = definitions.iter();
    keys.map(|definition| parse_key(definition.as_ref(), global))
        .collect()
}

/// `parse_separator` returns the byte that the value of `-t` names. The two characters `\0` name
/// the zero byte. The error is the message of the reference.
pub fn parse_separator(argument: &[u8]) -> Result<u8, String> {
    match argument {
        br"\0" => Ok(0),
        _ if std::str::from_utf8(argument).is_err() => Err(format!(
            "separator is not valid unicode: {}",
            quoted(argument)
        )),
        [byte] => Ok(*byte),
        _ => Err(format!(
            "separator must be exactly one character long: {}",
            quoted(argument)
        )),
    }
}

/// One position of the old form `+POS1 -POS2`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyPosition {
    /// The field, from zero.
    pub field: usize,
    /// The byte of the field, from zero.
    pub char: usize,
    /// The text behind the numbers, which the reference appends to the key definition.
    pub options: String,
}

impl LegacyPosition {
    /// `end_field` returns the field, from one, that ends the key in front of the position. Without
    /// a character, the key ends with the field in front, and the first field has no field in
    /// front.
    #[must_use]
    pub fn end_field(&self) -> usize {
        match self.char {
            0 => self.field.max(1),
            _ => self.field.saturating_add(1),
        }
    }
}

/// `legacy_position` reads `POS1` of `+POS1` or `POS2` of `-POS2`: a number, and a second number
/// behind a `.`. A number that does not fit a `usize` is `usize::MAX`.
fn legacy_position(position: &str) -> Option<LegacyPosition> {
    let (field, rest) = count(position.as_bytes())?;
    let (char, rest) = match rest.strip_prefix(b".") {
        Some(rest) => count(rest)?,
        None => (0, rest),
    };
    Some(LegacyPosition {
        field,
        char,
        options: position[position.len() - rest.len()..].to_string(),
    })
}

/// One pair of the old form that [`rewrite_legacy_arguments`] replaced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewrittenKey {
    /// The place of the written `-k` among the returned arguments.
    pub argument: usize,
    pub from: LegacyPosition,
    pub to: Option<LegacyPosition>,
}

/// `rewrite_legacy_arguments` returns `arguments` with one word `-kDEFINITION` in place of each
/// pair of the old form `+POS1 [-POS2]`, and the replaced pairs.
///
/// The reference reads the old form in front of the first `--`, unless `_POSIX2_VERSION` names a
/// version from 200112 to 200808. The end of a pair is the next word, where the word starts with
/// `-` and a digit.
#[must_use]
pub fn rewrite_legacy_arguments(arguments: Vec<OsString>) -> (Vec<OsString>, Vec<RewrittenKey>) {
    let version = std::env::var("_POSIX2_VERSION").ok();
    let version = version.and_then(|version| version.parse::<usize>().ok());
    if version.is_some_and(|version| (200_112..200_809).contains(&version)) {
        return (arguments, Vec::new());
    }
    let mut written = Vec::new();
    let mut keys = Vec::new();
    let mut rest = arguments.into_iter().peekable();
    while let Some(argument) = rest.next() {
        if argument == "--" {
            written.push(argument);
            written.extend(rest);
            break;
        }
        let text = argument.to_string_lossy();
        let Some(from) = text.strip_prefix('+').and_then(legacy_position) else {
            written.push(argument);
            continue;
        };
        let next = rest.peek().map(|next| next.to_string_lossy().into_owned());
        let end = next.as_deref().and_then(|next| next.strip_prefix('-'));
        let end = end.filter(|end| end.starts_with(|first: char| first.is_ascii_digit()));
        let to = match end.map(legacy_position) {
            None => None,
            Some(None) => {
                // The reference leaves both words of a pair with an unreadable end.
                written.push(argument);
                written.extend(rest.next());
                continue;
            }
            Some(to) => {
                rest.next();
                to
            }
        };
        let definition = key_definition(&from, to.as_ref());
        keys.push(RewrittenKey {
            argument: written.len(),
            from,
            to,
        });
        written.push(OsString::from(format!("-k{definition}")));
    }
    (written, keys)
}

/// `key_definition` returns the definition of `-k` for a pair of the old form.
fn key_definition(from: &LegacyPosition, to: Option<&LegacyPosition>) -> String {
    let start = match from.char {
        0 => String::new(),
        char => format!(".{}", char.saturating_add(1)),
    };
    let end = to.map_or_else(String::new, |to| {
        let char = match to.char {
            0 => String::new(),
            char => format!(".{char}"),
        };
        format!(",{}{char}{}", to.end_field(), to.options)
    });
    let field = from.field.saturating_add(1);
    format!("{field}{start}{}{end}", from.options)
}

/// The orders that the options of a command line or the letters of a key name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModeFlags {
    /// `-n`.
    pub numeric: bool,
    /// `-g`.
    pub general_numeric: bool,
    /// `-h`.
    pub human_numeric: bool,
    /// `-M`.
    pub month: bool,
    /// `-V`.
    pub version: bool,
    /// `-R`.
    pub random: bool,
}

impl ModeFlags {
    /// `from_order` returns the flag of `order`.
    #[must_use]
    pub fn from_order(order: Order) -> Self {
        ModeFlags {
            numeric: order == Order::Numeric,
            general_numeric: order == Order::GeneralNumeric,
            human_numeric: order == Order::HumanNumeric,
            month: order == Order::Month,
            version: order == Order::Version,
            random: order == Order::Random,
        }
    }

    /// `to_order` returns the order of the first set flag, in the order of the reference.
    #[must_use]
    pub fn to_order(self) -> Order {
        let orders = [
            (self.numeric, Order::Numeric),
            (self.general_numeric, Order::GeneralNumeric),
            (self.human_numeric, Order::HumanNumeric),
            (self.month, Order::Month),
            (self.random, Order::Random),
            (self.version, Order::Version),
        ];
        let first = orders.iter().find(|(set, _)| *set);
        first.map_or(Order::Bytes, |(_, order)| *order)
    }

    /// `is_random` tells whether the order is the order of `-R`. An order that the reference reads
    /// in front of `-R` can stand beside `-R` in a command with a key.
    #[must_use]
    pub fn is_random(self) -> bool {
        self.to_order() == Order::Random
    }
}

/// `incompatible` returns the message of the reference for options of one order that exclude each
/// other: two of `-n`, `-g`, `-h` and `-M`, or one of the four beside `-V`, `-R`, `-d` or `-i`.
#[must_use]
pub fn incompatible(options: &Global) -> Option<String> {
    let modes = options.modes;
    let numbers = [
        modes.numeric,
        modes.general_numeric,
        modes.human_numeric,
        modes.month,
    ];
    let numbers = numbers.iter().filter(|&&set| set).count();
    let filters = options.dictionary || options.ignore_nonprinting;
    if numbers == 0 || numbers == 1 && !(filters || modes.version || modes.random) {
        return None;
    }
    let letters = [
        (options.dictionary, 'd'),
        (options.ignore_case, 'f'),
        (modes.general_numeric, 'g'),
        (modes.human_numeric, 'h'),
        (!options.dictionary && options.ignore_nonprinting, 'i'),
        (modes.month, 'M'),
        (modes.numeric, 'n'),
        (modes.random, 'R'),
        (modes.version, 'V'),
    ];
    let named = letters.iter().filter(|(set, _)| *set);
    let named: String = named.map(|(_, letter)| letter).collect();
    Some(format!("options '-{named}' are incompatible"))
}

/// `read_letters` reads the option letters at the front of `input` into `options`, and returns the
/// rest and whether a `b` stands among the letters. A `b` counts for one end of a key only.
fn read_letters<'a>(input: &'a [u8], options: &mut Global) -> (&'a [u8], bool) {
    let mut blanks = false;
    let letters = input.iter().take_while(|byte| LETTERS.contains(byte));
    let count = letters.clone().count();
    for &letter in letters {
        match letter {
            b'b' => blanks = true,
            b'd' => (options.dictionary, options.ignore_nonprinting) = (true, false),
            b'f' => options.ignore_case = true,
            b'g' => options.modes.general_numeric = true,
            b'h' => options.modes.human_numeric = true,
            b'i' => options.ignore_nonprinting |= !options.dictionary,
            b'M' => options.modes.month = true,
            b'n' => options.modes.numeric = true,
            b'R' => options.modes.random = true,
            b'r' => options.reverse = true,
            b'V' => options.modes.version = true,
            _ => unreachable!("a byte of LETTERS"),
        }
    }
    (&input[count..], blanks)
}

/// `count` reads the number at the front of `input`, and returns the number and the rest. A
/// number that does not fit a `usize` is `usize::MAX`.
fn count(input: &[u8]) -> Option<(usize, &[u8])> {
    let digits = input
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let (digits, rest) = input.split_at(digits);
    let value = digits.iter().fold(0usize, |value, &digit| {
        value
            .saturating_mul(10)
            .saturating_add(usize::from(digit - b'0'))
    });
    (!digits.is_empty()).then_some((value, rest))
}

/// The place of one position of a key in a line.
enum Resolved {
    /// The index of the byte of the position.
    Start(usize),
    /// The index behind the field, for the character zero.
    End(usize),
    /// The position stands in front of the line.
    TooLow,
    /// The position stands behind the line.
    TooHigh,
}

/// `resolve` returns the place of `position` in the line of `fields`.
fn resolve(fields: &mut Fields<'_>, position: &KeyPosition) -> Resolved {
    if position.char == 0 {
        return match fields.range(position.field) {
            None => Resolved::TooHigh,
            Some(Range { end: 0, .. }) => Resolved::TooLow,
            Some(Range { end, .. }) => Resolved::End(end),
        };
    }
    let Some(mut index) = fields.start(position.field) else {
        return Resolved::TooHigh;
    };
    let line = fields.line;
    if position.ignore_blanks {
        index = line.len() - trim_blanks(&line[index..]).len();
    }
    index += (position.char - 1).min(line.len() - index);
    match index >= line.len() {
        true => Resolved::TooHigh,
        false => Resolved::Start(index),
    }
}

/// The walk over the fields of one line, from the front and without an allocation. Keys in the
/// order of the fields read the line once. A smaller field starts the walk again.
pub struct Fields<'a> {
    line: &'a [u8],
    separator: Option<u8>,
    /// The number of the field `start..end`, or zero in front of the first field.
    walked: usize,
    start: usize,
    end: usize,
    /// The place where the search for the next field starts.
    scan: usize,
    /// Whether the line can have one more field.
    more: bool,
}

/// `find` returns the place of the first byte of `text` that `test` accepts. `may` accepts at least
/// the bytes of `test`, by one compare. In a long text without the byte in front, the walk asks
/// `may` for 32 bytes at once, so the compiler builds vector instructions.
#[inline]
fn find(text: &[u8], may: impl Fn(u8) -> bool, test: impl Fn(u8) -> bool) -> Option<usize> {
    const LONG: usize = 64;
    let mut walked = 0;
    if text.len() >= LONG {
        let (front, behind) = text.split_at(LONG / 4);
        if let Some(place) = front.iter().position(|&byte| test(byte)) {
            return Some(place);
        }
        let apart = |bytes: &&[u8; 32]| !bytes.iter().fold(false, |found, &byte| found | may(byte));
        walked = front.len() + 32 * behind.as_chunks().0.iter().take_while(apart).count();
    }
    let place = text[walked..].iter().position(|&byte| test(byte));
    place.map(|place| walked + place)
}

impl<'a> Fields<'a> {
    /// `new` returns the walk in front of the first field of `line`. `separator` is the byte of
    /// `-t`, or None for fields that start at a blank. The empty line has one empty field
    /// without a separator, and no field with a separator.
    #[must_use]
    pub fn new(line: &'a [u8], separator: Option<u8>) -> Self {
        Self {
            line,
            separator,
            walked: 0,
            start: 0,
            end: 0,
            scan: 0,
            more: separator.is_none() || !line.is_empty(),
        }
    }

    /// `range` returns the bytes of the field `number`, from one, or None for a line with fewer
    /// fields.
    fn range(&mut self, number: usize) -> Option<Range<usize>> {
        if number == 0 {
            return None;
        }
        if number < self.walked {
            *self = Fields::new(self.line, self.separator);
        }
        while self.walked < number {
            if !self.more || !self.step() {
                return None;
            }
        }
        Some(self.start..self.end)
    }

    /// `start` returns the start of the field `number`, from one, or None for a line with fewer
    /// fields. The call walks to the end of the field in front and no further.
    fn start(&mut self, number: usize) -> Option<usize> {
        if number <= self.walked {
            return self.range(number).map(|field| field.start);
        }
        if number > 1 {
            self.range(number - 1)?;
        }
        // No field stands behind a separator at the end of the line.
        let stands = self.more && (self.separator.is_none() || self.scan < self.line.len());
        stands.then_some(self.scan)
    }

    /// `step` walks to the next field, and tells whether the line has the field.
    fn step(&mut self) -> bool {
        let start = self.scan;
        let rest = &self.line[start..];
        let end = match self.separator {
            Some(separator) => match find(rest, |byte| byte == separator, |byte| byte == separator)
            {
                Some(offset) => {
                    self.scan = start + offset + 1;
                    start + offset
                }
                None => {
                    self.more = false;
                    // No field stands behind a separator at the end of the line.
                    if rest.is_empty() {
                        return false;
                    }
                    self.line.len()
                }
            },
            None => {
                // The blanks in front belong to the field, which ends at the next blank.
                let text = trim_blanks(rest);
                let length = find(text, |byte| byte <= b' ', |byte| byte.is_ascii_whitespace());
                let end = self.line.len() - text.len() + length.unwrap_or(text.len());
                self.more = end < self.line.len();
                self.scan = end;
                end
            }
        };
        self.walked += 1;
        (self.start, self.end) = (start, end);
        true
    }
}
