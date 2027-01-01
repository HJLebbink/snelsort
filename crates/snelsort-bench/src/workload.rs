//! The workloads of the benchmark: the options of `sort` and the input of each workload.
//!
//! Every option of uutils `sort` that changes what a run does is part of a workload,
//! because design decision D30 gives every option the same standing. `--parallel` is
//! a setting of the run (`--threads`), `--sort=WORD` is another name of an order,
//! and `--help` and `--version` sort nothing.

use snelsort_testkit::{Rng, line};

/// The count of files a workload of several inputs holds.
pub(crate) const PARTS: usize = 8;

/// The lines of the input of `tiny`, `tiny-numeric` and `tiny-fields`: about the count of lines
/// of a script that sorts the output of another command.
const TINY_LINES: usize = 16;

/// Runs whose mean is the time of a row of `tiny`, `tiny-numeric` and `tiny-fields`.
const TINY_RUNS: u32 = 200;

/// Lines of the input of `small`.
const SMALL_LINES: usize = 2_000;

/// Runs whose mean is the time of a row of `small`. The input is long enough that
/// fewer runs already tell one row from the next.
const SMALL_RUNS: u32 = 50;

/// What the lines of an input look like.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Input {
    /// Lower case letters, digits and blanks.
    Text,
    /// Paths that share a long prefix.
    Paths,
    /// Text with accents and with letters of three scripts in UTF-8.
    Accents,
    /// A thousand words, each many times.
    Words,
    /// Whole and decimal numbers of both signs.
    Numbers,
    /// Numbers with an exponent.
    Floats,
    /// Numbers with a size suffix, such as `3.5G`.
    Sizes,
    /// A month name, then text.
    Months,
    /// Package names with version numbers.
    Versions,
    /// Text of upper and lower case letters.
    MixedCase,
    /// Letters between punctuation marks.
    Punctuation,
    /// Text that holds control bytes.
    Controls,
    /// Text after blanks and tabs.
    Blanks,
    /// Three fields with commas between: a name, a number and text.
    Records,
    /// Three fields with runs of blanks between.
    Columns,
    /// Text whose lines end with a zero byte.
    ZeroText,
}

/// How the input reaches `sort`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Layout {
    /// One file in the order of the draw.
    Whole,
    /// One file that uutils sorted first.
    Sorted,
    /// A file as of [`Layout::Sorted`], with one line out of order at the end.
    NearlySorted,
    /// [`PARTS`] files that uutils sorted first, all named on the command line.
    SortedParts,
    /// [`PARTS`] files whose names stand in the list file of `{list}`.
    ListedParts,
}

/// How the runs of one program on one input give the time of the input in a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Timing {
    /// The fastest of the `--rounds` timed runs counts.
    Fastest,
    /// The mean of `runs` timed runs counts. One clock reading of a process of a millisecond
    /// says little, so such a row takes the mean of many runs.
    Mean(u32),
}

impl Timing {
    /// `runs` returns the count of timed runs each program makes on one input, where
    /// `rounds` is the count `--rounds` gives.
    pub(crate) fn runs(self, rounds: u32) -> u32 {
        match self {
            Timing::Fastest => rounds,
            Timing::Mean(runs) => runs,
        }
    }

    /// `total` returns the time of one program for one input, from the times of the runs.
    pub(crate) fn total(self, runs: &[f64]) -> f64 {
        match self {
            Timing::Fastest => runs.iter().copied().fold(f64::INFINITY, f64::min),
            Timing::Mean(count) => runs.iter().copied().sum::<f64>() / f64::from(count),
        }
    }
}

/// One workload. The words `{random}`, `{tmp}`, `{out}` and `{list}` in `options`
/// stand for the random source file, the folder for temporary files, the output
/// file and the list of input files of a run.
#[derive(Debug)]
pub(crate) struct Workload {
    pub(crate) name: &'static str,
    pub(crate) options: &'static [&'static str],
    pub(crate) input: Input,
    pub(crate) layout: Layout,
    /// The lines of one input, or None for the count `--lines` gives.
    pub(crate) lines: Option<usize>,
    /// How the runs of a program give the time of a row.
    pub(crate) timing: Timing,
}

/// `whole` returns the workload that reads one unsorted file and has to write the
/// bytes of uutils.
const fn whole(name: &'static str, options: &'static [&'static str], input: Input) -> Workload {
    laid_out(name, options, input, Layout::Whole)
}

/// `laid_out` is [`whole`] for a workload whose input has another [`Layout`].
const fn laid_out(
    name: &'static str,
    options: &'static [&'static str],
    input: Input,
    layout: Layout,
) -> Workload {
    Workload {
        name,
        options,
        input,
        layout,
        lines: None,
        timing: Timing::Fastest,
    }
}

