//! The order of one run of lines.
//!
//! [`RunOrder::of`] builds the order once, from the options of a command line. The order answers
//! each step of a sort, a merge and a check: the first line out of order, the ordered write of a
//! text, the compare and the key of a merge, and the sort of one run.
//!
//! Every order but the byte order of the whole line builds a key for each line, once. For most
//! orders, a sort of byte strings orders the keys. The bytes of a key do not hold three orders:
//! `-V`, `-R` beside a filter of `-d`, `-f` or `-i`, and `-n` with the weight of the whole line.
//! Such an order is not transitive, so the place of a line depends on the pairs that a sort asks. A
//! run of such an order compares the parts of two keys, and asks the pairs that the sort of the
//! reference asks.
//!
//! A run of `-R` has no last resort, so two different lines can have one key. The unstable sort of
//! the reference moves such lines, so a run with two such lines asks the pairs of that sort too.
//!
//! For `-k` and `-b`, the reference compares two texts with the collation, and the answers for a
//! few texts depend on the pair. A run with such a text asks the pairs of the reference too. For
//! whole lines, the reference compares sort keys, so a check compares the keys of such a text.

use std::cmp::Ordering;
use std::fs::File;
use std::io::{self, Read, Write};
use std::iter;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};

use crate::extsort::{ByPairs, Format, HandBack, Key as KeyOf, Merging, Print};
use crate::strsort::different::{Counted, Different};
use crate::strsort::lines::{self, Disorder, line_parts};
use crate::strsort::{
    bytes, file, ordered_by_merging, ordered_by_partitioning, partition::keeps_ordered,
    sorted_positions,
};
use sortnet_mlir::Order;

use crate::textorder::collate::Collator;
use crate::textorder::fields::{Choice, Fields, Global, Key, Run};
use crate::textorder::number::{self, whole_line_weight};
use crate::textorder::random::{self, Mark};
use crate::textorder::version::{self, Difference, Ending, compare_version};
use crate::textorder::{Compare, Options, TEXT_END, append_key, append_whole_line, compare_texts};

/// A text sorts only the unordered end where the end is at most one part in `SHORT_END` of the
/// text.
const SHORT_END: usize = 64;

/// The count of lines that a search for two neighbors reads in front of the start of the threads.
const FIRST_LINES: usize = 64;

/// The bytes that a walk over neighbors reads in front of the start of the threads.
const FIRST_BYTES: usize = 1 << 12;

/// The weight of a line that the reference does not weigh. No weighed line has the weight.
const UNWEIGHED: f64 = f64::NAN;

/// The fewest lines for each different line of a sort that takes more time for a line than a look
/// into a table of the lines: a sort of `-V`, and a sort with a key for each line on one thread.
const REPEATS: usize = 4;

/// The fewest lines for each different line of another sort that sorts the different lines alone. The
/// table of the different lines then stays in the cache, and each thread can hold a table.
const REPEATS_OF_LINES: usize = 64;

/// The fewest lines of a sort that looks for repeats. A sort of fewer lines takes about as much time
/// as the look.
const LINES_WITH_REPEATS: usize = 1 << 14;

/// The mean bytes of the lines of a text that sorts by the start of each key first.
const LONG_LINES: usize = 256;

/// The bytes of the start of a key of a long line, shortest first. A sort takes the first length for
/// which most lines of a sample differ.
const STARTS: [usize; 2] = [48, 256];

/// The lines of a sample of a text.
const SAMPLED_LINES: usize = 64;

/// The bytes of the length in front of the bytes of one key of a list.
const LENGTH: usize = size_of::<usize>();

/// One key of `-k`, or the whole line as one key.
#[derive(Clone)]
struct Part {
    key: Key,
    /// The options of the key, or None for `-V`.
    options: Option<Options>,
}

impl Part {
    /// `has_groups` tells whether the key is `-R` beside a filter.
    fn has_groups(&self) -> bool {
        self.options.as_ref().is_some_and(Options::compares_groups)
    }

    /// `collation` returns the collation, for a key that reads the collation.
    fn collation(&self) -> Option<&Collator> {
        self.options.as_ref()?.collation()
    }

    /// `append` appends the key bytes of `text`, a selection of the key, to `key`. The answer is
    /// the file ending, for a key of `-V`.
    #[inline]
    fn append(&self, text: &[u8], key: &mut Vec<u8>) -> Option<Ending> {
        if let Some(options) = &self.options {
            append_key(options, text, key);
            return None;
        }
        let start = key.len();
        let ending = version::append_key(text, key);
        if self.key.reverse {
            number::invert(&mut key[start..]);
        }
        Some(ending)
    }

    /// `reads_text` tells whether a compare reads the text of the key and not the key bytes: for a
    /// key without an order of the bytes, and where two texts answer sooner than two keys. A check
    /// compares each line only once, so a check builds the key of a number and of a month alone.
    #[inline]
    fn reads_text(&self, checks: bool) -> bool {
        let Some(options) = &self.options else {
            return true;
        };
        let bytes = options.compare == Compare::Bytes;
        checks && bytes || options.compares_groups() || options.collation().is_some()
    }

    /// `compare_keys` returns the order of the key bytes of two selections of the key.
    fn compare_keys(&self, one: &[u8], two: &[u8]) -> Ordering {
        let key = |text: &[u8]| {
            let mut key = Vec::new();
            self.append(text, &mut key);
            key
        };
        key(one).cmp(&key(two))
    }

    /// `compare_texts` returns the order of two selections of the key.
    #[inline]
    fn compare_texts(&self, one: &[u8], two: &[u8]) -> Ordering {
        let found = match &self.options {
            None => compare_version(one, two),
            Some(options) if options.compares_groups() => random::compare(options, one, two),
            Some(options) => compare_texts(options, one, two),
        };
        self.turned(found)
    }

    /// `turned` returns `found`, the order of two selections of the key, in the direction of the
    /// key.
    #[inline]
    fn turned(&self, found: Ordering) -> Ordering {
        match self.key.reverse {
            true => found.reverse(),
            false => found,
        }
    }

    /// `append_listed` appends what [`Part::compare_listed`] reads of `text`, a selection of the
    /// key.
    fn append_listed(&self, text: &[u8], key: &mut Vec<u8>) {
        match &self.options {
            Some(options) if self.has_groups() => {
                key.extend(Mark::of(options, text).to_bytes());
                key.extend(text);
            }
            _ if self.reads_text(false) => key.extend(text),
            _ => {
                self.append(text, key);
            }
        }
    }

    /// `compare_listed` returns the order of what [`Part::append_listed`] writes of two texts.
    fn compare_listed(&self, one: &[u8], two: &[u8]) -> Ordering {
        if !self.reads_text(false) {
            return one.cmp(two);
        }
        if !self.has_groups() {
            return self.compare_texts(one, two);
        }
        let ((mark, one), (other, two)) = (Mark::of_bytes(one), Mark::of_bytes(two));
        match mark.apart(other) {
            Some(found) => self.turned(found),
            None => self.compare_texts(one, two),
        }
    }
}

/// Where the first key of `-V` of a line stands.
#[derive(Clone, Default)]
struct Version {
    /// The bytes of the text in front of the file ending, in the line.
    front: Range<usize>,
    /// The runs of the file ending, in the key of the line.
    ending: Range<usize>,
}

/// A group of lines: the keys are equal up to the file ending of the first key of `-V`.
struct Group {
    /// The group in the order of the keys.
    places: Range<usize>,
    /// Whether the line in front of `places` belongs to the group too.
    joined: bool,
    difference: Difference,
}

/// A line, the key of the line, and the first key of `-V`.
type Keyed<'a> = (&'a [u8], &'a [u8], &'a Version);

/// What a check reads of one line.
#[derive(Default)]
struct Reading {
    weight: f64,
    /// The place of the text of each key in the line, or of the key bytes in `keys`.
    places: Vec<Range<usize>>,
    keys: Vec<u8>,
}

/// The sort of the reference, which asks pairs of lines.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// The pairs of the unstable sort of the reference, which sorts without `-s` and `-u`.
    Partitioning,
    /// The pairs of the stable sort of the reference, which sorts with `-s` or `-u`.
    Merging,
}

/// Whether the weight of the whole line of `-n` answers a pair in front of the keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Weights {
    None,
    /// The weights turn with the whole compare.
    Kept,
    /// The weights follow the `-r` of the command, and the whole compare does not turn.
    Turned,
}

/// The order of one run of lines.
///
/// ```
/// use snelsort::textorder::RunOrder;
/// use snelsort::textorder::fields::{Choice, Global, Run, parse_keys};
///
/// let keys = parse_keys(&["2"], &Global::default()).expect("a key of the second field");
/// let choice = Choice {
///     keys,
///     ..Choice::default()
/// };
/// let order = RunOrder::of(&Run::default(), &choice, b'\n');
/// let mut text = Vec::new();
/// order.write_ordered(&mut text, b"1 c\n2 a\n3 b\n", 1).unwrap();
/// assert_eq!(text, b"2 a\n3 b\n1 c\n");
/// ```
#[derive(Clone)]
pub struct RunOrder {
    /// The byte that ends a line, and `-u`.
    format: Format,
    /// The keys, the first key first. The byte order of the whole line has no key.
    parts: Vec<Part>,
    /// Whether the byte order of the keys is the order, the weights aside.
    keys_hold: bool,
    /// The byte of `-t`.
    separator: Option<u8>,
    /// The last resort: how the bytes of the whole line order two lines with equal keys. The
    /// reference puts the descending bytes behind the key of a collation.
    tie: Option<Order>,
    /// The direction of the whole compare. Each key of `-k` holds the direction of the key, so a
    /// list of `-k` ascends.
    order: Order,
    weights: Weights,
    walk: Walk,
    /// Whether every sort asks the pairs of the reference, and no order of the keys answers.
    asks_pairs: bool,
    /// Whether a merge compares the keys one after the other, by what [`Part::reads_text`] names. A
    /// collation answers two texts sooner than the collation builds two sort keys.
    by_texts: bool,
}

// A merge builds keys on several threads.
const _: () = {
    const fn shares<T: Send + Sync>() {}
    shares::<RunOrder>();
};

