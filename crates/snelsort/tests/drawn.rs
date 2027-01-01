//! Drawn command lines, compared with the `sort` of uutils by the strict comparison of [`strict`].
//!
//! Each family draws command lines of one theme. The number of a case gives the same case in every
//! run. The last test says that the families reach every option of `snelsort`.

#![cfg(target_os = "linux")]

#[allow(dead_code, reason = "each test program uses a part of the module")]
mod strict;

use std::process::Command;

use snelsort_testkit::Rng;
use strict::{Case, compare_drawn, drawn, locales};

// The values of a line, with a `|` between two values.

const TEXT: &[u8] = b"apple|Apple|APPLE|ape|a pple|banana|BANANA|ban ana|zoo|Zoo|1|10|9|a1|!x|#y\
|~z|\xc3\xa9clair|\xc3\x89clair|e\xcc\x81clair|\xc3\xbcber|uber|\xc3\x84pfel|\xe3\x81\x82\
|\xe6\x97\xa5|\x01\x02|\x7f|a\x80|\xff| x|x ||a-b|a_b|ab";
const WORDS: &[u8] = b"caf\xc3\xa9|cafe\xcc\x81|cafe|cr\xc3\xa8me|creme|no\xc3\xabl|noel\
|\xc3\xb1and\xc3\xba|nandu|a\xc3\xb1o|ano|\xc5\x93uvre|oeuvre|\xd0\xb0|a|\xd0\xb8|\xd1\x8b\
|\xd0\xb5\xd0\xb6|\xd1\x91\xd0\xb6|i|I|\xc4\xb1|\xc4\xb0|i\xcc\x87|istanbul|ISTANBUL\
|\xc4\xb0stanbul|ch|Ch|chile|chao|ll|llama|luna|ss|SS|\xc3\x9f|stra\xc3\x9fe|strasse|\xef\xac\x81\
|fi|\xc2\xb9|1|\xef\xbc\xa1|A|x\x1fy|\x1b[0m|#\xef\xb8\x8f\xe2\x83\xa3|#|\xc2\xad\xcc\x81|\xc2\xad";
const NUMBERS: &[u8] = b"+1|-1|1|007|0009|0|-0|00|1,000|1.000|1,000.5|1.000,5|1.5|.5|5.|,5|-.5|1e3\
| 3|3 |1,5|1,,5|1..5|--1|+-1|0.00000000000000000000000000000000000001|1.9|1,9|2.1|2,1||10|9|100\
|- 1|1234567890123456789012345678901234567890|-1234567890123456789012345678901234567890";
const GENERAL: &[u8] =
    b"nan|NaN|nan(1234)|-nan|+nan|inf|INF|+inf|-inf|infinity|infin|0|-0|+0|000|1\
|-1|+1|10|42|1.5|-1.5|.5|5.|1.23456789012345678901234567890|1e999|-1e999|1e-999|1E5|1e+5|1e|1e+\
|1e5x|1.5e-3|0e0|1e000000000000000000009|1e1000000000000|-1e1000000000000|1e-1000000000000|0X1p0|0XA|0x1p3|0x1P3|-0x1p-1074|0x1.8p1\
|0x1.0000000000000001|0x|0xg|0xfp-2|0x.8p1|a|a1|1a1|--1|1,5|.|";
const SIZES: &[u8] = b"1K|1k|1M|1m|1G|1T|1P|1E|1e|1Z|1Y|1R|1Q|1q|1Ki|1KB|1 B|0K|0|-1K|+1K|1.5K|.5M\
|1.M|K|M||abc|99999999999999999999K|1000000000000000000000000000000000K|1e3K|1024K|1000K|999K|2Q\
|1 KK|1,5K|1.5.7K|0,5M|1023";
const MONTHS: &[u8] = b"Jan|JAN|jan|January|FEB|february|MAR|March|apr|April|May|may|jun|June|jul\
|Jul|aug|August|sep|Sept|oct|Oct|nov|Nov|dec|DEC|janet|Janx|J an|M\xc3\xa4rz|mars|juin|Juil|Okt\
|Dez|dez.|\xc3\xa9|1|";
const VERSIONS: &[u8] = b"1.2|1.10|1.9|01|001|0|~|~~|~1|1~|1~~|a|a~|1.2.3.4.5.6.7.8.9.10|v2.0.1\
|v0.9|1.04|1.4|1_2|1-2|1.2rc1|rc1|10|9|1..2|1...2|2.0.0|2.0.0-1|~beta|\xc3\xa91.2||.001|.01\
|.001.~~";
/// Versions and file names where no number has a zero in front, so the order of `-V` is transitive.
const NAMES: &[u8] = b"a|a1|a10|a2|a1.tar|a1.gz|a1.b2.tar|a.tar|a.b|.tar|..tar|..1|.1|.1.gz|1|10|9|1.tar|10.gz|1.2|1.10\
|1.9.tar.gz|~|a~|a1~|.~|a_1|a-1|a+1|.a1|.a1.gz|b7|b7.7z|12345678901234567890|1234567890123456789.tar";
/// The values that stand between the values of every pool.
const ODD: &[u8] = b"| |  |\t| \t |\x0b|\x0c|\r|x|\xc3\xa9|\xff|\x01|0x|-|+|.|,|\0|Jan|1K|1.5|~";