/// `few_lines` is [`whole`] for a workload of a short input, whose time is the mean of
/// `runs` runs each program makes on an input of `lines` lines.
const fn few_lines(
    name: &'static str,
    options: &'static [&'static str],
    input: Input,
    lines: usize,
    runs: u32,
) -> Workload {
    Workload {
        name,
        options,
        input,
        layout: Layout::Whole,
        lines: Some(lines),
        timing: Timing::Mean(runs),
    }
}

impl Workload {
    /// `line_count` returns the count of lines of one input: the count of the workload, or
    /// `asked`, the count of `--lines`.
    pub(crate) fn line_count(&self, asked: usize) -> usize {
        self.lines.unwrap_or(asked)
    }
}

/// The workloads, in the order of a run.
pub(crate) const WORKLOADS: &[Workload] = &[
    whole("plain", &[], Input::Text),
    whole("reverse", &["-r"], Input::Text),
    whole("paths", &[], Input::Paths),
    whole("accents", &[], Input::Accents),
    laid_out("sorted", &[], Input::Text, Layout::Sorted),
    laid_out("nearly-sorted", &[], Input::Text, Layout::NearlySorted),
    whole("unique", &["-u"], Input::Words),
    laid_out("unique-sorted", &["-u"], Input::Words, Layout::Sorted),
    whole("numeric", &["-n"], Input::Numbers),
    whole("general-numeric", &["-g"], Input::Floats),
    whole("human-numeric", &["-h"], Input::Sizes),
    whole("month", &["-M"], Input::Months),
    whole("version", &["-V"], Input::Versions),
    whole("random", &["-R", "--random-source={random}"], Input::Words),
    whole(
        "random-ignore-case",
        &["-R", "-f", "--random-source={random}"],
        Input::MixedCase,
    ),
    whole("ignore-case", &["-f"], Input::MixedCase),
    whole("dictionary", &["-d"], Input::Punctuation),
    whole("ignore-nonprinting", &["-i"], Input::Controls),
    whole("leading-blanks", &["-b"], Input::Blanks),
    whole(
        "fields",
        &["-t", ",", "-k", "2,2n", "-k", "1,1"],
        Input::Records,
    ),
    whole("blank-fields", &["-k", "2"], Input::Columns),
    // `-n` of the command compares the whole lines as numbers in front of the key.
    whole(
        "numeric-with-key",
        &["-n", "-t", ",", "-k", "2"],
        Input::Records,
    ),
    // The fields hold numbers with and without zeros in front, such as `x05` and `x5`.
    whole("version-with-key", &["-k", "2V"], Input::Columns),
    whole("stable", &["-s", "-t", ",", "-k", "1,1"], Input::Records),
    whole("zero-terminated", &["-z"], Input::ZeroText),
    laid_out("merge", &["-m"], Input::Text, Layout::SortedParts),
    // Under a locale, the reference compares two texts of `-b` or `-k` without a sort key.
    laid_out(
        "merge-with-keys",
        &["-m", "-t", ",", "-k", "1,1", "-k", "2"],
        Input::Records,
        Layout::SortedParts,
    ),
    laid_out("check", &["-c"], Input::Text, Layout::Sorted),
    laid_out(
        "check-blanks",
        &["-c", "-b"],
        Input::Accents,
        Layout::Sorted,
    ),
    laid_out("check-quiet", &["-C"], Input::Text, Layout::Sorted),
    whole("debug", &["--debug", "-n"], Input::Numbers),
    laid_out(
        "files0-from",
        &["--files0-from={list}"],
        Input::Text,
        Layout::ListedParts,
    ),
    whole("output", &["-o", "{out}"], Input::Text),
    whole("external", &["-S", "1M", "-T", "{tmp}"], Input::Text),
    whole(
        "external-batch",
        &["-S", "1M", "--batch-size=4", "-T", "{tmp}"],
        Input::Text,
    ),
    whole(
        "external-compressed",
        &["-S", "1M", "--compress-program=gzip", "-T", "{tmp}"],
        Input::Text,
    ),
    // The short inputs of a script. Most of the time of such a run passes in front of the
    // first read, so the rows weigh the start of a run. Each row keeps the kind of input of
    // the workload with the same order.
    few_lines("tiny", &[], Input::Text, TINY_LINES, TINY_RUNS),
    few_lines("small", &[], Input::Text, SMALL_LINES, SMALL_RUNS),
    few_lines(
        "tiny-numeric",
        &["-n"],
        Input::Numbers,
        TINY_LINES,
        TINY_RUNS,
    ),
    few_lines(
        "tiny-fields",
        &["-t", ",", "-k", "2,2"],
        Input::Records,
        TINY_LINES,
        TINY_RUNS,
    ),
];