impl RunOrder {
    /// `of` returns the order that `choice` names, for lines that end with `terminator`.
    #[must_use]
    pub fn of(run: &Run, choice: &Choice, terminator: u8) -> RunOrder {
        let (global, modes) = (choice.global, choice.global.modes);
        let last_resort = choice.has_last_resort();
        let direction = match global.reverse {
            true => Order::Descending,
            false => Order::Ascending,
        };
        let mut order = RunOrder {
            format: Format {
                terminator,
                unique: choice.unique,
            },
            parts: Vec::new(),
            keys_hold: true,
            separator: None,
            tie: Some(Order::Ascending),
            order: Order::Ascending,
            weights: Weights::None,
            walk: match choice.stable || choice.unique {
                true => Walk::Merging,
                false => Walk::Partitioning,
            },
            asks_pairs: false,
            by_texts: false,
        };
        let listed = !choice.keys.is_empty() && !spans_the_whole_line(choice);
        let part = |key: &Key| Part {
            key: *key,
            options: key.options(run),
        };
        // The whole line as the one key of a list. Without a last resort, `-r` turns the key.
        let whole_line_part = |tied: bool| {
            let key = Key::whole_line(&global);
            let reverse = global.reverse && !tied;
            let mut part = part(&Key { reverse, ..key });
            if let Some(options) = &mut part.options {
                options.ignore_leading_blanks = global.ignore_leading_blanks;
            }
            part
        };
        if listed {
            order.parts = choice.keys.iter().map(part).collect();
            order.separator = choice.separator;
            // `-r` of the command turns only the last resort of a list of `-k`.
            order.tie = last_resort.then_some(direction);
        } else {
            let tied = whole_line_part(true);
            let options = tied.options.as_ref();
            if options.is_none_or(Options::needs_key) {
                order.tie = match options {
                    Some(options) => options.whole_line(last_resort),
                    None => last_resort.then_some(Order::Ascending),
                };
                // With a last resort, `-r` turns the whole compare. Without, `-r` turns the key.
                order.parts = match order.tie {
                    Some(_) => vec![tied],
                    None => vec![whole_line_part(false)],
                };
            }
            if order.tie.is_some() {
                order.order = direction;
            }
        }
        let holds = |part: &Part| part.options.is_some() && !part.has_groups();
        order.keys_hold = order.parts.iter().all(holds);
        // The number of a whole line answers what the weight answers, where the decimal point is
        // a `.`.
        let point = run.locale.numbers.decimal_point;
        if modes.numeric && (listed || point != b'.') {
            order.weights = match global.reverse && order.order == Order::Ascending {
                true => Weights::Turned,
                false => Weights::Kept,
            };
        }
        // The reference builds sort keys for a whole line without `-b`, and compares other texts.
        let texts = listed || global.ignore_leading_blanks;
        let answers = |part: &Part| part.reads_text(false) && (texts || part.collation().is_none());
        order.by_texts = order.parts.iter().any(answers);
        order
    }

    /// `for_pairs` returns the order for the lines of `parts` where a line depends on the pairs, as
    /// [`Collator::depends_on_pairs`] tells, and None for other lines. The order asks the pairs of
    /// the reference. Each of `parts` holds whole lines, and has one thread.
    fn for_pairs(&self, parts: &[&[&[u8]]]) -> Option<RunOrder> {
        let collator = self.compared_by().filter(|_| !self.asks_pairs)?;
        let depends = |part: &&[&[u8]]| part.iter().any(|lines| collator.depends_on_pairs(lines));
        let found = lines::map_parts(parts, depends).contains(&true);
        found.then(|| RunOrder {
            keys_hold: false,
            asks_pairs: true,
            ..self.clone()
        })
    }

    /// `compared_by` returns the collation by which the reference compares two texts, for `-k` and
    /// `-b`. For whole lines, the reference compares sort keys.
    fn compared_by(&self) -> Option<&Collator> {
        let collation = self.parts.iter().find_map(Part::collation);
        collation.filter(|_| self.by_texts)
    }