/// Each order, with the values that suit the order.
const ORDERS: [(&str, &[u8]); 22] = [
    ("", TEXT),
    ("", WORDS),
    ("", NUMBERS),
    ("-n", NUMBERS),
    ("-n", GENERAL),
    ("--numeric-sort", SIZES),
    ("--sort=numeric", NUMBERS),
    ("-g", GENERAL),
    ("-g", NUMBERS),
    ("--general-numeric-sort", GENERAL),
    ("-h", SIZES),
    ("-h", NUMBERS),
    ("--human-numeric-sort", SIZES),
    ("-M", MONTHS),
    ("--month-sort", MONTHS),
    ("-V", VERSIONS),
    ("-V", NAMES),
    ("--version-sort", VERSIONS),
    ("--sort=version", NUMBERS),
    ("-R", TEXT),
    ("--random-sort", WORDS),
    ("--sort=random", TEXT),
];

/// The options without a value that keep a command line valid beside most orders.
const FLAGS: &str = "-b -b -r -r -r -s -s -u -u -u -f -f -z --debug --debug -d -i \
    --ignore-leading-blanks --reverse --stable --unique --ignore-case --zero-terminated \
    --dictionary-order --ignore-nonprinting -bf -ru -rs -zu -fb";

/// The short name of each option that takes a value.
const SHORT: [(&str, char); 5] = [
    ("buffer-size", 'S'),
    ("field-separator", 't'),
    ("key", 'k'),
    ("output", 'o'),
    ("temporary-directory", 'T'),
];

const SEPARATORS: [&str; 11] = [":", ",", "|", "\t", " ", "x", "-", "0", ";", ".", "\\0"];

/// The counts of lines, among them the counts around which the reference changes the steps of a
/// sort.
const COUNTS: [usize; 15] = [0, 1, 2, 3, 4, 5, 8, 12, 19, 20, 21, 40, 60, 120, 400];

/// The builder of one case.
struct Line<'a> {
    rng: &'a mut Rng,
    case: Case,
}