impl Input {
    /// `terminator` returns the byte that ends a line of the input.
    pub(crate) fn terminator(self) -> u8 {
        match self {
            Input::ZeroText => 0,
            Input::Text
            | Input::Paths
            | Input::Accents
            | Input::Words
            | Input::Numbers
            | Input::Floats
            | Input::Sizes
            | Input::Months
            | Input::Versions
            | Input::MixedCase
            | Input::Punctuation
            | Input::Controls
            | Input::Blanks
            | Input::Records
            | Input::Columns => b'\n',
        }
    }

    /// `lines` returns `count` drawn lines of the input.
    pub(crate) fn lines(self, count: usize, rng: &mut Rng) -> Vec<u8> {
        const SMALL: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
        const BOTH: &[u8] = b"aAbBcCdDeEfFgGhHiIjJkKlLmM";
        const LETTERS: [&str; 12] = ["é", "ü", "ß", "ñ", "ç", "ø", "å", "É", "“", "€", "ж", "漢"];
        const MARKS: &[u8] = b"ab.,;:!?-_()[]{}'\"*&%$#@cd";
        const CONTROLS: &[u8] = b"abcdefgh\x01\x02\x03\x04\x05\x06\x1b\x7f";
        const MONTHS: [&str; 12] = [
            "Jan", "FEB", "mar", "Apr", "MAY", "jun", "Jul", "AUG", "sep", "Oct", "NOV", "dec",
        ];
        const SUFFIXES: [&str; 5] = ["", "K", "M", "G", "T"];

        let vocabulary: Vec<Vec<u8>> = (0..1000).map(|_| line(rng, SMALL, 3, 12)).collect();
        let mut out = Vec::with_capacity(count * 32);
        for _ in 0..count {
            match self {
                Input::Text | Input::ZeroText => {
                    out.extend(line(rng, SMALL, 1, 12));
                    out.push(b' ');
                    out.extend(line(rng, SMALL, 0, 24));
                }
                Input::Paths => {
                    let shard = rng.below(8);
                    out.extend(format!("/var/lib/project/data/2026/shard-{shard}/").bytes());
                    out.extend(line(rng, SMALL, 8, 16));
                }
                Input::Accents => {
                    for _ in 0..=rng.below(4) {
                        out.extend(line(rng, SMALL, 1, 8));
                        if rng.below(3) == 0 {
                            out.extend(rng.pick(&LETTERS).bytes());
                        }
                    }
                }
                Input::Words => out.extend(rng.pick(&vocabulary)),
                Input::Numbers => {
                    let sign = if rng.below(4) == 0 { "-" } else { "" };
                    let whole = rng.below(1_000_000_000);
                    out.extend(format!("{sign}{whole}").bytes());
                    if rng.below(3) == 0 {
                        out.extend(format!(".{:02}", rng.below(100)).bytes());
                    }
                }
                Input::Floats => {
                    let sign = if rng.below(4) == 0 { "-" } else { "" };
                    let (whole, part) = (rng.below(10), rng.below(1_000_000));
                    let exponent = rng.below(61) as i64 - 30;
                    out.extend(format!("{sign}{whole}.{part:06}e{exponent}").bytes());
                }
                Input::Sizes => {
                    let (whole, tenth) = (1 + rng.below(999), rng.below(10));
                    let suffix = rng.pick(&SUFFIXES);
                    out.extend(format!("{whole}.{tenth}{suffix}").bytes());
                }
                Input::Months => {
                    out.extend(rng.pick(&MONTHS).bytes());
                    out.push(b' ');
                    out.extend(line(rng, SMALL, 1, 16));
                }
                Input::Versions => {
                    let (package, major) = (rng.below(20), rng.below(10));
                    let (minor, patch) = (rng.below(100), rng.below(1000));
                    out.extend(format!("pkg{package}-{major}.{minor}.{patch}").bytes());
                    if rng.below(2) == 0 {
                        out.extend(b".tar.gz");
                    }
                }
                Input::MixedCase => out.extend(line(rng, BOTH, 1, 32)),
                Input::Punctuation => out.extend(line(rng, MARKS, 1, 32)),
                Input::Controls => out.extend(line(rng, CONTROLS, 1, 32)),
                Input::Blanks => {
                    out.extend(line(rng, b" \t", 0, 8));
                    out.extend(line(rng, SMALL, 1, 24));
                }
                Input::Records => {
                    let (name, number) = (rng.below(200), rng.below(100_000));
                    out.extend(format!("name{name},{number},").bytes());
                    out.extend(line(rng, SMALL, 1, 16));
                }
                Input::Columns => {
                    out.extend(rng.pick(&vocabulary));
                    out.extend(line(rng, b" ", 1, 4));
                    out.extend(line(rng, SMALL, 1, 12));
                    out.extend(line(rng, b" ", 1, 4));
                    out.extend(line(rng, SMALL, 1, 12));
                }
            }
            out.push(self.terminator());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use snelsort_testkit::SEED;

    /// The options of uutils `sort` that change what a run does.
    const OPTIONS: [&str; 27] = [
        "-b",
        "-d",
        "-f",
        "-g",
        "-i",
        "-M",
        "-h",
        "-n",
        "-R",
        "--random-source",
        "-r",
        "-V",
        "--batch-size",
        "-c",
        "-C",
        "--compress-program",
        "--debug",
        "--files0-from",
        "-k",
        "-m",
        "-o",
        "-s",
        "-S",
        "-t",
        "-T",
        "-u",
        "-z",
    ];

    #[test]
    fn every_option_is_part_of_a_workload() {
        for option in OPTIONS {
            let named = |word: &&str| {
                *word == option
                    || word
                        .strip_prefix(option)
                        .is_some_and(|rest| rest.starts_with('='))
            };
            assert!(
                WORKLOADS
                    .iter()
                    .any(|workload| workload.options.iter().any(named)),
                "no workload runs {option}"
            );
        }
    }

    #[test]
    fn every_workload_has_a_name_of_its_own() {
        let names: BTreeSet<&str> = WORKLOADS.iter().map(|workload| workload.name).collect();
        assert_eq!(names.len(), WORKLOADS.len());
    }

    /// The four short workloads, by the name `--list` prints.
    const SHORT: [&str; 4] = ["tiny", "small", "tiny-numeric", "tiny-fields"];

    /// `short` returns the workload `name`.
    fn short(name: &str) -> &'static Workload {
        WORKLOADS
            .iter()
            .find(|workload| workload.name == name)
            .unwrap_or_else(|| panic!("no workload named {name}"))
    }

    #[test]
    fn the_short_workloads_read_the_input_of_the_workload_whose_order_they_take() {
        for name in SHORT {
            let workload = short(name);
            assert!(
                matches!(workload.layout, Layout::Whole),
                "{name} reads another layout than `plain`"
            );
        }
        for name in ["tiny", "small"] {
            assert!(
                matches!(short(name).input, Input::Text),
                "{name} reads another input than `plain`"
            );
        }
        assert!(matches!(short("tiny-numeric").input, Input::Numbers));
        assert!(matches!(short("tiny-fields").input, Input::Records));
        let options = |name: &str| short(name).options;
        assert!(options("tiny").is_empty());
        assert!(options("small").is_empty());
        assert_eq!(options("tiny-numeric"), &["-n"]);
        assert_eq!(options("tiny-fields"), &["-t", ",", "-k", "2,2"]);
    }

    #[test]
    fn a_short_input_holds_the_lines_and_the_runs_of_its_own_kind() {
        for name in ["tiny", "tiny-numeric", "tiny-fields"] {
            let workload = short(name);
            assert_eq!(workload.line_count(1_000_000), TINY_LINES, "{name}");
            assert_eq!(workload.timing, Timing::Mean(TINY_RUNS), "{name}");
        }
        let small = short("small");
        assert_eq!(small.line_count(1_000_000), SMALL_LINES);
        assert_eq!(small.timing, Timing::Mean(SMALL_RUNS));
        let runs = |name: &str| short(name).timing.runs(0);
        assert!(
            runs("tiny") > runs("small") && runs("small") > 1,
            "the shorter the input, the more runs its row needs"
        );
    }

    #[test]
    fn a_workload_that_names_no_counts_takes_the_ones_the_run_asks_for() {
        let plain = short("plain");
        assert_eq!(plain.line_count(4096), 4096);
        assert_eq!(plain.timing.runs(5), 5);
        assert_eq!(short("tiny").timing.runs(5), TINY_RUNS);
    }

    #[test]
    fn a_fastest_row_takes_the_least_run_and_a_mean_row_the_mean() {
        let runs = [4.0, 1.0, 3.0];
        assert_eq!(Timing::Fastest.total(&runs), 1.0);
        assert_eq!(Timing::Mean(3).total(&runs), 8.0 / 3.0);
        assert_eq!(Timing::Fastest.total(&[]), f64::INFINITY);
        assert_eq!(Timing::Mean(4).total(&[1.0, 1.0]), 0.5);
    }

    #[test]
    fn one_seed_draws_one_input() {
        for workload in WORKLOADS {
            let draw = || workload.input.lines(100, &mut Rng::new(SEED));
            let lines = draw();
            assert_eq!(lines, draw(), "seed {SEED:#x}");
            let ends = lines
                .iter()
                .filter(|&&byte| byte == workload.input.terminator())
                .count();
            assert_eq!(ends, 100, "{}, seed {SEED:#x}", workload.name);
        }
    }
}