    /// `merging` returns the order for a merge and for a sort through runs, on at most `threads`
    /// threads. `print` writes one line of the merge.
    ///
    /// A merge in the byte order of the whole line compares the lines. Every other merge compares
    /// the keys of the lines.
    pub fn merging<'a>(
        &'a self,
        print: Print<'a>,
        threads: usize,
    ) -> Merging<'a, impl Fn(&[u8], &[u8]) -> Ordering + Sync + 'a> {
        let key: KeyOf = match self.parts.is_empty() {
            true => None,
            false => {
                let order = self.clone();
                Some(Arc::new(move |line, key| order.append(line, key)))
            }
        };
        Merging {
            format: self.format,
            compare: self.compare(),
            key,
            print,
            by_pairs: self.by_pairs(),
            threads,
        }
    }

    /// `follows_the_cut` tells whether the output of a sort can depend on the places where the
    /// reference cuts the input into buffers, which holds for an order that is not transitive for
    /// all lines.
    #[must_use]
    pub fn follows_the_cut(&self) -> bool {
        !self.has_one_output() || self.compared_by().is_some()
    }

    /// `hand_back` returns the longest input that a sort through runs hands back for a sort in
    /// memory.
    #[must_use]
    pub fn hand_back(&self) -> HandBack {
        match self.has_one_output() {
            true => HandBack::TwoBuffers,
            false => HandBack::OneBuffer,
        }
    }

    /// `by_pairs` returns the lines whose place depends on the pairs that a merge compares.
    fn by_pairs(&self) -> ByPairs {
        match self.compared_by() {
            _ if !self.orders_bytes() => ByPairs::EveryLine,
            None => ByPairs::NoLine,
            Some(collator) => {
                let collator = collator.clone();
                ByPairs::Named(Arc::new(move |text| collator.depends_on_pairs(text)))
            }
        }
    }

    /// `append` appends the key of `line` to `key`: what [`RunOrder::compare`] reads of a line.
    fn append(&self, line: &[u8], key: &mut Vec<u8>) {
        if self.weights != Weights::None {
            key.extend(weight_of(line).to_ne_bytes());
        }
        match self.by_texts {
            true => self.append_listed(line, key),
            false => self.append_bytes(line, key),
        }
    }

    /// `append_bytes` appends the key bytes of each key and the last resort. The order of the bytes
    /// is the order of two lines where the keys hold the order, the weights aside.
    #[inline]
    fn append_bytes(&self, line: &[u8], key: &mut Vec<u8>) {
        self.append_grouped(line, key);
    }

    /// `append_grouped` appends the key of [`RunOrder::append_bytes`], and returns the first key of
    /// `-V`. The lines of one [`Group`] share the start of the key up to the ending.
    #[inline]
    fn append_grouped(&self, line: &[u8], key: &mut Vec<u8>) -> Option<Version> {
        let (start, mut version) = (key.len(), None);
        let mut fields = Fields::new(line, self.separator);
        for part in &self.parts {
            let place = part.key.selection_range_of(&mut fields);
            let ending = part.append(&line[place.clone()], key);
            if let (Some(ending), None) = (ending, &version) {
                version = Some(Version {
                    front: place.start..place.start + ending.in_text,
                    ending: ending.in_key - start..key.len() - start,
                });
            }
        }
        // No key starts another key, so the bytes behind a key order only lines with equal keys.
        if let Some(tie) = self.tie {
            append_whole_line(line, tie, key);
        }
        version
    }

    /// `append_listed` appends what a merge reads of `line` for each key, with the length in front,
    /// and the last resort.
    fn append_listed(&self, line: &[u8], key: &mut Vec<u8>) {
        let mut fields = Fields::new(line, self.separator);
        self.append_texts(&self.parts, line, &mut fields, key);
    }

    /// `append_texts` appends what [`RunOrder::append_listed`] names for the keys `parts`. `fields`
    /// holds the fields of `line`.
    fn append_texts(&self, parts: &[Part], line: &[u8], fields: &mut Fields, key: &mut Vec<u8>) {
        for part in parts {
            let start = key.len() + LENGTH;
            key.extend([0; LENGTH]);
            part.append_listed(part.key.selection_of(fields), key);
            let length = key.len() - start;
            key[start - LENGTH..start].copy_from_slice(&length.to_ne_bytes());
        }
        if let Some(tie) = self.tie {
            append_whole_line(line, tie, key);
        }
    }

    /// `first_disorder` returns the first line of `reader` that does not follow the line in front.
    /// With `-u`, a line that is equal to the line in front does not follow.
    ///
    /// # Errors
    ///
    /// A failed read of `reader`.
    pub fn first_disorder(&self, reader: impl Read) -> io::Result<Option<Disorder>> {
        let find = |text: &[u8]| self.first_out_of_order(text);
        lines::first_disorder(reader, self.format.terminator, find)
    }

    /// `first_disorder_of_file` answers [`RunOrder::first_disorder`] for the bytes `place` of
    /// `file`, on at most `threads` threads.
    ///
    /// # Errors
    ///
    /// A failed read of `file`.
    pub fn first_disorder_of_file(
        &self,
        file: &File,
        place: &Range<u64>,
        threads: usize,
    ) -> io::Result<Option<Disorder>> {
        let find = |text: &[u8]| self.first_out_of_order(text);
        file::first_disorder(file, place, self.format.terminator, threads, find)
    }

    /// `first_out_of_order` returns the place in `text` of the first line that does not follow the
    /// line in front.
    fn first_out_of_order(&self, text: &[u8]) -> Option<usize> {
        let mut compare = self.compare_neighbors();
        let Format { terminator, unique } = self.format;
        lines::adjacent_disorder(text, terminator, |before, line| {
            match compare(before, line) {
                Ordering::Less => false,
                Ordering::Equal => unique,
                Ordering::Greater => true,
            }
        })
    }

    /// `write_ordered` writes the lines of `text` to `sink` in the order, on at most `threads`
    /// threads. Each line of `text` ends with the terminator, also the last line. An ordered text
    /// is written as the text stands. A text with a short unordered end sorts only the end. An
    /// order that is not transitive sorts every text.
    ///
    /// # Errors
    ///
    /// A failed write to `sink`.
    pub fn write_ordered(
        &self,
        sink: &mut dyn Write,
        text: &[u8],
        threads: usize,
    ) -> io::Result<()> {
        let pieces = lines::parts(text, self.format.terminator, threads);
        if let Some(order) = self.for_pairs(&pieces.chunks(1).collect::<Vec<_>>()) {
            return order.write_ordered(sink, text, threads);
        }
        let (place, repeats) = self.disorder_of(text, threads);
        let Some(place) = place else {
            let stands = match repeats.is_empty() {
                true => self.orders_bytes() || self.keeps_ordered(text, threads),
                false => self.neighbors_find_repeats(text, threads),
            };
            return match stands {
                true => lines::write_without(sink, text, &repeats),
                false => self.write_sorted(sink, text, threads),
            };
        };
        let end = &text[place..];
        let short = end.len() <= text.len() / SHORT_END && repeats.is_empty();
        if short && self.has_one_output() {
            return self.write_short_end(sink, text, end, threads);
        }
        if let Some(repeats) = self.reversed_repeats(text, threads) {
            return lines::write_reversed(sink, text, &repeats, self.format.terminator);
        }
        self.write_sorted(sink, text, threads)
    }

    /// `reversed_repeats` returns the lines that `-u` leaves out of a `text` that stands in the
    /// reverse order, and None for another text. A few lines answer for most texts.
    fn reversed_repeats(&self, text: &[u8], threads: usize) -> Option<Vec<Range<usize>>> {
        if !self.orders_bytes() || !self.sample_falls(text) {
            return None;
        }
        let (place, repeats) = self.walk_neighbors(text, threads, false);
        place.is_none().then_some(repeats)
    }

    /// `sample_falls` tells whether the first two lines of `text` and a few lines behind stand in the
    /// reverse order.
    fn sample_falls(&self, text: &[u8]) -> bool {
        const SPOTS: usize = 16;
        let terminator = self.format.terminator;
        let next = |from: usize| {
            let start = from + memchr::memchr(terminator, &text[from..])? + 1;
            lines::first_line(&text[start..], terminator)
        };
        let spots = (0..SPOTS).map_while(|spot| next(spot * text.len() / SPOTS));
        let mut compare = self.compare_neighbors();
        let mut before = lines::first_line(text, terminator);
        for line in spots {
            if before.is_some_and(|before| compare(before, line) == Ordering::Less) {
                return false;
            }
            before = Some(line);
        }
        true
    }

    /// `keeps_ordered` tells whether the sort of the reference leaves `text` as the text stands,
    /// where each line follows the line in front. Under an order that is not transitive, the sort
    /// can also move the lines of such a text.
    fn keeps_ordered(&self, text: &[u8], threads: usize) -> bool {
        if self.walk == Walk::Merging {
            return true;
        }
        let all = lines::split(text, self.format.terminator, threads);
        let compare = |one: usize, two: usize| self.compare_neighbors()(all[one], all[two]);
        keeps_ordered(all.len(), |one, two| compare(one, two) == Ordering::Less)
    }

    /// `neighbors_find_repeats` tells whether each line of the ordered `text` that `-u` leaves out
    /// is equal to the line in front. `-u` compares a line with the last line that stays, which can
    /// stand further in front. The two answers agree under a transitive order: one of the key
    /// bytes, where every line has a weight or no line has one.
    fn neighbors_find_repeats(&self, text: &[u8], threads: usize) -> bool {
        if self.weights == Weights::None || !self.keys_hold {
            return self.keys_hold;
        }
        let weights = kept_weights(
            &lines::split(text, self.format.terminator, threads),
            threads,
        );
        let mut weighed = weights.iter().map(|weight| !weight.is_nan());
        weighed
            .next()
            .is_none_or(|first| weighed.all(|other| other == first))
    }

    /// `write_sorted` writes the lines of `text` to `sink` by a sort of all lines.
    fn write_sorted(&self, sink: &mut dyn Write, text: &[u8], threads: usize) -> io::Result<()> {
        let Format { terminator, unique } = self.format;
        let all = lines::split(text, terminator, threads);
        let positions = self.positions(&all, unique, threads);
        lines::write_ordered(sink, &all, &positions, terminator, threads)
    }

    /// `compare` returns the compare of a merge: of two keys of [`RunOrder::append`], or of two
    /// lines for the byte order of the whole line.
    fn compare(&self) -> impl Fn(&[u8], &[u8]) -> Ordering + Sync + '_ {
        let bytes_answer = !self.by_texts && self.weights == Weights::None;
        move |left, right| match bytes_answer {
            true => self.turn(bytes(left, right)),
            false => self.turn(self.found(left, right)),
        }
    }

    /// `run_sort` returns the sort of one run of an external sort: the places of the lines in the
    /// order, for the lines and the count of threads. Equal lines stay, because the merge of the
    /// runs drops such lines.
    pub fn run_sort(&self) -> impl Fn(&[&[u8]], usize) -> Vec<u64> + Sync + '_ {
        |lines, threads| {
            let parts = line_parts(lines.len(), threads);
            let parts: Vec<_> = parts.into_iter().map(|part| &lines[part]).collect();
            let order = self.for_pairs(&parts);
            let order = order.as_ref().unwrap_or(self);
            order.positions(lines, false, threads)
        }
    }

    /// `orders_bytes` tells whether the byte order of the lines or of the keys is the order.
    fn orders_bytes(&self) -> bool {
        self.keys_hold && self.weights == Weights::None
    }

    /// `moves_ties` tells whether the sort can move two different lines with one key. The unstable
    /// sort of the reference moves such lines, and only an order of `-R` has no last resort then.
    fn moves_ties(&self) -> bool {
        self.walk == Walk::Partitioning && self.tie.is_none()
    }

    /// `has_one_output` tells whether every sort by the order writes one output.
    fn has_one_output(&self) -> bool {
        self.orders_bytes() && !self.moves_ties()
    }

    /// `read` puts what a check reads of `line` into `reading`.
    #[inline]
    fn read(&self, line: &[u8], reading: &mut Reading) {
        let Reading {
            weight,
            places,
            keys,
        } = reading;
        if self.weights != Weights::None {
            *weight = weight_of(line);
        }
        places.clear();
        keys.clear();
        let mut fields = Fields::new(line, self.separator);
        for part in &self.parts {
            let mut place = part.key.selection_range_of(&mut fields);
            if !part.reads_text(true) {
                let start = keys.len();
                part.append(&line[place], keys);
                place = start..keys.len();
            }
            places.push(place);
        }
    }

    /// `compare_neighbors` returns the compare of two neighbors of a text, which reads each line
    /// once and copies no text. Two lines without a common neighbor need a compare of their own.
    fn compare_neighbors(&self) -> impl FnMut(&[u8], &[u8]) -> Ordering + '_ {
        let (mut last, mut next) = (Reading::default(), Reading::default());
        let mut started = false;
        move |before, line| {
            if self.parts.is_empty() {
                return self.turn(before.cmp(line));
            }
            // The reading of a line is the reading of an equal line.
            if before == line {
                return Ordering::Equal;
            }
            if !started {
                self.read(before, &mut last);
                started = true;
            }
            self.read(line, &mut next);
            let found = self.compare_read((before, &last), (line, &next));
            std::mem::swap(&mut last, &mut next);
            self.turn(found)
        }
    }

    /// `compare_read` returns the order of two lines in front of the turn of [`RunOrder::turn`].
    #[inline]
    fn compare_read(&self, (one, a): (&[u8], &Reading), (two, b): (&[u8], &Reading)) -> Ordering {
        if self.weights != Weights::None
            && let Some(found) = self.by_weights(a.weight, b.weight)
        {
            return found;
        }
        for (part, (place, other)) in self.parts.iter().zip(a.places.iter().zip(&b.places)) {
            let (place, other) = (place.clone(), other.clone());
            let found = match part.reads_text(true) {
                true => self.compare_selected(part, &one[place], &two[other]),
                false => a.keys[place].cmp(&b.keys[other]),
            };
            if found != Ordering::Equal {
                return found;
            }
        }
        match self.tie {
            None => Ordering::Equal,
            Some(Order::Ascending) => one.cmp(two),
            Some(Order::Descending) => two.cmp(one),
        }
    }

    /// `compare_selected` returns the order of two selections of the key `part`. The reference
    /// compares two texts for `-k` and `-b`, and the sort keys of two whole lines.
    #[inline]
    fn compare_selected(&self, part: &Part, one: &[u8], two: &[u8]) -> Ordering {
        let collator = part.collation().filter(|_| !self.by_texts);
        match collator.is_some_and(|collator| collator.needs_keys(one, two)) {
            true => part.compare_keys(one, two),
            false => part.compare_texts(one, two),
        }
    }

    /// `disorder_of` returns the place in `text` of the first line that comes in front of the line
    /// before, and for `-u` the ranges of the lines up to the place that are equal to the line
    /// before, each with the terminator. The bytes behind the last terminator are no line.
    fn disorder_of(&self, text: &[u8], threads: usize) -> (Option<usize>, Vec<Range<usize>>) {
        self.walk_neighbors(text, threads, true)
    }

    /// `walk_neighbors` is [`RunOrder::disorder_of`] with `rising`. Without, the place is the first line
    /// that comes behind the line before, or that keeps the place behind another line with one key.
    fn walk_neighbors(
        &self,
        text: &[u8],
        threads: usize,
        rising: bool,
    ) -> (Option<usize>, Vec<Range<usize>>) {
        // In a turned text, two lines with one key change places too. The output shows the change for
        // two different lines, unless `-u` leaves the first.
        let turns = self.format.unique || self.parts.is_empty() || self.tie.is_some();
        let ends = |found: Ordering, before: &[u8], line: &[u8]| match found {
            Ordering::Greater => rising,
            Ordering::Less => !rising,
            Ordering::Equal => !rising && !turns && before != line,
        };
        let Format { terminator, unique } = self.format;
        let range = |line: &[u8]| {
            let start = line.as_ptr().addr() - text.as_ptr().addr();
            start..start + line.len() + 1
        };
        let walk = |piece: &[u8]| {
            let mut compare = self.compare_neighbors();
            let mut repeats = Vec::new();
            let place = lines::adjacent_disorder(piece, terminator, |before, line| {
                let found = compare(before, line);
                if unique && found == Ordering::Equal {
                    join(&mut repeats, range(line));
                }
                ends(found, before, line)
            });
            let place = place.map(|place| range(&piece[place..]).start);
            (place, repeats)
        };
        // The first lines answer for most texts, without a thread.
        let first = walk(&text[..text.len().min(FIRST_BYTES)]);
        if first.0.is_some() {
            return first;
        }
        // Each thread walks one piece, and the pairs between two pieces come behind.
        let pieces = lines::parts(text, terminator, threads);
        let answers = lines::map_parts(&pieces, |piece| walk(piece));
        let (mut before, mut all): (Option<&[u8]>, _) = (None, Vec::new());
        for ((place, repeats), piece) in answers.into_iter().zip(&pieces) {
            // Only the last piece can have no line.
            let Some(first) = lines::first_line(piece, terminator) else {
                break;
            };
            let found = before.map(|before| (self.compare_neighbors()(before, first), before));
            match found {
                Some((found, before)) if ends(found, before, first) => {
                    return (Some(range(first).start), all);
                }
                Some((Ordering::Equal, _)) if unique => join(&mut all, range(first)),
                _ => {}
            }
            all.extend(repeats);
            if place.is_some() {
                return (place, all);
            }
            before = lines::end_line(piece, terminator);
        }
        (None, all)
    }

    /// `write_short_end` writes `text` to `sink`: the ordered head as the head stands, with each
    /// line of the unordered `end` at the place of the line.
    fn write_short_end(
        &self,
        sink: &mut dyn Write,
        text: &[u8],
        end: &[u8],
        threads: usize,
    ) -> io::Result<()> {
        let Format { terminator, unique } = self.format;
        let head = &text[..text.len() - end.len()];
        let tail = lines::split(end, terminator, threads);
        // A line of the byte order is the key of the line.
        let keyed = !self.parts.is_empty();
        let append = |line: &[u8], key: &mut Vec<u8>| self.append_bytes(line, key);
        let mut built = keyed.then(|| lines::build(&tail, threads, append));
        let keys = match &mut built {
            Some(built) => built.strings(),
            None => tail.clone(),
        };
        let positions = self.key_positions(&keys, unique, threads);
        let place = |&position: &u64| (tail[position as usize], keys[position as usize]);
        let rest: Vec<(&[u8], &[u8])> = positions.iter().map(place).collect();
        // A search asks one line of the head several times, so one buffer holds the key.
        let mut probe = Vec::new();
        lines::write_inserted(sink, head, &rest, terminator, unique, |line, &key| {
            if keyed {
                probe.clear();
                self.append_bytes(line, &mut probe);
            }
            self.turn(if keyed { &probe[..] } else { line }.cmp(key))
        })
    }

    /// `positions` returns the places of the lines of `all` in the order. With `unique`, only the
    /// first line of each group of equal lines stays. Two places of two lines with the same bytes
    /// can be one place.
    fn positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        self.positions_of_repeats(all, unique, threads)
            .unwrap_or_else(|| self.positions_of_each(all, unique, threads))
    }

    /// `positions_of_repeats` is [`RunOrder::positions`] by a sort of the different lines. The place
    /// of a different line stands in the answer as often as `all` holds the line, and once with
    /// `unique`. None stands for a text with few repeats, and for an order that can put another
    /// line between two equal lines.
    fn positions_of_repeats(
        &self,
        all: &[&[u8]],
        unique: bool,
        threads: usize,
    ) -> Option<Vec<u64>> {
        let whole_lines = self.parts.is_empty() || self.tie.is_some();
        let versions = !self.asks_pairs
            && !self.keys_hold
            && self.weights == Weights::None
            && !self.parts.iter().any(Part::has_groups);
        let together = self.orders_bytes() || versions || whole_lines && unique;
        if !together || all.len() < LINES_WITH_REPEATS {
            return None;
        }
        let repeats = match threads {
            1 if !self.parts.is_empty() => REPEATS,
            _ => REPEATS_OF_LINES,
        };
        let Counted { places, counts } = Counted::of(all, repeats, threads)?;
        let lines: Vec<&[u8]> = places.iter().map(|&place| all[place]).collect();
        let positions = match !versions && (whole_lines || unique) {
            true => self.positions_of_each(&lines, unique, threads),
            false => self.positions_apart(&lines, versions, threads)?,
        };
        let place = |position: u64| places[position as usize] as u64;
        if unique {
            return Some(positions.into_iter().map(place).collect());
        }
        let mut repeated = Vec::with_capacity(all.len());
        for position in positions {
            repeated.extend(iter::repeat_n(place(position), counts[position as usize]));
        }
        Some(repeated)
    }

    /// `positions_apart` returns the places of the different `lines` in the order of the keys, or
    /// None where two lines have one key, or where keys of `-V` can hold a circle. `versions` tells
    /// whether a key of `-V` stands in the order.
    fn positions_apart(&self, lines: &[&[u8]], versions: bool, threads: usize) -> Option<Vec<u64>> {
        let apart = |positions: Vec<u64>, keys: &[&[u8]]| {
            let one_key = |&one: &u64, &two: &u64| keys[one as usize] == keys[two as usize];
            (!neighbors(&positions, threads, one_key)).then_some(positions)
        };
        if versions {
            return self.with_versions(lines, threads, |positions, keys, circles| {
                match circles.is_empty() {
                    true => apart(positions, keys),
                    false => None,
                }
            });
        }
        let mut built = lines::build(lines, threads, |line, key| self.append_bytes(line, key));
        let keys = built.strings();
        apart(self.key_positions(&keys, false, threads), &keys)
    }

    /// `positions_of_each` is [`RunOrder::positions`] by a sort of all lines.
    fn positions_of_each(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        if self.parts.is_empty() {
            self.key_positions(all, unique, threads)
        } else if self.weights == Weights::None {
            self.unweighed_positions(all, unique, threads)
        } else {
            self.weighed_positions(all, unique, threads)
        }
    }

    /// `unweighed_positions` returns the places of the lines of `all` in the order of the keys, for
    /// lines without a weight.
    fn unweighed_positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        match self.keys_hold {
            true => self.keyed_positions(all, unique, threads),
            false => self.listed_positions(all, unique, threads),
        }
    }

    /// `keyed_positions` returns the places of the lines of `all` in the order of the keys.
    ///
    /// Every sort writes one output while two lines with one key are equal lines. So a run for a
    /// sort of the reference sorts the keys first, and asks the pairs of that sort only for two
    /// different lines with one key.
    fn keyed_positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        if let Some(length) = self.length_of_starts(all) {
            return self.positions_by_starts(all, length, unique, threads);
        }
        let mut built = lines::build(all, threads, |line, key| self.append_bytes(line, key));
        let keys = built.strings();
        let positions = self.key_positions(&keys, unique, threads);
        if !self.moves_equal_keys(&positions, &keys, all, threads) {
            return positions;
        }
        let ranks = self.ranks(&positions, &keys, &[], threads);
        self.walked_positions(ranks, false, threads, |one: (usize, usize), two| {
            one.0.cmp(&two.0)
        })
    }

    /// `length_of_starts` returns the bytes of the start of each key that the sort of `all` reads
    /// first, or None for short lines, and for lines whose keys share a long start.
    fn length_of_starts(&self, all: &[&[u8]]) -> Option<usize> {
        let sample = all.iter().step_by(all.len().div_ceil(SAMPLED_LINES).max(1));
        let sample: Vec<&[u8]> = sample.copied().collect();
        let bytes: usize = sample.iter().map(|line| line.len()).sum();
        if self.moves_ties() || bytes < LONG_LINES * sample.len().max(1) {
            return None;
        }
        let key = |line: &&[u8]| {
            let mut key = Vec::new();
            self.append_start(line, STARTS[1], &mut key);
            key
        };
        let mut keys: Vec<Vec<u8>> = sample.iter().map(key).collect();
        keys.sort_unstable();
        STARTS.into_iter().find(|&length| {
            let start = |key: &[u8]| key.len().min(length);
            let one_start =
                |pair: &&[Vec<u8>]| pair[0][..start(&pair[0])] == pair[1][..start(&pair[1])];
            8 * keys.windows(2).filter(one_start).count() <= sample.len()
        })
    }

    /// `append_start` appends the first `length` bytes of the key of `line`.
    fn append_start(&self, line: &[u8], length: usize, key: &mut Vec<u8>) {
        let (start, end) = (key.len(), key.len() + length);
        let copies =
            |options: &&Options| options.compare == Compare::Bytes && options.collation().is_none();
        if let Some(part) = self.parts.first()
            && let Some(options) = part.options.as_ref().filter(copies)
        {
            // The key of a text is a copy of the text in order, so the start of the text holds the
            // start of the key, where the filters leave enough bytes.
            let text = part
                .key
                .selection_of(&mut Fields::new(line, self.separator));
            append_key(options, &text[..text.len().min(length + length / 2)], key);
            if key.len() >= end + TEXT_END.len() {
                key.truncate(end);
                return;
            }
            key.truncate(start);
        }
        self.append_bytes(line, key);
        key.truncate(end);
    }

    /// `positions_by_starts` is [`RunOrder::keyed_positions`] for long lines. The sort reads the first
    /// `length` bytes of each key, and the whole keys of the lines with one start.
    fn positions_by_starts(
        &self,
        all: &[&[u8]],
        length: usize,
        unique: bool,
        threads: usize,
    ) -> Vec<u64> {
        let append = |line: &[u8], key: &mut Vec<u8>| self.append_start(line, length, key);
        let mut built = lines::build(all, threads, append);
        let starts = built.strings();
        let mut positions = self.key_positions(&starts, false, threads);
        let one_start = |&one: &u64, &two: &u64| starts[one as usize] == starts[two as usize];
        if !neighbors(&positions, threads, one_start) {
            return positions;
        }
        let mut sorted = Vec::with_capacity(positions.len());
        for group in positions.chunk_by_mut(one_start) {
            if group.len() > 1 {
                group.sort_unstable();
                let lines: Vec<&[u8]> = group.iter().map(|&place| all[place as usize]).collect();
                let append = |line: &[u8], key: &mut Vec<u8>| self.append_bytes(line, key);
                let mut built = lines::build(&lines, threads, append);
                let order = self.key_positions(&built.strings(), unique, threads);
                sorted.extend(order.into_iter().map(|place| group[place as usize]));
            } else {
                sorted.extend_from_slice(group);
            }
        }
        sorted
    }

    /// `moves_equal_keys` tells whether two different lines of `all` have one key, under a sort
    /// that moves such lines. `positions` holds the order of `keys`.
    fn moves_equal_keys(
        &self,
        positions: &[u64],
        keys: &[&[u8]],
        all: &[&[u8]],
        threads: usize,
    ) -> bool {
        let one_key_two_lines = |&one: &u64, &two: &u64| {
            let (one, two) = (one as usize, two as usize);
            keys[one] == keys[two] && all[one] != all[two]
        };
        self.moves_ties() && neighbors(positions, threads, one_key_two_lines)
    }

    /// `weighed_positions` returns the places of the lines of `all` for an order with keys behind
    /// the weights. A text without a line that is a number has no weight, and the keys alone are
    /// the order. A text of numbers alone has one order too, where the key bytes hold the order.
    fn weighed_positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        let weights = kept_weights(all, threads);
        let weighed = weights.iter().filter(|weight| !weight.is_nan()).count();
        if weighed == 0 {
            drop(weights);
            return self.unweighed_positions(all, unique, threads);
        }
        if weighed == all.len() && self.keys_hold {
            // Every pair has two weights, so the bytes of the weight in front of the key hold the
            // order.
            drop(weights);
            let turns = self.weights == Weights::Turned;
            let mut built = lines::build(all, threads, |line, key| {
                let weight = weight_of(line);
                key.extend(weight_bytes(if turns { -weight } else { weight }));
                self.append_bytes(line, key);
            });
            return self.key_positions(&built.strings(), unique, threads);
        }
        let mut built = lines::build(all, threads, |line, key| match self.keys_hold {
            true => self.append_bytes(line, key),
            false => self.append_listed(line, key),
        });
        let keys = built.strings();
        let rest = |one: usize, two: usize| match self.keys_hold {
            true => keys[one].cmp(keys[two]),
            false => compare_texts_of(&self.parts, keys[one], keys[two]),
        };
        self.walked_positions(weights, unique, threads, |one: (f64, usize), two| {
            let found = self.by_weights(one.0, two.0);
            self.turn(found.unwrap_or_else(|| rest(one.1, two.1)))
        })
    }

    /// `listed_positions` returns the places of the lines of `all` for keys with a key of `-V`, or
    /// of `-R` beside a filter, and for lines that depend on the pairs.
    fn listed_positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        let parts = &self.parts;
        if !self.asks_pairs && !parts.iter().any(Part::has_groups) {
            return self.version_positions(all, unique, threads);
        }
        let mut built = lines::build(all, threads, |line, key| self.append_listed(line, key));
        let keys = built.strings();
        let rest = |one: usize, two: usize| compare_texts_of(parts, keys[one], keys[two]);
        if parts[0].has_groups() {
            let marks = read_once(&keys, threads, |key| Mark::of_bytes(first_text(key).0).0);
            let compares = |one: (Mark, usize), two: (Mark, usize)| {
                self.turn(match one.0.apart(two.0) {
                    Some(found) => parts[0].turned(found),
                    None => rest(one.1, two.1),
                })
            };
            return self.walked_positions(marks, unique, threads, compares);
        }
        let compares = |one: ((), usize), two: ((), usize)| self.turn(rest(one.1, two.1));
        self.walked_positions(vec![(); all.len()], unique, threads, compares)
    }

    /// `version_positions` returns the places of the lines of `all` for keys with a key of `-V`.
    ///
    /// The key bytes hold the order of all lines but the lines of a group that can hold a circle.
    /// So the pairs of the reference compare the ranks of the lines in the order of the keys, and
    /// only two lines of one such group compare the texts. Where most lines are repeats, each
    /// different line has one key, one rank and one text.
    fn version_positions(&self, all: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        let different = Different::of(all, REPEATS, threads);
        let lines = different.as_ref().map_or(all, |found| &found.lines[..]);
        let answer = self.with_versions(lines, threads, |positions, keys, circles| {
            let keys_answer =
                circles.is_empty() && !self.moves_equal_keys(&positions, keys, lines, threads);
            if keys_answer && different.is_none() {
                return Ok(match unique {
                    true => without_repeats(&positions, keys, threads),
                    false => positions,
                });
            }
            let grouped = if circles.is_empty() { &[] } else { lines };
            Err((self.ranks(&positions, keys, circles, threads), grouped))
        });
        let (ranks, grouped) = match answer {
            Ok(positions) => return positions,
            Err(walk) => walk,
        };
        let first = self.first_version();
        let mut built = lines::build(grouped, threads, |line, key| {
            self.append_in_group(first, line, key)
        });
        let texts = built.strings();
        let numbers = different.as_ref().map(|found| &found.numbers[..]);
        let ranks = match numbers {
            Some(numbers) => read_once(numbers, threads, |&at| ranks[at as usize]),
            None => ranks,
        };
        let text = |place: usize| texts[numbers.map_or(place, |numbers| numbers[place] as usize)];
        self.walked_positions(ranks, unique, threads, |one: (usize, usize), two| {
            one.0.cmp(&two.0).then_with(|| match one.0 & 1 {
                0 => Ordering::Equal,
                _ => self.turn(self.compare_in_group(first, text(one.1), text(two.1))),
            })
        })
    }

    /// `with_versions` calls `then` with the places of `lines` in the order of the keys, with the
    /// keys, and with the parts of the order that can hold a circle, for keys with a key of `-V`.
    /// The keys go out of memory behind the call.
    fn with_versions<Output>(
        &self,
        lines: &[&[u8]],
        threads: usize,
        then: impl FnOnce(Vec<u64>, &[&[u8]], &[Range<usize>]) -> Output,
    ) -> Output {
        let (mut built, versions) = lines::build_with(lines, threads, |line, key| {
            self.append_grouped(line, key).expect("a key of `-V`")
        });
        let keys = built.strings();
        let positions = self.key_positions(&keys, false, threads);
        let line = |place: u64| {
            let place = place as usize;
            (lines[place], keys[place], &versions[place])
        };
        let circles = self.circles(&positions, threads, line);
        then(positions, &keys, &circles)
    }

    /// `ranks` returns the rank of each line, from `positions`, the order of `keys`: twice the
    /// place of the first line with the key. The lines of one of `circles` have one odd rank.
    fn ranks(
        &self,
        positions: &[u64],
        keys: &[&[u8]],
        circles: &[Range<usize>],
        threads: usize,
    ) -> Vec<usize> {
        let ranks: Vec<AtomicUsize> = positions.iter().map(|_| AtomicUsize::new(0)).collect();
        let key = |at: usize| keys[positions[at] as usize];
        let repeats = |at: usize| at > 0 && key(at - 1) == key(at);
        lines::map_parts(&line_parts(positions.len(), threads), |part| {
            let start = part.start;
            let first = (0..=start).rev().find(|&at| !repeats(at));
            let mut rank = 2 * first.expect("the first line repeats no line");
            let mut circles = &circles[circles.partition_point(|circle| circle.end <= start)..];
            for at in part.clone() {
                match circles {
                    [circle, rest @ ..] if circle.start <= at => {
                        rank = 2 * circle.start + 1;
                        if circle.end == at + 1 {
                            circles = rest;
                        }
                    }
                    _ if at == start || repeats(at) => {}
                    _ => rank = 2 * at,
                }
                ranks[positions[at] as usize].store(rank, Atomic::Relaxed);
            }
        });
        ranks.into_iter().map(AtomicUsize::into_inner).collect()
    }

    /// `circles` returns the parts of `positions`, the order of the keys, that can hold a circle.
    /// `line` returns the line of a position, the key of the line, and the first key of `-V`.
    fn circles<'a>(
        &self,
        positions: &[u64],
        threads: usize,
        line: impl Fn(u64) -> Keyed<'a> + Sync,
    ) -> Vec<Range<usize>> {
        let parts = line_parts(positions.len(), threads);
        let found = lines::map_parts(&parts, |part| self.groups(positions, part.clone(), &line));
        let mut groups: Vec<Group> = Vec::new();
        for group in found.into_iter().flatten() {
            match groups.last_mut().filter(|_| group.joined) {
                Some(last) => {
                    last.places.end = group.places.end;
                    last.difference = last.difference.and(group.difference);
                }
                None => groups.push(group),
            }
        }
        groups.retain(|group| group.difference.can_circle());
        groups.into_iter().map(|group| group.places).collect()
    }

    /// `groups` returns the groups of the lines at `part` of `positions`: the first group, the last
    /// group, and each group that can hold a circle.
    fn groups<'a>(
        &self,
        positions: &[u64],
        part: Range<usize>,
        line: impl Fn(u64) -> Keyed<'a>,
    ) -> Vec<Group> {
        let versions = self.parts.iter().filter(|part| part.options.is_none());
        let one_version = versions.count() == 1;
        let difference = |one: &Keyed, two: &Keyed| {
            let ((line, key, version), (other, other_key, other_version)) = (one, two);
            if line == other {
                return Difference::default();
            }
            if one_version {
                return Difference {
                    zeros: line[version.front.clone()] != other[other_version.front.clone()],
                    endings: key[version.ending.clone()] != other_key[other_version.ending.clone()],
                };
            }
            let listed = |line: &[u8]| {
                let mut key = Vec::new();
                self.append_listed(line, &mut key);
                key
            };
            difference(&self.parts, &listed(line), &listed(other))
        };
        let mut groups: Vec<Group> = Vec::new();
        let mut before = part.start.checked_sub(1).map(|at| line(positions[at]));
        for at in part {
            let next = line(positions[at]);
            let one = before.replace(next);
            let shared = &next.1[..next.2.ending.start];
            let one = one.filter(|one| one.1.starts_with(shared));
            if let (Some(group), Some(one)) = (groups.last_mut(), &one) {
                group.places.end = at + 1;
                // The other lines of the group change nothing any more.
                if !group.difference.can_circle() {
                    group.difference = group.difference.and(difference(one, &next));
                }
                continue;
            }
            // The first group stays, because the group in front can go on in the group.
            if groups.len() > 1 {
                groups.pop_if(|group| !group.difference.can_circle());
            }
            groups.push(Group {
                places: at..at + 1,
                joined: one.is_some(),
                difference: one.map_or_else(Difference::default, |one| difference(&one, &next)),
            });
        }
        groups
    }

    /// `key_positions` returns the places of `keys` in the byte order, in the direction of the
    /// order. With `unique`, only the first of each group of equal keys stays.
    ///
    /// Keys that stand in the order, or in the opposite order, need no sort. For most other keys,
    /// the first few pairs tell.
    fn key_positions(&self, keys: &[&[u8]], unique: bool, threads: usize) -> Vec<u64> {
        let places = 0..keys.len() as u64;
        let stands = |apart: Ordering| {
            let found = |one: &&[u8], two: &&[u8]| self.turn(one.cmp(two)) == apart;
            !neighbors(keys, threads, found)
        };
        let mut positions: Vec<u64>;
        if stands(Ordering::Greater) {
            positions = places.collect();
        } else if stands(Ordering::Less) {
            positions = places.rev().collect();
            let equal = |one: &u64, two: &u64| keys[*one as usize] == keys[*two as usize];
            positions.chunk_by_mut(equal).for_each(<[u64]>::reverse);
        } else {
            positions = sorted_positions(keys, threads);
            // Equal keys hold the same bytes, so the turn changes no output.
            if self.order == Order::Descending {
                positions.reverse();
            }
        }
        match unique {
            true => without_repeats(&positions, keys, threads),
            false => positions,
        }
    }

    /// `walked_positions` returns the places of lines in the order of `compares`, by the sort of
    /// the run. With `unique`, only the first line of each group of equal lines stays. The pairs of
    /// a sort of the reference depend only on the answers and on the count of lines.
    ///
    /// `firsts` holds what a compare reads first of each line. The sort moves the value with the
    /// place of the line, so a compare that needs no more reads no second array.
    fn walked_positions<First: Copy + Send + Sync>(
        &self,
        firsts: Vec<First>,
        unique: bool,
        threads: usize,
        compares: impl Fn((First, usize), (First, usize)) -> Ordering + Copy + Send + Sync,
    ) -> Vec<u64> {
        type Line<First> = (First, usize);
        let mut lines: Vec<Line<First>> = firsts.into_iter().zip(0..).collect();
        let less = |one: &Line<First>, two: &Line<First>| compares(*one, *two) == Ordering::Less;
        match self.walk {
            Walk::Partitioning => ordered_by_partitioning(&mut lines, threads, less),
            Walk::Merging => ordered_by_merging(&mut lines, threads, less),
        }
        if unique {
            lines.dedup_by(|one, two| compares(*one, *two) == Ordering::Equal);
        }
        lines.into_iter().map(|(_, place)| place as u64).collect()
    }

    /// `found` returns the order of two keys of [`RunOrder::append`] in front of the turn of
    /// [`RunOrder::turn`].
    fn found(&self, mut one: &[u8], mut two: &[u8]) -> Ordering {
        if self.weights != Weights::None {
            let weight = |key: &[u8]| f64::from_ne_bytes(*key.first_chunk().expect("a weight"));
            if let Some(found) = self.by_weights(weight(one), weight(two)) {
                return found;
            }
            (one, two) = (&one[size_of::<f64>()..], &two[size_of::<f64>()..]);
        }
        match self.by_texts {
            true => compare_texts_of(&self.parts, one, two),
            false => one.cmp(two),
        }
    }

    /// `append_in_group` appends what [`RunOrder::compare_in_group`] reads of `line`: the key
    /// `first`, the first key of `-V`, with the place of the file ending in front, the keys behind,
    /// and the last resort.
    fn append_in_group(&self, first: usize, line: &[u8], key: &mut Vec<u8>) {
        let mut fields = Fields::new(line, self.separator);
        let text = self.parts[first].key.selection_of(&mut fields);
        key.extend(version::ending_place(text).to_ne_bytes());
        self.append_texts(&self.parts[first..], line, &mut fields, key);
    }

    /// `compare_in_group` returns the order of two lines of one [`Group`]. The keys in front of the
    /// key `first`, the first key of `-V`, are equal.
    fn compare_in_group(&self, first: usize, one: &[u8], two: &[u8]) -> Ordering {
        let ((place, one), (other, two)) = (first_number(one), first_number(two));
        let ((a, one), (b, two)) = (first_text(one), first_text(two));
        let found = version::compare_in_group((a, place), (b, other));
        let found = self.parts[first].turned(found);
        found.then_with(|| compare_texts_of(&self.parts[first + 1..], one, two))
    }

    /// `first_version` returns the place of the first key of `-V` in `parts`.
    fn first_version(&self) -> usize {
        let first = self.parts.iter().position(|part| part.options.is_none());
        first.expect("a key of `-V`")
    }

    /// `turn` returns `found` in the direction of the order.
    #[inline]
    fn turn(&self, found: Ordering) -> Ordering {
        match self.order {
            Order::Ascending => found,
            Order::Descending => found.reverse(),
        }
    }

    /// `by_weights` returns the order of two weights in front of the turn of [`RunOrder::turn`], or
    /// None for two equal weights and for a line without a weight.
    #[inline]
    fn by_weights(&self, one: f64, two: f64) -> Option<Ordering> {
        let found = one.partial_cmp(&two).filter(|found| found.is_ne())?;
        Some(match self.weights {
            Weights::Turned => found.reverse(),
            Weights::Kept | Weights::None => found,
        })
    }
}