impl<'a> Line<'a> {
    /// `new` starts a command line. Half of the cases have the locale `C`.
    fn new(rng: &'a mut Rng) -> Line<'a> {
        let locale = match rng.chance(50) {
            true => "C".to_string(),
            false => rng.pick(locales()).clone(),
        };
        let case = Case {
            locale,
            piped: rng.chance(50),
            ..Case::default()
        };
        Line { rng, case }
    }

    /// `add` adds each word of `words` as one argument.
    fn add(&mut self, words: &str) {
        let words = words.split_whitespace().map(str::to_string);
        self.case.args.extend(words);
    }

    /// `word` returns one drawn word of `words`.
    fn word<'w>(&mut self, words: &'w str) -> &'w str {
        let words: Vec<&str> = words.split_whitespace().collect();
        self.rng.pick(&words)
    }

    /// `option` adds the option `name` with `value`, in one of the forms of an option.
    fn option(&mut self, name: &str, value: &str) {
        let short = SHORT.iter().find(|(long, _)| *long == name);
        let args = match (self.rng.below(4), short) {
            (0, Some((_, short))) => vec![format!("-{short}{value}")],
            (1, Some((_, short))) => vec![format!("-{short}"), value.to_string()],
            (2, _) => vec![format!("--{name}={value}")],
            _ => vec![format!("--{name}"), value.to_string()],
        };
        self.case.args.extend(args);
    }

    /// `flags` adds up to `most` options without a value.
    fn flags(&mut self, most: usize) {
        for _ in 0..self.rng.below(most + 1) {
            let flag = self.word(FLAGS);
            self.add(flag);
        }
    }

    /// `text` returns `lines` lines. A line holds up to four values, most of them of `values`, with
    /// `join` between two values. The last terminator is sometimes missing.
    fn text(&mut self, values: &[u8], lines: usize, join: &str) -> Vec<u8> {
        let odd: Vec<&[u8]> = ODD.split(|&byte| byte == b'|').collect();
        let values: Vec<&[u8]> = values.split(|&byte| byte == b'|').collect();
        let end = self.case.terminator();
        let mut text = Vec::new();
        for _ in 0..lines {
            for field in 0..=self.rng.below(4) {
                if field > 0 {
                    text.extend_from_slice(join.as_bytes());
                }
                let from = if self.rng.chance(10) { &odd } else { &values };
                text.extend_from_slice(self.rng.pick(from));
            }
            text.push(end);
        }
        if self.rng.chance(20) {
            text.pop();
        }
        text
    }

    /// `file` adds a file.
    fn file(&mut self, name: &str, text: Vec<u8>) {
        self.case.files.push((name.to_string(), text));
    }

    /// `input` adds the lines of one or two files or of standard input.
    fn input(&mut self, values: &[u8], join: &str) {
        let lines = *self.rng.pick(&COUNTS);
        let text = self.text(values, lines, join);
        if self.rng.chance(40) {
            self.case.stdin = text;
            return;
        }
        self.file("a", text);
        self.add("a");
        if self.rng.chance(25) {
            let text = self.text(values, lines / 2, join);
            self.file("b", text);
            self.add("b");
        }
    }

    /// `key` adds one key. A key has up to two positions with letters.
    fn key(&mut self) {
        let position = |rng: &mut Rng, least: usize| {
            let mut text = (1 + rng.below(4)).to_string();
            if rng.chance(35) {
                text += &format!(".{}", least + rng.below(6));
            }
            while rng.chance(30) {
                text.push(char::from(*rng.pick(b"bbdfghiMnnrrRV")));
            }
            text
        };
        if self.rng.chance(12) {
            let (from, to) = (position(self.rng, 0), position(self.rng, 0));
            let to = if self.rng.chance(60) {
                format!(" -{to}")
            } else {
                String::new()
            };
            return self.add(&format!("+{from}{to}"));
        }
        let mut key = position(self.rng, 1);
        if self.rng.chance(55) {
            key += &format!(",{}", position(self.rng, 0));
        }
        self.option("key", &key);
    }

    /// `finish` returns the case. An order of `-R` gets the salt of a file, or for a whole line
    /// sometimes the salt that each program draws.
    fn finish(mut self) -> Case {
        let whole = |arg: &String| arg == "-R" || arg == "--random-sort" || arg == "--sort=random";
        let keyed = |arg: &String| arg.contains('R');
        let is_whole = self.case.args.iter().any(whole);
        let is_keyed = self.case.args.iter().any(|arg| keyed(arg) && !whole(arg));
        if is_whole && !is_keyed && self.rng.chance(25) {
            let plain = "-R --random-sort --sort=random -r -z --reverse --zero-terminated a b";
            let plain = |arg: &String| plain.split(' ').any(|word| word == arg);
            self.case.salted = self.case.args.iter().all(plain);
        }
        if (is_whole || is_keyed) && !self.case.salted {
            self.file("salt", b"thirty-two bytes and some more bytes".to_vec());
            self.case.args.insert(0, "--random-source=salt".to_string());
        }
        self.case
    }
}

/// `orders` draws an order of the whole line, with flags and sometimes a key.
fn orders(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let (order, values) = *line.rng.pick(&ORDERS);
    line.add(order);
    line.flags(3);
    if line.rng.chance(15) {
        line.key();
    }
    line.input(values, " ");
    line.finish()
}

/// `keys` draws one to three keys, with a separator, an order of the whole line and flags.
fn keys(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let (order, values) = *line.rng.pick(&ORDERS);
    if line.rng.chance(35) {
        line.add(order);
    }
    let mut join = " ";
    if line.rng.chance(50) {
        join = *line.rng.pick(&SEPARATORS);
        line.option("field-separator", join);
        if join == "\\0" {
            join = "\0";
        }
    }
    for _ in 0..=line.rng.below(3) {
        line.key();
    }
    line.flags(2);
    if line.rng.chance(10) {
        let versions = ["200112", "200809", "200500", "199209", "+200112", "abc", ""];
        line.case.posix2 = Some(*line.rng.pick(&versions));
    }
    line.input(values, join);
    line.finish()
}

/// `every_locale` draws an order for the words, the numbers and the month names of a locale.
fn every_locale(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    line.case.locale = line.rng.pick(locales()).clone();
    let choices = [
        ("", WORDS),
        ("-f", WORDS),
        ("-n", NUMBERS),
        ("-h", SIZES),
        ("-g", GENERAL),
    ];
    let (order, values) = match line.rng.chance(20) {
        true => ("-M", MONTHS),
        false => *line.rng.pick(&choices),
    };
    line.add(order);
    if line.rng.chance(40) {
        let key = line.word("1 2 1,1 2,2 1f 2n 1M 2h 1.2,1.4 2d");
        line.option("key", key);
    }
    line.flags(2);
    line.input(values, " ");
    line.finish()
}

/// `operands` draws the inputs and the output of a sort, a merge or a check.
fn operands(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let job = line.word(
        "-s -s -s -s -m -m -m --merge -c -c -C --check --check=quiet --check=silent \
         --check=diagnose-first --check-silent",
    );
    line.add(job);
    let (order, values) = *line.rng.pick(&ORDERS[..11]);
    if line.rng.chance(40) {
        line.add(order);
    }
    if line.rng.chance(50) {
        let flag = line.word("-r -s -u -z -ru --reverse --unique");
        line.add(flag);
    }
    let mut names = Vec::new();
    for name in ["a", "b", "sub/c", "+1x"] {
        let lines = *line.rng.pick(&COUNTS);
        let text = line.text(values, lines, " ");
        let end = line.case.terminator();
        let mut pieces: Vec<&[u8]> = text.split_inclusive(|&byte| byte == end).collect();
        if line.rng.chance(75) {
            pieces.sort_unstable();
        }
        let text = pieces.concat();
        line.file(name, text);
        names.push(name);
    }
    let count = line.rng.below(4);
    let more = ["-", "-", "missing", "sub", "/dev/null", "", "a"];
    let chosen: Vec<&str> = (0..=count)
        .map(|_| match line.rng.chance(75) {
            true => *line.rng.pick(&names),
            false => *line.rng.pick(&more),
        })
        .collect();
    line.case.stdin = line.text(values, 7, " ");
    if line.rng.chance(35) {
        let output = *line.rng.pick(&[
            "out",
            "out",
            "a",
            "b",
            "sub",
            "missing/out",
            "/dev/full",
            "/dev/null",
            "",
        ]);
        line.option("output", output);
        if line.rng.chance(15) {
            line.option("output", "out");
        }
        if line.rng.chance(50) {
            line.file("out", b"old bytes\n".to_vec());
        }
    }
    match line.rng.below(10) {
        0 | 1 => {
            let end = if line.rng.chance(80) { "\0" } else { "" };
            let list = chosen.join("\0") + end;
            let from = if line.rng.chance(30) { "-" } else { "list" };
            if from == "-" {
                line.case.stdin = list.clone().into_bytes();
            }
            line.file("list", list.into_bytes());
            line.option("files0-from", from);
            if line.rng.chance(10) {
                line.add("a");
            }
        }
        2 => {
            line.add("-- -n");
            line.case
                .args
                .extend(chosen.iter().map(|name| (*name).to_string()));
            line.file("-n", b"2\n1\n".to_vec());
        }
        _ => line
            .case
            .args
            .extend(chosen.iter().map(|name| (*name).to_string())),
    }
    line.finish()
}