/// `join` adds `range` to `ranges`. A range that starts at the end of the last range makes the last
/// range longer, so many equal lines behind each other are one range.
fn join(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    match ranges.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => ranges.push(range),
    }
}

/// `compare_texts_of` returns the order of two keys of [`RunOrder::append_listed`] for the keys
/// `parts`, one key after the other, and then the last resort.
fn compare_texts_of(parts: &[Part], mut one: &[u8], mut two: &[u8]) -> Ordering {
    for part in parts {
        let ((a, rest_a), (b, rest_b)) = (first_text(one), first_text(two));
        let found = part.compare_listed(a, b);
        if found != Ordering::Equal {
            return found;
        }
        (one, two) = (rest_a, rest_b);
    }
    one.cmp(two)
}

/// `first_text` returns the text at the front of `key`, a key of [`RunOrder::append_listed`], and
/// the rest.
#[inline]
fn first_text(key: &[u8]) -> (&[u8], &[u8]) {
    let (length, rest) = first_number(key);
    rest.split_at(length)
}

/// `first_number` returns the number at the front of `key`, and the rest.
#[inline]
fn first_number(key: &[u8]) -> (usize, &[u8]) {
    let (number, rest) = key.split_first_chunk().expect("a number");
    (usize::from_ne_bytes(*number), rest)
}