/// `sized` draws a sort, a merge or a check of `least` to `most` bytes, with limits of memory, of
/// threads and of open files, and with a compress program.
fn sized(rng: &mut Rng, folders: &str, least: usize, most: usize) -> Case {
    let mut line = Line::new(rng);
    let (order, values) = *line.rng.pick(&ORDERS);
    line.add(order);
    if line.rng.chance(35) {
        let flag = line.word("-r -s -u -z -b --debug");
        line.add(flag);
    }
    if line.rng.chance(25) {
        line.key();
    }
    if line.rng.chance(75) {
        let size = line.word("1 32 1K 64K 64K 100K 100K 256K 1M 2b 10%");
        line.option("buffer-size", size);
    }
    if line.rng.chance(50) {
        // Every merge writes the marks of `--debug` as lines, so small batches make huge files.
        let marked = line.case.args.iter().any(|arg| arg == "--debug");
        let batch = line.word(if marked {
            "16 1000000"
        } else {
            "2 2 3 7 16 1000000"
        });
        line.option("batch-size", batch);
    }
    if line.rng.chance(50) {
        let threads = line.word("1 2 3 8 256");
        line.option("parallel", threads);
    }
    let folder = line.word(folders);
    if folder != "default" {
        line.option("temporary-directory", folder);
    }
    line.file("tmp/", Vec::new());
    if line.rng.chance(25) {
        let program = line.word("gzip ./through ./through ./fails no-such-program");
        line.option("compress-program", program);
        line.file("through", b"#!/bin/sh\nexec cat\n".to_vec());
        line.file("fails", b"#!/bin/sh\ncat\nexit 3\n".to_vec());
    }
    let files = match line.rng.below(10) {
        0..4 => {
            line.add("-m");
            *line.rng.pick(&[1, 2, 3, 5, 9, 20, 40])
        }
        4 => {
            line.add("-c");
            1
        }
        _ => 1 + line.rng.below(3),
    };
    let bytes = least + line.rng.below(most - least);
    for file in 0..files {
        let mut text = Vec::new();
        while text.len() < bytes / files {
            if line.rng.chance(2) {
                // A line longer than a buffer.
                let long = line.rng.below(most / 4);
                text.extend(std::iter::repeat_n(b'l', long));
            }
            text.extend(line.text(values, 50, " "));
        }
        let name = format!("f{file}");
        line.add(&name);
        line.file(&name, text);
    }
    line.finish()
}

/// `spills` draws a sort of up to 600 KiB.
fn spills(rng: &mut Rng) -> Case {
    sized(rng, "default default . tmp tmp/ ./tmp", 1024, 600 * 1024)
}

/// `missing_folder` draws a sort whose folder for temporary files is not there.
fn missing_folder(rng: &mut Rng) -> Case {
    sized(rng, "none none none/deeper f0", 1024, 300 * 1024)
}

/// `cuts` draws inputs that end near the edge of a read of the reference: the bytes of one, two or
/// three buffers of `-S`, and a few bytes more or less. A file without the last terminator, an
/// empty file, an order that is not transitive and a missing folder of `-T` all show where a read
/// ended.
fn cuts(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let (size, room) = *line.rng.pick(&[
        ("4K", 4_096),
        ("8K", 8_192),
        ("64K", 65_536),
        ("65537b", 65_537),
    ]);
    line.option("buffer-size", size);
    let circles: &[u8] = b" .001|  .01|  .001.~~|.01|1.2|1.10|x";
    let numbers: &[u8] = b"2|1K|10|1e3|1.9|1,9|2,0|-1|x|0";
    let orders = [
        ("", TEXT),
        ("-V", circles),
        ("-V -b", circles),
        ("-n -k2", numbers),
        ("-n -k1,1", numbers),
        ("-g", GENERAL),
    ];
    let (order, values) = *line.rng.pick(&orders);
    line.add(order);
    if line.rng.chance(60) {
        let flag = line.word("-u -u -s -r -z");
        line.add(flag);
    }
    if line.rng.chance(50) {
        line.add("-T none");
    }
    let near = line.rng.below(9);
    let whole = (room * (1 + line.rng.below(3)) + near).saturating_sub(4);
    let end = line.case.terminator();
    let files = 1 + line.rng.below(3);
    for file in 0..files {
        let bytes = if file + 1 == files {
            whole - whole / files * file
        } else {
            whole / files
        };
        let mut text = Vec::new();
        while text.len() < bytes {
            text.extend(line.text(values, 1, " "));
            if text.last() != Some(&end) {
                text.push(end);
            }
        }
        text.truncate(bytes);
        if line.rng.chance(60) {
            text.pop();
            text.push(end);
        }
        let name = format!("f{file}");
        line.add(&name);
        line.file(&name, text);
        if line.rng.chance(15) {
            line.add("empty");
            line.file("empty", Vec::new());
        }
    }
    line.finish()
}