/// `difference` returns what the keys of `-V` in `parts` differ in for two lines of one [`Group`],
/// up to the first key that orders the lines. `one` and `two` are keys of
/// [`RunOrder::append_listed`].
fn difference(parts: &[Part], mut one: &[u8], mut two: &[u8]) -> Difference {
    let mut difference = Difference::default();
    for part in parts {
        let ((a, rest_a), (b, rest_b)) = (first_text(one), first_text(two));
        let found = match part.options.is_some() {
            true => (part.compare_listed(a, b) == Ordering::Equal).then(Difference::default),
            false => Difference::of(a, b),
        };
        let Some(found) = found else {
            break;
        };
        difference = difference.and(found);
        if found.endings {
            break;
        }
        (one, two) = (rest_a, rest_b);
    }
    difference
}

/// `spans_the_whole_line` tells whether the one key of `choice` is the whole line in the byte
/// order, `-k 1` with or without an `r`, beside no option of the command but `-f`, `-r`, `-s` and
/// `-u`. The reference then compares the whole lines: no field is read, and only the `-r` of the
/// command counts. The key and the command have to agree about `f`.
fn spans_the_whole_line(choice: &Choice) -> bool {
    let [key] = &choice.keys[..] else {
        return false;
    };
    let mut global = Global {
        ignore_case: choice.global.ignore_case,
        reverse: choice.global.reverse,
        ..Global::default()
    };
    let plain = choice.global == global;
    global.reverse = key.reverse;
    plain && *key == Key::whole_line(&global)
}