/// The counts of lines near which `snelsort` or the reference changes the steps of a sort: an
/// insertion, a chunk of a stable sort, the lines of a thread, the buckets and the blocks of a
/// merge.
const LIMITS: [usize; 12] = [
    1_999, 2_001, 4_095, 4_097, 5_001, 8_191, 8_193, 16_383, 16_385, 33_000, 70_000, 120_000,
];

/// `limits` draws many short lines: random, ordered, reversed or nearly ordered, with few or many
/// equal lines, and with a common start of zero to thirty bytes. Some lines are a part of the start
/// with up to two zero bytes, because the sort in memory reads eight bytes at a time.
fn limits(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let order = line.word("plain plain -n -g -h -V -f -R -k2 -k2n -k2,2 -bk2f -dk1 -nk2 -Vk2 -t:");
    if order != "plain" {
        line.add(order);
    }
    if line.rng.chance(60) {
        let flag = line.word("-r -s -u -u -c -m -rs -ru");
        line.add(flag);
    }
    if line.rng.chance(60) {
        let threads = line.word("1 2 3 8");
        line.option("parallel", threads);
    }
    let count = *line.rng.pick(&LIMITS) + line.rng.below(3);
    let start = "the same start of all lines   "[..line.rng.below(31)].to_string();
    let values = *line.rng.pick(&[3, 100, count, 1_000_000_000]);
    let shape = line.rng.below(5);
    let mut numbers: Vec<usize> = (0..count).map(|_| line.rng.below(values)).collect();
    if shape > 1 {
        numbers.sort_unstable();
    }
    if shape == 3 {
        numbers.reverse();
    }
    if shape == 4 {
        for _ in 0..8 {
            let (one, two) = (line.rng.below(count), line.rng.below(count));
            numbers.swap(one, two);
        }
    }
    let wide = line.rng.chance(50);
    let short = *line.rng.pick(&[0, 0, 5, 40]);
    let mut text = Vec::new();
    for number in numbers {
        let field = number % 97;
        let part = "\0\0".split_at(line.rng.below(3)).0;
        let written = match wide {
            _ if line.rng.chance(short) => format!("{}{part}\n", &start[..start.len() / 8 * 8]),
            true => format!("{start}{number:09} {field}\n"),
            false => format!("{start}{number} {field}\n"),
        };
        text.extend_from_slice(written.as_bytes());
    }
    line.add("a");
    line.file("a", text);
    line.finish()
}

/// The arguments that the programs refuse, and the arguments near them that the programs take. A
/// `|` stands between two arguments, and a space between two entries is a line break here.
const REFUSED: &str = "\
-k -k|0 -k|0.1 -k|1,0 -k|1.0 -k|1,1.0 -k|1. -k|1, -k|,2 -k|.2 -k| -k|1x -k|x1 -k|1,1x -k|1n2 -k|1nV \
-k|1dn -k|1Mn -k|1hg -k|1Rn -k|1,-1 -k|1..2 -k|18446744073709551616 -k|99999999999999999999999,1 \
-k|1,2,3 -k|1e2 -k-1 -k|-1 -k|+1 -k1x --key=0 --key= --key -k|1in -k|1,1.0 -k|1.3,1.1 -k|2,1 \
-t -t| -t|ab -t|\\n -t|\\ -t|:: -t|é -t|日 --field-separator=ab --field-separator -t|-x \
-S -S|x -S|1x -S|1p -S|1B -S|b -S|1e -S|% -S|1.5K -S|.5 -S|100f -S|0x123% -S|99999999999999999999999 \
-S|18446744073709551616 -S|50%% -S|-1 -S|0 -S|1Q -S|1R -S|007 -S|0x10 -S| --buffer-size=-1 \
--parallel --parallel|0 --parallel|x --parallel=-1 --parallel|1.5 --parallel|+2 --parallel=64 \
--parallel|18446744073709551616 --parallel= \
--batch-size --batch-size|0 --batch-size|1 --batch-size=-1 --batch-size|x --batch-size|2K \
--batch-size|18446744073709551616 --batch-size=100000000 --batch-size|-2 --batch-size= \
--sort --sort= --sort=bad --sort=numeri --sort=vers --sort=h --sort=n --sort=NUMERIC --sort=month, \
--check=x --check= --check=q --check=s --check=diag -c=x -C=x -cquiet -ck \
--rev --rever --stabl --numeri --zero --debu --color --colour --unknown-option --nope -y -Z --h --v \
--s --re --che --check- --i --ignore- --n --t --b --o=x ---- --debug=x --rev=x --stable=1 -1 -nq -Vk \
-n|-g -n|-M -h|-g -n|-V -M|-g -d|-n -i|-n -n|-R -g|-R -V|-R -d|-V -fnd|-i -c|-C -m|-c -m|-C \
--check=quiet|-C -c|-o|out -C|-o|out --check|--output|out -c|b -C|b -m|-c|-o|out \
-o|out|-o|out -o|out|-o|other -k|1|-k|1x -t|x|-t|ab -t|:|-t|, -S|1K|-S|x --batch-size|3|--batch-size|x \
--files0-from=nope --files0-from=a|b --files0-from --files0-from= --files0-from=. \
--random-source --random-source=nope|-R --random-source=short|-R --random-source=.|-R \
--compress-program --compress-program= -T -T| -o -o| +1x +x|-1 +1|-2. +1.|-1 +0|-0 \
nope . a|nope nope|a a|. -m|a|nope -m|nope|a -m|.";

/// `refusals` draws one or two refused options among valid options.
fn refusals(rng: &mut Rng) -> Case {
    let mut line = Line::new(rng);
    let mut groups: Vec<Vec<String>> = Vec::new();
    for _ in 0..=usize::from(line.rng.chance(30)) {
        let refused = line.word(REFUSED);
        groups.push(refused.split('|').map(str::to_string).collect());
    }
    for _ in 0..line.rng.below(3) {
        let flag = line.word("-r -s -u -b -f -n -V -z -t: -k1 --debug --parallel=2 a");
        groups.push(vec![flag.to_string()]);
    }
    if line.rng.chance(50) {
        groups.reverse();
    }
    line.case.args = groups.concat();
    line.case.stdin = b"b 2\na 1\n".to_vec();
    line.file(
        "a",
        b"beta 2:x\nAlpha 10:x\n  gamma 3:y\nDELTA 1:z\n\n".to_vec(),
    );
    line.file("b", b"1:9:one\n22:8:two\n".to_vec());
    line.file("short", b"salt".to_vec());
    match line
        .case
        .args
        .iter()
        .any(|arg| arg.starts_with("--random-source"))
    {
        true => line.case,
        false => line.finish(),
    }
}

/// `ordered` draws a command of another family, and runs the command on the output of the command:
/// a sort of ordered lines, with each line twice, in the opposite order and with a line out of
/// order, a check and a merge.
fn ordered(rng: &mut Rng) -> Case {
    let draws: [fn(&mut Rng) -> Case; 3] = [orders, keys, every_locale];
    let mut case = rng.pick(&draws)(rng);
    if case.salted {
        return case;
    }
    let is_input = |arg: &String| arg == "-" || case.files.iter().any(|(name, _)| name == arg);
    let quoted = |arg: &String| format!("'{}'", arg.replace('\'', r"'\''"));
    let whole: Vec<String> = case.args.iter().map(quoted).collect();
    let options = case.args.iter().filter(|arg| !is_input(arg));
    let options: Vec<String> = options.map(quoted).collect();
    let mut script = format!("S {} > o; echo $?\n", whole.join(" "));
    script += "cat o o > twice; tac o > back; { cat o; head -n 1 o; } > nearly\n";
    for form in [
        "o",
        "-u o",
        "-s o",
        "-u -r o",
        "-c o",
        "-c -u o",
        "-C -r o",
        "-m o o",
        "-m -u o o",
    ] {
        script += &format!("S {} {form}; echo $?\n", options.join(" "));
    }
    for form in [
        "twice",
        "-u twice",
        "back",
        "-s back",
        "-c back",
        "nearly",
        "-u nearly",
    ] {
        script += &format!("S {} {form}; echo $?\n", options.join(" "));
    }
    case.script = Some(script);
    case
}