/// `weight_bytes` returns bytes whose order is the order of the weights. The two zeros have one
/// form.
fn weight_bytes(weight: f64) -> [u8; 8] {
    let bits = (weight + 0.0).to_bits();
    let turned = match weight < 0.0 {
        true => !bits,
        false => bits | 1 << 63,
    };
    turned.to_be_bytes()
}

/// `weight_of` returns the weight of `line`, or [`UNWEIGHED`].
#[inline]
fn weight_of(line: &[u8]) -> f64 {
    whole_line_weight(line).unwrap_or(UNWEIGHED)
}

/// `kept_weights` returns the weight of each line of `all`, as [`weight_of`].
fn kept_weights(all: &[&[u8]], threads: usize) -> Vec<f64> {
    read_once(all, threads, |line| weight_of(line))
}

/// `read_once` returns what `read` makes of each item of `all`, on at most `threads` threads.
fn read_once<Item: Sync, Made: Copy + Send>(
    all: &[Item],
    threads: usize,
    read: impl Fn(&Item) -> Made + Sync,
) -> Vec<Made> {
    let made = |part: &Range<usize>| all[part.clone()].iter().map(&read).collect::<Vec<Made>>();
    lines::map_parts(&line_parts(all.len(), threads), made).concat()
}

/// `without_repeats` returns `positions`, the order of `keys`, with only the first of each group of
/// equal keys.
fn without_repeats(positions: &[u64], keys: &[&[u8]], threads: usize) -> Vec<u64> {
    let key = |at: usize| keys[positions[at] as usize];
    let first = |&at: &usize| at == 0 || key(at - 1) != key(at);
    let kept = lines::map_parts(&line_parts(positions.len(), threads), |part| {
        let kept = part.clone().filter(first).map(|at| positions[at]);
        kept.collect::<Vec<u64>>()
    });
    kept.concat()
}

/// `neighbors` tells whether `test` is true for two neighbors of `items`.
fn neighbors<Item: Sync>(
    items: &[Item],
    threads: usize,
    test: impl Fn(&Item, &Item) -> bool + Sync,
) -> bool {
    let any = |part: &[Item]| part.windows(2).any(|pair| test(&pair[0], &pair[1]));
    if any(&items[..items.len().min(FIRST_LINES)]) {
        return true;
    }
    // Each part ends with the first item of the next part.
    let to_next = |part: &Range<usize>| part.start..items.len().min(part.end + 1);
    let parts = line_parts(items.len(), threads);
    lines::map_parts(&parts, |part| any(&items[to_next(part)])).contains(&true)
}

#[cfg(test)]
mod tests {
    use snelsort_testkit::{Rng, SEED};

    use super::*;
    use crate::textorder::fields::{ModeFlags, Order as KeyOrder, parse_keys};

    /// The orders of the tests: the name, the order of the command, and the keys of `-k`.
    const CASES: [(&str, KeyOrder, &[&str]); 6] = [
        ("bytes", KeyOrder::Bytes, &[]),
        ("-n", KeyOrder::Numeric, &[]),
        ("-V", KeyOrder::Version, &[]),
        ("-R", KeyOrder::Random, &[]),
        ("-k 2", KeyOrder::Bytes, &["2"]),
        ("-k 2 -k 1", KeyOrder::Bytes, &["2", "1"]),
    ];