/// The name of a family, the count of cases, and the draw.
type Family = (&'static str, usize, fn(&mut Rng) -> Case);

const FAMILIES: [Family; 10] = [
    ("orders", 500, orders),
    ("keys", 600, keys),
    ("locales", 300, every_locale),
    ("ordered", 120, ordered),
    ("operands", 500, operands),
    ("spills", 200, spills),
    ("missing folder", 60, missing_folder),
    ("cuts", 500, cuts),
    ("limits", 200, limits),
    ("refusals", 700, refusals),
];

/// `answers_like_uutils` compares the cases of the family `name`, `times` as many as the table
/// says.
fn answers_like_uutils(name: &str, times: usize) {
    let family = FAMILIES.iter().find(|family| family.0 == name);
    let &(name, count, draw) = family.expect("a name of FAMILIES");
    compare_drawn(name, count * times, draw);
}

#[test]
fn an_order_answers_like_uutils() {
    answers_like_uutils("orders", 1);
}

#[test]
fn a_key_answers_like_uutils() {
    answers_like_uutils("keys", 1);
}

#[test]
fn a_locale_answers_like_uutils() {
    answers_like_uutils("locales", 1);
}

#[test]
fn an_ordered_input_answers_like_uutils() {
    answers_like_uutils("ordered", 1);
}

#[test]
fn an_input_and_an_output_answer_like_uutils() {
    answers_like_uutils("operands", 1);
}

#[test]
fn a_sort_with_temporary_files_answers_like_uutils() {
    answers_like_uutils("spills", 1);
}

#[test]
fn a_missing_folder_of_temporary_files_answers_like_uutils() {
    answers_like_uutils("missing folder", 1);
}

#[test]
fn an_input_near_the_edge_of_a_read_answers_like_uutils() {
    answers_like_uutils("cuts", 1);
}

#[test]
fn a_count_of_lines_near_a_limit_answers_like_uutils() {
    answers_like_uutils("limits", 1);
}

#[test]
fn a_refused_command_line_answers_like_uutils() {
    answers_like_uutils("refusals", 1);
}

#[test]
#[ignore = "thirty times the cases of every family take many minutes"]
fn many_more_cases_answer_like_uutils() {
    for (name, _, _) in FAMILIES {
        answers_like_uutils(name, 30);
    }
}

/// The threads of a run decide the order of the steps, and never the answer.
#[test]
fn eight_threads_give_the_same_answer_in_every_run() {
    for index in 0..20 {
        let mut case = drawn("spills", index, spills);
        case.args.insert(0, "--parallel=8".to_string());
        compare_drawn(&format!("run of case {index}"), 6, |_| case.clone());
    }
}

/// Each option that the help screen of `snelsort` names stands in a drawn command line.
#[test]
fn the_families_reach_every_option() {
    let help = Command::new(env!("CARGO_BIN_EXE_snelsort"))
        .arg("--help")
        .output();
    let help = String::from_utf8(help.expect("the help").stdout).expect("a text");
    let words = help.split(|byte: char| !byte.is_ascii_alphanumeric() && byte != '-');
    let options: Vec<&str> = words
        .filter(|word| word.starts_with('-') && word.len() > 1)
        .collect();
    assert!(options.len() > 40, "the help names {options:?}");
    let lines = FAMILIES.iter().flat_map(|&(name, count, draw)| {
        (0..count).flat_map(move |index| drawn(name, index, draw).args)
    });
    let args: Vec<String> = lines.collect();
    for option in options {
        let used = args.iter().any(|arg| {
            arg == option
                || arg
                    .strip_prefix(option)
                    .is_some_and(|rest| rest.starts_with('=') || option.len() == 2)
        });
        // The texts of the two screens differ on purpose.
        let screen = ["--help", "--version"].contains(&option);
        assert!(used || screen, "no family draws {option}");
    }
}