    /// `choice_of` returns the choice of a command with `order`, the keys `keys` and the options
    /// of `global`.
    fn choice_of(order: KeyOrder, keys: &[&str], global: Global) -> Choice {
        let global = Global {
            modes: ModeFlags::from_order(order),
            ..global
        };
        Choice {
            global,
            keys: parse_keys(keys, &global).expect("valid definitions"),
            ..Choice::default()
        }
    }

    /// A merge on several threads needs an order without a circle, for every line that can come.
    #[test]
    fn an_order_with_a_circle_is_not_transitive() {
        use KeyOrder::{Bytes, Numeric, Random, Version};
        let order = |order: KeyOrder, ignore_case: bool, keys: &[&str]| {
            let global = Global {
                ignore_case,
                ..Global::default()
            };
            let choice = choice_of(order, keys, global);
            let order = RunOrder::of(&Run::default(), &choice, b'\n');
            matches!(order.by_pairs(), ByPairs::NoLine)
        };
        assert!(order(Bytes, false, &[]) && order(Bytes, true, &["2"]));
        assert!(order(Numeric, false, &[]) && order(Bytes, false, &["2n", "1"]));
        assert!(order(Random, false, &[]));
        // A line without a number has no weight, so the keys answer for the line alone.
        assert!(!order(Numeric, false, &["2"]));
        assert!(!order(Version, false, &[]) && !order(Bytes, false, &["1", "2V"]));
        // The hash of the whole text orders two lines, and the text behind the filter makes lines
        // equal.
        assert!(!order(Random, true, &[]));
    }

    /// `order_of` returns the order of the case `name` with `-r` and `-u`.
    fn order_of(name: &str, reverse: bool, unique: bool) -> RunOrder {
        let case = CASES.iter().find(|case| case.0 == name);
        let &(_, order, keys) = case.expect("a name of CASES");
        let global = Global {
            reverse,
            ..Global::default()
        };
        let choice = Choice {
            unique,
            ..choice_of(order, keys, global)
        };
        let salt = crate::textorder::salt_from(&b"the salt of the tests"[..]);
        let run = Run {
            random_salt: salt.expect("a slice that reads"),
            ..Run::default()
        };
        RunOrder::of(&run, &choice, b'\n')
    }

    /// `every_order` returns each case with and without `-r` and `-u`.
    fn every_order() -> impl Iterator<Item = (&'static str, bool, RunOrder)> {
        let flags = [(false, false), (false, true), (true, false), (true, true)];
        CASES.iter().flat_map(move |case| {
            flags.map(|(reverse, unique)| (case.0, unique, order_of(case.0, reverse, unique)))
        })
    }

    /// `whole_line` returns the order by the key of the whole line with the last resort.
    fn whole_line(order: Order, unique: bool) -> RunOrder {
        RunOrder {
            tie: Some(Order::Ascending),
            order,
            parts: vec![Part {
                key: Key::whole_line(&Global::default()),
                options: Some(Options::default()),
            }],
            ..order_of("bytes", false, unique)
        }
    }

    #[test]
    fn the_bytes_of_two_weights_have_the_order_of_the_weights() {
        let weights = [
            f64::MIN,
            -1e300,
            -2.5,
            -1.0,
            -1e-300,
            -0.0,
            0.0,
            1e-300,
            1.0,
            2.5,
            f64::MAX,
        ];
        for one in weights {
            for two in weights {
                let found = weight_bytes(one).cmp(&weight_bytes(two));
                assert_eq!(Some(found), one.partial_cmp(&two), "{one} and {two}");
            }
        }
    }

    /// `drawn` returns `count` lines of one to nine bytes, and two lines a second time.
    fn drawn(count: usize) -> Vec<Vec<u8>> {
        let mut rng = Rng::new(SEED);
        let line = |_| snelsort_testkit::line(&mut rng, b"0123456789abXY.-: \t", 1, 9);
        let mut lines: Vec<Vec<u8>> = (0..count).map(line).collect();
        lines.extend([lines[0].clone(), lines[3].clone()]);
        lines
    }

    /// `text` returns the lines of `lines`, each with a newline.
    fn text(lines: &[Vec<u8>]) -> Vec<u8> {
        snelsort_testkit::joined(lines, b'\n')
    }

    /// `numbered` returns 40,000 ordered lines, enough for several threads, with `changes`.
    fn numbered(changes: &[(usize, &str)]) -> Vec<u8> {
        let mut lines: Vec<Vec<u8>> = (0..40_000).map(|n| format!("{n:08}").into()).collect();
        for &(at, line) in changes {
            lines[at] = line.into();
        }
        text(&lines)
    }

    /// `written` returns the output of `order` for `text`.
    fn written(order: &RunOrder, text: &[u8], threads: usize) -> Vec<u8> {
        let mut written = Vec::new();
        order.write_ordered(&mut written, text, threads).unwrap();
        written
    }

    #[test]
    fn a_run_writes_each_line_of_the_input_and_no_other_line() {
        let lines = drawn(300);
        let mut sorted = lines.clone();
        sorted.sort();
        for (name, unique, order) in every_order() {
            for threads in [1, 4] {
                let output = written(&order, &text(&lines), threads);
                let mut found = lines::split(&output, b'\n', 1);
                found.sort_unstable();
                if unique {
                    assert!(
                        found.iter().all(|line| sorted.contains(&line.to_vec())),
                        "{name}"
                    );
                    assert!(found.windows(2).all(|pair| pair[0] != pair[1]), "{name}");
                } else {
                    assert_eq!(found, sorted, "{name}");
                }
            }
        }
    }

    /// The output of a circle follows the pairs that the sort of the reference asks. A pair of the
    /// ranks has to give the answer of the texts.
    #[test]
    fn a_run_with_circles_answers_each_pair_as_the_texts_do() {
        const ENDINGS: [&str; 6] = ["", ".tar", ".gz", ".a1", ".a01", "~"];
        let mut rng = Rng::new(SEED);
        let mut word = |most: usize| {
            let front = rng.pick(&["", ".", "x", "x-"]);
            let (zeros, number) = ("0".repeat(rng.below(3)), rng.below(most));
            format!("{front}{zeros}{number}{}", rng.pick(&ENDINGS))
        };
        // Enough lines for several threads, so a group stands in the parts of two threads.
        let mut lines: Vec<String> = Vec::new();
        for most in [2, 100] {
            lines.extend((0..2_300).map(|_| format!("{} {}", word(most), word(3))));
        }
        // The first text holds each of the last lines many times. The last text holds one line so
        // many times that the line stands in the parts of two threads.
        let once: Vec<&[u8]> = lines.iter().map(String::as_bytes).collect();
        let repeats = (0..once.len()).map(|_| once[once.len() - 1 - rng.below(300)]);
        let plain = once.iter().flat_map(|&line| [line, b"plain 1", b"plain 1"]);
        // The fourth text holds so few different lines that the sort reads each once.
        let few = (0..LINES_WITH_REPEATS).map(|place| once[place * place % 31]);
        let texts = [
            repeats.collect(),
            once.clone(),
            plain.collect(),
            few.collect(),
        ];
        let cases: [&[&str]; 6] = [
            &[],
            &["1V"],
            &["2V", "1"],
            &["1V", "2Vr"],
            &["2,2", "1V"],
            &["1V,1"],
        ];
        let cases = cases
            .iter()
            .flat_map(|&case| (0..5).map(move |flags| (case, flags)));
        for ((case, flags), all) in cases.flat_map(|case| texts.iter().map(move |all| (case, all)))
        {
            let order = match case.is_empty() {
                true => KeyOrder::Version,
                false => KeyOrder::Bytes,
            };
            let global = Global {
                reverse: flags & 1 != 0,
                ..Global::default()
            };
            let choice = Choice {
                unique: flags & 2 != 0,
                stable: flags & 4 != 0,
                ..choice_of(order, case, global)
            };
            let order = RunOrder::of(&Run::default(), &choice, b'\n');
            check_the_pairs(&order, all, &format!("{case:?}, flags {flags}"));
        }
    }

    /// `check_the_pairs` compares the positions of `order` with a sort of the reference that asks
    /// the compare of a merge for each pair.
    fn check_the_pairs(order: &RunOrder, all: &[&[u8]], what: &str) {
        let unique = order.format.unique;
        let mut built = lines::build(all, 1, |line, key| order.append(line, key));
        let (keys, compare) = (built.strings(), order.compare());
        let compares = |one: &u64, two: &u64| compare(keys[*one as usize], keys[*two as usize]);
        let less = |one: &u64, two: &u64| compares(one, two) == Ordering::Less;
        let mut wanted: Vec<u64> = (0..all.len() as u64).collect();
        match order.walk {
            Walk::Merging => ordered_by_merging(&mut wanted, 1, less),
            Walk::Partitioning => ordered_by_partitioning(&mut wanted, 1, less),
        }
        if unique {
            wanted.dedup_by(|one, two| compares(one, two) == Ordering::Equal);
        }
        // The unstable sort can change the places of two lines with the same bytes.
        let written = |places: &[u64]| -> Vec<&[u8]> {
            places.iter().map(|&place| all[place as usize]).collect()
        };
        for threads in [1, 3] {
            let found = order.positions(all, unique, threads);
            assert!(
                written(&found) == written(&wanted),
                "{what}, {threads} threads"
            );
        }
    }

    /// Each line is zero, so every line has one weight. `-d` leaves out the point and the sign, so
    /// the key takes some lines for equal, and the hashes of the whole texts order the other lines.
    #[test]
    fn a_run_of_equal_weights_answers_each_pair_as_the_texts_do() {
        const LINES: [&[u8]; 8] = [
            b"0", b"-0", b"00", b"0.0", b"-00", b"000", b"0.00", b"-0.00",
        ];
        let mut rng = Rng::new(SEED);
        let all: Vec<&[u8]> = (0..500).map(|_| *rng.pick(&LINES)).collect();
        for (stable, reverse) in [(false, false), (true, false), (false, true)] {
            let global = Global {
                reverse,
                ..Global::default()
            };
            let choice = Choice {
                stable,
                ..choice_of(KeyOrder::Numeric, &["1Rd"], global)
            };
            let order = RunOrder::of(&Run::default(), &choice, b'\n');
            assert!(order.weights != Weights::None);
            check_the_pairs(&order, &all, &format!("-s {stable}, -r {reverse}"));
        }
    }

    #[test]
    fn a_run_writes_an_ordered_text_as_the_text_stands() {
        // The sort of `-V` can move two lines that compare equal, as the reference does.
        for (name, _, order) in every_order().filter(|(name, ..)| *name != "-V") {
            for threads in [1, 4] {
                let once = written(&order, &text(&drawn(200)), threads);
                assert_eq!(
                    written(&order, &once, threads),
                    once,
                    "{name}, {threads} threads"
                );
            }
        }
    }

    #[test]
    fn the_check_and_the_write_of_the_byte_order_agree_about_an_ordered_text() {
        let lines = drawn(200);
        let texts = [text(&lines), Vec::new(), text(&lines[..1])];
        for (_, _, order) in every_order().take(4) {
            for one in &texts {
                for one in [one.clone(), written(&order, one, 1)] {
                    let unchanged = written(&order, &one, 4) == one;
                    let disorder = order.first_disorder(&one[..]).unwrap().is_some();
                    assert_eq!(unchanged, !disorder, "{} bytes", one.len());
                }
            }
        }
    }

    #[test]
    fn the_check_of_a_text_finds_one_place_and_the_repeats_on_every_count_of_threads() {
        let texts = [
            numbered(&[]),
            [numbered(&[]), b"00000000".to_vec()].concat(),
            numbered(&[(0, "zzzzzzzz")]),
            numbered(&[(20_000, "00000000")]),
            numbered(&[(39_999, "00000000")]),
            [numbered(&[(39_999, "00000000")]), b"zzzzzzzz".to_vec()].concat(),
            numbered(&[(20_000, "00019999")]),
        ];
        for order in [Order::Ascending, Order::Descending] {
            for unique in [false, true] {
                let run = whole_line(order, unique);
                let key = |line: &[u8]| {
                    let mut key = Vec::new();
                    run.append_bytes(line, &mut key);
                    key
                };
                for text in &texts {
                    // The place by a walk over the terminated lines, one after the other.
                    let mut starts =
                        text.split_inclusive(|&byte| byte == b'\n')
                            .scan(0, |at, line| {
                                let start = *at;
                                *at += line.len();
                                line.ends_with(b"\n")
                                    .then(|| (start, key(&line[..line.len() - 1])))
                            });
                    let (mut before, mut repeats) = (starts.next(), Vec::new());
                    let place = starts.find_map(|(start, key)| {
                        let last = before.replace((start, key.clone()));
                        let found = last.map(|(_, last)| run.turn(last.cmp(&key)));
                        if unique && found == Some(Ordering::Equal) {
                            repeats.push(start..start + 9);
                        }
                        (found == Some(Ordering::Greater)).then_some(start)
                    });
                    let wanted = (place, repeats);
                    for threads in [1, 3, 8] {
                        let found = run.disorder_of(text, threads);
                        assert_eq!(found, wanted, "{threads} threads, {unique}, {order:?}");
                    }
                }
            }
        }
    }

    /// The second text has two equal lines, and the third text ends out of order.
    #[test]
    fn a_reversed_text_has_the_output_of_a_sort_of_each_line() {
        let drawn = drawn(30_000);
        let cases = CASES
            .iter()
            .flat_map(|&case| (0..8).map(move |flags| (case, flags)));
        for ((name, kind, keys), flags) in cases {
            let global = Global {
                reverse: flags & 1 != 0,
                ..Global::default()
            };
            let unique = flags & 2 != 0;
            let choice = Choice {
                unique,
                stable: flags & 4 != 0,
                ..choice_of(kind, keys, global)
            };
            let order = RunOrder::of(&Run::default(), &choice, b'\n');
            let sorted = written(&order, &text(&drawn), 1);
            let mut lines: Vec<Vec<u8>> = snelsort_testkit::lines(&sorted, b'\n')
                .into_iter()
                .rev()
                .map(<[u8]>::to_vec)
                .collect();
            lines.dedup();
            let mut twice = lines.clone();
            twice.insert(700, lines[700].clone());
            let mut broken = lines.clone();
            broken.push(lines[9].clone());
            for lines in [&lines, &twice, &broken] {
                let text = text(lines);
                for threads in [1, 4] {
                    let all = lines::split(&text, b'\n', threads);
                    let by_pairs = order.for_pairs(&[&all[..]]);
                    let sort = by_pairs.as_ref().unwrap_or(&order);
                    let positions = sort.positions_of_each(&all, unique, threads);
                    let mut wanted = Vec::new();
                    lines::write_ordered(&mut wanted, &all, &positions, b'\n', threads).unwrap();
                    let found = written(&order, &text, threads);
                    assert!(found == wanted, "{name}, flags {flags}, {threads} threads");
                }
            }
        }
        let reversed = |unique: bool, text: &[u8]| {
            let found = whole_line(Order::Ascending, unique).reversed_repeats(text, 1)?;
            Some(found.into_iter().flatten().collect::<Vec<usize>>())
        };
        assert_eq!(reversed(false, b"c\nb\nb\na\n"), Some(vec![]));
        assert_eq!(reversed(true, b"c\nb\nb\na\n"), Some(vec![4, 5]));
        assert_eq!(reversed(false, b"c\na\nb\n"), None);
    }

    /// Some lines have one start of the key, and some lines are equal.
    #[test]
    fn long_lines_have_the_order_of_the_whole_keys() {
        let mut rng = Rng::new(SEED);
        let long = |rng: &mut Rng| snelsort_testkit::line(rng, b"abAB .-", 300, 500);
        let fronts: Vec<Vec<u8>> = (0..300).map(|_| long(&mut rng)).collect();
        let lines: Vec<Vec<u8>> = (0..3_000)
            .map(|at| match at % 10 {
                0 => rng.pick(&fronts).clone(),
                1 => [&rng.pick(&fronts)[..], &long(&mut rng)].concat(),
                _ => long(&mut rng),
            })
            .collect();
        let all: Vec<&[u8]> = lines.iter().map(Vec::as_slice).collect();
        for flags in 0..8 {
            let global = Global {
                reverse: flags & 1 != 0,
                ignore_case: true,
                ..Global::default()
            };
            let unique = flags & 2 != 0;
            for keys in [&[][..], &["2"], &["2r", "1"]] {
                let choice = Choice {
                    unique,
                    stable: flags & 4 != 0,
                    ..choice_of(KeyOrder::Bytes, keys, global)
                };
                let order = RunOrder::of(&Run::default(), &choice, b'\n');
                let mut built = lines::build(&all, 1, |line, key| order.append_bytes(line, key));
                let wanted = order.key_positions(&built.strings(), unique, 1);
                for (threads, length) in [(1, STARTS[0]), (4, STARTS[0]), (1, STARTS[1])] {
                    let found = order.positions_by_starts(&all, length, unique, threads);
                    let written = |places: &[u64]| -> Vec<&[u8]> {
                        places.iter().map(|&place| all[place as usize]).collect()
                    };
                    assert!(
                        written(&found) == written(&wanted),
                        "{keys:?}, flags {flags}"
                    );
                }
            }
        }
        let choice = choice_of(KeyOrder::Bytes, &["1"], Global::default());
        let order = RunOrder::of(&Run::default(), &choice, b'\n');
        assert_eq!(order.length_of_starts(&all), Some(STARTS[0]));
    }

    /// The sort of a run reads each line, and the sort of a text with many repeats sorts each
    /// different line once.
    #[test]
    fn a_text_with_many_repeats_has_the_output_of_a_sort_of_each_line() {
        let different = drawn(90);
        let mut rng = Rng::new(SEED);
        let lines: Vec<Vec<u8>> = (0..20_000).map(|_| rng.pick(&different).clone()).collect();
        let text = text(&lines);
        for (name, kind, keys) in CASES {
            for flags in 0..8 {
                let global = Global {
                    reverse: flags & 1 != 0,
                    ..Global::default()
                };
                let unique = flags & 2 != 0;
                let choice = Choice {
                    unique,
                    stable: flags & 4 != 0,
                    ..choice_of(kind, keys, global)
                };
                let order = RunOrder::of(&Run::default(), &choice, b'\n');
                for threads in [1, 4] {
                    let all = lines::split(&text, b'\n', threads);
                    let by_pairs = order.for_pairs(&[&all[..]]);
                    let sort = by_pairs.as_ref().unwrap_or(&order);
                    let positions = sort.positions_of_each(&all, unique, threads);
                    let mut wanted = Vec::new();
                    lines::write_ordered(&mut wanted, &all, &positions, b'\n', threads).unwrap();
                    let found = written(&order, &text, threads);
                    assert!(found == wanted, "{name}, flags {flags}, {threads} threads");
                }
            }
        }
    }

    #[test]
    fn the_sort_of_a_short_end_writes_the_output_of_the_sort_of_the_text() {
        let small: Vec<Vec<u8>> = ["b", "a", "a", "c"].map(Vec::from).to_vec();
        let texts = [
            numbered(&[]),
            numbered(&[(0, "zzzzzzzz")]),
            numbered(&[(1, "zzzzzzzz")]),
            numbered(&[(20_000, "00000000")]),
            numbered(&[(39_999, "00000000")]),
            numbered(&[(39_990, "00000000")]),
            numbered(&[(20_000, "00019999")]),
            text(&small),
            Vec::new(),
        ];
        for order in [Order::Ascending, Order::Descending] {
            for unique in [false, true] {
                let run = whole_line(order, unique);
                for text in &texts {
                    for threads in [1, 8] {
                        let all = lines::split(text, b'\n', threads);
                        let positions = run.positions(&all, unique, threads);
                        let mut sorted = all.clone();
                        sorted.sort_unstable();
                        if order == Order::Descending {
                            sorted.reverse();
                        }
                        if unique {
                            sorted.dedup();
                        }
                        let placed = positions.iter().map(|&place| all[place as usize]);
                        assert!(placed.eq(sorted), "{threads} threads, {unique}, {order:?}");
                        let mut wanted = Vec::new();
                        lines::write_ordered(&mut wanted, &all, &positions, b'\n', threads)
                            .unwrap();
                        let found = written(&run, text, threads);
                        assert_eq!(found, wanted, "{threads} threads, {unique}, {order:?}");
                    }
                }
            }
        }
    }
}
