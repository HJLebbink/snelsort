//! Named cases as lines of the shell, compared with the `sort` of uutils by the strict comparison
//! of [`strict`]. The lines cover what the command lines of `drawn.rs` do not: streams that close,
//! signals, rights of files, names that need quotes, and the variables of the environment.
//!
//! In a line, `S` runs `snelsort` or the reference. The bytes that the shell writes, the status of
//! the shell and the files of the folder are the answer.

#![cfg(target_os = "linux")]

#[allow(dead_code, reason = "each test program uses a part of the module")]
mod strict;

use std::process::Command;

use snelsort_testkit::reference::uutils;
use strict::compare_lines;

/// The files that every line finds: two short texts, an empty file, numbers, words, a file of
/// 1,200,000 bytes, and a folder.
const FILES: &str = r#"
printf 'd\nb' > a; printf 'c\na\n' > b; : > e; printf '10\n9\n-1\n1,5\n1.5\n1e3\n' > n
printf 'z\n\303\251\ne\nE\n\303\211\na-b\nab\n' > w; seq 1000000 1149999 > big; mkdir d
"#;

#[test]
fn an_input_answers_like_uutils() {
    compare_lines(
        FILES,
        &[
            "S a b",
            "S a - b < n",
            "S - - < n",
            "S /dev/stdin < a",
            "S e",
            "S e e",
            "S < e",
            "S a e b",
            "S missing",
            "S a missing",
            "S missing a",
            "S d",
            "S a d",
            "S .",
            "S -m a d",
            "S -m d a",
            "S -m missing",
            "S -m a missing",
            "S -m d",
            "S -m a b n",
            "S -m a - < b",
            "S -c d",
            "S -C d",
            "S -c missing",
            "S -c a b",
            "S -C a b",
            "S -c < b",
            "S -c - < b",
            "S -c e",
            "mkfifo p; cat a > p & S p; wait",
            "mkfifo p; cat a > p & S -m p b; wait",
            "S -m -o /dev/null a /dev/null",
            "S -o /dev/null a /dev/null",
            "S -m a /dev/null b",
            "S -c /dev/null",
            "mkfifo p; cat a > p & S -c p; wait",
            "(read -r x; echo \"$x\"; S; cat) < a",
            "(read -r x; echo \"$x\"; S -c; cat) < a",
            "seq 100000 199999 > l; (read -r x; S -c; echo; cat; echo 0) < l",
            "seq 100000 199999 > l; echo 0 >> l; (read -r x; S -c) < l",
            "seq 100000 199999 > l; echo 0 >> l; (read -r x; S; cat) < l | cksum",
            "chmod 0 a; S a",
            "chmod 0 a; S b a",
            "chmod 0 a; S -m b a",
            "chmod 0 a; S -c a",
            "S -- a",
            "cp a ./-n; S -- -n",
            "cp a +1; S +1",
            "cp a +1; S -- +1",
            "cp a +1; S ./+1",
            "S a +0 -1",
            "printf 'x\\0' | S -z - a",
            "printf 'b\\0a' | S -z",
            "printf 'b\\na\\0' | S -z",
            "printf '\\n' | S",
            "printf 'a' | S",
            "head -c 70000 /dev/zero | tr '\\0' x > l; S l a l | cksum",
            // A file as standard input counts from the place of the next read, and once.
            "exec 3< big; dd bs=1000 count=1190 <&3 2> /dev/null > l; S -S 64K -T none <&3",
            "seq 20000 > l; S -S 64K -T none - - < l | cksum",
            "seq 20000 > l; S -S 64K -T none - a - < l | cksum",
            "cp n ./-; S -m -o ./- - < b; cat ./-",
        ],
    );
}

#[test]
fn a_list_of_names_answers_like_uutils() {
    compare_lines(
        FILES,
        &[
            "printf 'a\\0b' > l; S --files0-from=l",
            "printf 'a\\0b\\0' > l; S --files0-from l",
            "printf 'a\\0\\0b' > l; S --files0-from=l",
            "printf 'a\\0-\\0' > l; S --files0-from=l < n",
            "printf 'a\\0missing\\0' > l; S --files0-from=l",
            "S --files0-from=e",
            "S --files0-from=missing",
            "S --files0-from=d",
            "S --files0-from=a",
            "printf 'a\\0b' | S --files0-from=-",
            "printf 'a\\0-' | S --files0-from=-",
            "printf 'a' > l; S --files0-from=l b",
            "printf 'a' > l; S --files0-from=l --files0-from=l",
            "S --files0-from=- < e",
            "printf 'a\\0b' > l; S -m --files0-from=l",
            "printf 'a\\0b' > l; S -c --files0-from=l",
            "printf 'a\\nb' > l; S --files0-from=l",
            "chmod 0 a; S --files0-from=a",
            "printf 'a\\0\\0b' > 007; S --files0-from=007",
            "ulimit -v 4000000; S --files0-from=/dev/zero",
        ],
    );
}

#[test]
fn an_output_answers_like_uutils() {
    compare_lines(
        FILES,
        &[
            "S -o out a",
            "S -o a a b",
            "S -m -o a a b",
            "S -o a a a",
            "S -o out -o out a",
            "S -o out -o x a",
            "S -o no/out a",
            "S -o d a",
            "S -o a/x b",
            "S -o /dev/full a",
            "S -o /dev/null a",
            "S a > /dev/full",
            "S big > /dev/full",
            "S -o /dev/full big",
            "S -m a b > /dev/full",
            "S -m big big > /dev/full",
            "S -m -o /dev/full big big",
            "S -S 1K big > /dev/full",
            "S -S 1K -o /dev/full big",
            "S --debug big > /dev/full",
            "S -o new a missing",
            "S -o out e",
            "echo x > out; S -o out e",
            "echo x > out; S -m -o out e",
            "echo x > out; S -o out missing",
            "echo x > out; S -o out -k 0 a",
            "echo x > out; S -o out < e",
            "echo x > out; S -S 1K -o out e e",
            "echo x > out; chmod 400 out; S -o out a",
            "chmod 500 d; S -o d/out a; chmod 700 d",
            "S -c -o out a",
            "S -C -o out a",
            "S -o '' a",
            "S -o out a -o out",
            "mkfifo p; cat p > x & S -o p a; wait",
            "ln -s a l; S -o l a b",
            "S --debug -k1 -o out a",
            "ln -s /dev/full 007; S -o 007 a",
            "S -o /proc/self/oom_score_adj a",
            "S -m -o /proc/self/oom_score_adj a b",
            "S -m -o /proc/self/oom_score_adj big big",
        ],
    );
}

#[test]
fn a_stream_that_closes_or_never_ends_answers_like_uutils() {
    // The line opens a pipe without a reader, so the first write fails in every run.
    let broken = "mkfifo p; (: < p) & exec 3> p; wait;";
    let closed = [
        "S a",
        "S big",
        "S -m a b",
        "S -m big big",
        "S -S 1K big",
        "S --debug a",
        "S -c a",
        "S -u a",
        "S -o out a",
        "S -o out big",
        "S --compress-program=gzip -S 1K big",
        "S missing",
        "S -k 0 a",
        "S -n e",
    ];
    // A parent that ignores the signal of a closed pipe gets a message.
    for parent in ["", "trap '' PIPE;"] {
        let lines = closed.map(|line| format!("{parent} {broken} {line} >&3; echo $?"));
        compare_lines(FILES, &lines);
    }
    let words = [
        "S missing",
        "S -c b",
        "S -k 0 a",
        "S -o /dev/full a",
        "S --debug a",
        "S --nope",
        "S --batch-size=1 a",
        "S --compress-program=none a",
    ];
    compare_lines(
        FILES,
        &words.map(|line| format!("{broken} {line} 2>&3; echo $?")),
    );
    // A shell reports one number for the signal and for the status 141, and the system reports two.
    let raw = ["big", "-m big big", "-S 1K big"].map(|args| {
        format!(
            "{broken} perl -e 'system {{ $ENV{{P}} }} \"sort\", @ARGV; print STDERR $?' -- {args} >&3"
        )
    });
    compare_lines(FILES, &raw);
    compare_lines(
        FILES,
        &[
            "S big | head -1; echo ${PIPESTATUS[0]}",
            "S -r big | head -1; echo ${PIPESTATUS[0]}",
            "S -S 1K big | head -1; echo ${PIPESTATUS[0]}",
            "S -S 1K --parallel=1 big big | head -1; echo ${PIPESTATUS[0]}",
            "S -m big big | head -1; echo ${PIPESTATUS[0]}",
            "S --debug big | head -1; echo ${PIPESTATUS[0]}",
            "S -m <(yes a) <(yes b) | head -1; echo ${PIPESTATUS[0]}",
            "S -m <(yes a) b | head -1; echo ${PIPESTATUS[0]}",
            "yes a | S -m - b | head -1; echo ${PIPESTATUS[1]}",
            "q() { yes $1 | head -200000; sleep 9; }; S -m <(q a) <(q b) | head -1; echo ${PIPESTATUS[0]}",
            "S a >&-",
            "S big >&-",
            "S a 2>&-",
            "S missing 2>&-",
            "S <&-",
            "S - a <&-",
            "S -m - a <&-",
            "S -c <&-",
            "S -k 0 2> /dev/full",
            "S missing 2> /dev/full",
            "S -c b 2> /dev/full",
            "S --debug a 2> /dev/full",
            "S --debug a 2>&-",
            "S --nope 2> /dev/full",
            "S --compress-program=none -S 1K big 2> /dev/full | cksum",
            "(echo b; sleep 0.2; echo a) | S",
            "(printf b; sleep 0.2; printf 'c\\na') | S",
            "(echo b; sleep 0.2; echo a) | S -c",
            "S < d",
        ],
    );
}

/// `-R` of the command takes the last resort away from every key, and the unstable sort of the
/// reference then moves different lines with one key.
#[test]
fn different_lines_with_one_key_answer_like_uutils() {
    let mut lines = Vec::new();
    for key in ["2V", "2n", "2M", "2f", "2", "2R", "2,2V -k 3n"] {
        for flags in ["-R", "-R -f", "-R -s", "-R -u", "-R -r", "-R -m"] {
            let text = r"seq 300 | sed 's/.*\(.\)$/& \1/' > c; echo salt and more salt > salt";
            lines.push(format!(
                "{text}; S --random-source=salt {flags} -k {key} c | cksum"
            ));
        }
    }
    // Merges of files and of runs, for which one key holds the two hashes of a line.
    for order in [
        "-f -k 1Rr -k 2",
        "-k 1fRr",
        "-k 2dR -k 1fRr -s",
        "-R -f -r",
        "-R -d -u",
    ] {
        let text = r"seq 3000 | sed 's/.*\(.\)$/&x \1/' > c; seq 0 7 4000 | sed 's/$/X 1/' > e";
        let run = format!("S --random-source=salt {order}");
        lines.push(format!(
            "{text}; echo salt and more salt > salt; {run} c > p; {run} e > q; {run} -m p q | cksum; {run} -S 1K c e | cksum"
        ));
    }
    // The hash of `-R` is equal for the three texts, so the last resort decides. The reference
    // hashes each read of the source apart, and reads once behind the last hashed byte.
    for line in [
        "(printf abc; sleep 0.3; printf def) | S -R --random-source=- a b n",
        "(S -R --random-source=- a b n; wc -c) < big",
        "S -R --random-source=- < big | cksum",
    ] {
        lines.push(line.to_string());
    }
    for text in [
        r"\0 \377\n\0 \t\n\0 0\n",
        r"\0 0\n\0 \377\n\0 \t\n",
        r"\0 \t\n\0 \377\n\0 0\n",
    ] {
        for key in ["1fR", "1fR -k 2", "1fR -s", "1R", "1fRr"] {
            let file = format!("printf '{text}' > c; echo salt and more salt > salt");
            lines.push(format!("{file}; S --random-source=salt -k {key} c | od -c"));
        }
    }
    compare_lines(FILES, &lines);
}

/// `10` stands in front of `5x` and `5x` in front of `9` by the bytes, and `9` in front of `10` by
/// the number. So each line follows the line in front, and a sort that asks a pair far apart moves
/// lines.
#[test]
fn an_ordered_text_of_a_circle_answers_like_uutils() {
    let mut lines = Vec::new();
    for (first, last) in [(1, 1), (5, 9), (12, 28), (28, 12), (300, 900), (3000, 9000)] {
        let text = format!("{{ yes 10 | head -n {first}; echo 5x; yes 9 | head -n {last}; }} > c");
        for form in ["", "-s", "-u", "-c", "-m c", "-S 1K"] {
            lines.push(format!("{text}; S -n -k 2 {form} c | uniq -c"));
        }
    }
    compare_lines(FILES, &lines);
}

/// Several threads merge large files. Files out of order, equal lines in many files, and a last
/// line without a newline all show a wrong place of a thread.
#[test]
fn a_merge_of_large_files_answers_like_uutils() {
    let text = r#"awk 'BEGIN { for (n = 1; n <= 60000; n++) printf "%d,%c%d %d\n", (n * 7919) % 100003, 97 + n % 5, n % 13, n % 700 }' > c; split -n l/9 c p.; printf 'z,z 9' >> p.ai"#;
    let mut lines = Vec::new();
    for order in [
        "",
        "-u",
        "-r",
        "-n",
        "-n -u",
        "-t, -k2",
        "-t, -k2,2 -s",
        "-V",
        "-f -r",
    ] {
        // The parts of the text are out of order.
        lines.push(format!("{text}; S -m {order} p.a? | cksum"));
        let sorted = format!("{text}; for p in p.a?; do S {order} $p > $p.s; done");
        lines.push(format!("{sorted}; S -m {order} p.a?.s | cksum"));
        lines.push(format!(
            "{sorted}; echo 5 >> p.ab.s; S -m {order} p.a?.s | cksum"
        ));
        for memory in [
            "-S 64K",
            "-S 64K --batch-size=3",
            "-S 100K --compress-program=gzip",
        ] {
            lines.push(format!("{text}; S {memory} {order} c p.ai | cksum"));
        }
    }
    // Few lines stand in a circle, so the lines of each file are in order: three texts of one
    // number by `-V`, and the lines without a number in front by `-n` beside a key.
    let versions = r#"split("1.tar 01.tar 1.gz", w); for (n = 0; n < 90000; n++) { s = s * 16807 % 2147483647; print "x" s % 30000 "a" w[n % 3 + 1] }"#;
    let weights = r#"for (n = 0; n < 90000; n++) { s = s * 16807 % 2147483647; print (n % 20 ? s % 9000 " " : "x ") s % 997 }"#;
    for (body, order) in [
        (versions, "-V"),
        (versions, "-V -u"),
        (versions, "-V -s -r"),
        (weights, "-n -k2"),
        (weights, "-n -k2 -s"),
    ] {
        let text = format!("awk 'BEGIN {{ s = 1; {body} }}' > c; split -n l/9 c p.");
        let sorted = format!("{text}; for p in p.a?; do S {order} $p > $p.s; done");
        lines.push(format!("{sorted}; S -m {order} p.a?.s | cksum"));
        lines.push(format!("{text}; S -S 200K {order} c | cksum"));
    }
    compare_lines(FILES, &lines);
}

/// The signal comes when the first temporary file is there and the input is still open. Both
/// programs open a named input twice, and a pipe without a reader ends the writer between the two.
/// So the pipe is the standard input. Some releases of `bash` start a program in the background with
/// INT and QUIT ignored, so `env` sets both signals back in front of the program.
#[test]
fn a_signal_ends_a_run_like_uutils() {
    let lines = ["HUP", "INT", "TERM", "QUIT", "USR1"].map(|signal| {
        format!(
            "mkdir t; mkfifo p
             (exec env --default-signal=INT,QUIT bash -c 'exec -a sort \"$P\" -S 1K -T t -o out' < p) & s=$!
             exec 3> p; cat big big big >&3
             until [ -n \"$(ls t)\" ]; do sleep 0.01; done; kill -{signal} $s; wait $s 2> /dev/null; echo $?; ls t | wc -l; rm -r t"
        )
    });
    // A signal that the programs do not catch leaves the folder of the temporary files.
    compare_lines(FILES, &lines);
}

#[test]
fn a_name_answers_like_uutils() {
    let names = [
        "''",
        "'a b'",
        "\"it's\"",
        "'\"'",
        "$'new\\nline'",
        "$'\\001'",
        "$'\\xff'",
        "$'\\303\\251'",
        "'$x'",
        "'*'",
        "007",
        "1e3",
        "-0",
        "+5",
        "0x10",
        "nan",
        "'a:b'",
        "'~'",
        "'#'",
        "a/",
        "a/b",
    ];
    let forms = [
        "S -- {}",
        "S -c -- {}",
        "S -m -- {} b",
        "S --files0-from={}",
        "S -o {}/x a",
        "S -T {} -S 1K big | cksum",
        "S --random-source={} -R a",
        "S -k {} a",
        "S -t {} a",
        "S -S {} a",
        "S --batch-size={} a",
        "S --parallel={} a",
        "S --sort={} a",
        "S --compress-program={} -S 1K big | cksum",
        "S -m --batch-size=2 --compress-program={} a b n",
        "S --{} a",
    ];
    let lines: Vec<String> = forms
        .iter()
        .flat_map(|form| names.iter().map(move |name| form.replace("{}", name)))
        .collect();
    compare_lines(FILES, &lines);
    let checked =
        ["007", "1e3", "'a b'", "-0"].map(|name| format!("cp a ./{name}; S -c -- {name}"));
    compare_lines(FILES, &checked);
    let program =
        r"printf '#!/bin/sh\ncat\nexit 3\n' > {}; chmod +x {}; S -S 1K --compress-program=./{} big";
    let ended = ["x", "'a b'", "\"it's\"", "007"].map(|name| program.replace("{}", name));
    compare_lines(FILES, &ended);
    // The hint about the help screen repeats the call, and an error names the called file.
    let called = [
        "--batch-size=x a",
        "--batch-size=1 a",
        "--batch-size=18446744073709551616 a",
        "-t ab a",
        "-c a b",
        "--files0-from=a b",
        "missing",
    ];
    let called = called.map(|args| format!("(exec -a ./bin/sort \"$P\" {args})"));
    compare_lines(FILES, &called);
}

#[test]
fn a_variable_of_the_environment_answers_like_uutils() {
    let names = [
        "en_US.UTF-8",
        "de_DE.UTF-8",
        "de_DE",
        "C.UTF-8",
        "POSIX",
        "C",
        "xx_YY.UTF-8",
        "de_DE.utf8@euro",
        "x",
        "",
    ];
    let forms = [
        "LC_ALL={} S w",
        "LC_ALL={} S -n n",
        "LC_ALL= LC_COLLATE={} S w",
        "LC_ALL= LC_NUMERIC={} S -n n",
        "LC_ALL= LANG={} S w n",
        "LC_ALL= LANG={} S -n n",
        "LC_ALL= LC_CTYPE={} S -f w",
        "LC_ALL= LANG=C LC_COLLATE={} S -c w",
        "LC_ALL= LC_COLLATE={} S --debug w",
        "LC_ALL={} S --debug -n n",
        "LC_ALL= LC_TIME={} S -M w",
        "LC_ALL= LC_MESSAGES={} S missing",
    ];
    let mut lines: Vec<String> = forms
        .iter()
        .flat_map(|form| names.iter().map(move |name| form.replace("{}", name)))
        .collect();
    let more = [
        "TMPDIR=none S -S 1K big | cksum",
        "TMPDIR= S -S 1K big | cksum",
        "TMPDIR=a S -S 1K big | cksum",
        "TMPDIR=d S -S 1K big | cksum; ls d",
        "TMPDIR=none S -T d -S 1K big | cksum",
        "unset TMPDIR; S -S 1K big | cksum",
        "unset LC_ALL; S w",
        // An accent behind a blank or a punctuation, with an invisible character between.
        "printf ',\\302\\255\\314\\210\\n, \\n' > t; LC_ALL=de_DE.UTF-8 S -b t; LC_ALL=de_DE.UTF-8 S t",
        "printf ', \\n,\\302\\255\\314\\210\\n' > t; LC_ALL=de_DE.UTF-8 S -c t; LC_ALL=de_DE.UTF-8 S t",
        "printf '#\\357\\270\\217\\342\\203\\243 a\\n#! a\\n' > t; LC_ALL=en_US.UTF-8 S -k1,1 t",
        // Many such lines: a sort of two buffers, a sort through files, and a merge of 9 files.
        "for i in $(seq 9); do seq $i 9 90000 | sed 's/0/-/g; s/1/,/g; s/2/\\o302\\o255/g; \
         s/3/\\o314\\o201/g; s/4/ /g; s/5/a/g; s/6/\\o33/g; s/7/\\o342\\o203\\o243/g; s/8/#/g; \
         s/9/B/g' > f$i; done; export LC_ALL=en_US.UTF-8; for o in -b '-k1,1 -s'; do \
         S $o -S 600K f? | cksum; S $o -S 50K f? | cksum; \
         for i in $(seq 9); do S $o f$i -o g$i; done; S -m $o g? | cksum; done",
        "TMPDIR=none S a",
        "TMPDIR=none S -m a b",
    ];
    lines.extend(more.map(str::to_string));
    compare_lines(FILES, &lines);
}

#[test]
fn a_limit_answers_like_uutils() {
    compare_lines(
        FILES,
        &[
            "S -T none -S 1K big | cksum",
            "S -T none -S 100b /proc/filesystems",
            "S -T none a",
            "S -T a -S 1K big",
            "chmod 500 d; S -T d -S 1K big",
            "S -T d -S 1K big | cksum; ls d",
            "S -T none -T d -S 1K big | cksum",
            "S -T d -T none -S 1K big | cksum",
            "S --compress-program=gzip -S 1K big | cksum",
            "S --compress-program=none -S 1K big | cksum",
            "S --compress-program=none a",
            "S -R --random-source=d a",
            "S -R --debug --random-source=d a",
            "S -R --random-source=d -o new a",
            "S -R --random-source=missing missing",
            "S -R --random-source=missing -k 0 a",
            "S -R --random-source=missing -t ab a",
            "S -R --random-source=missing -c a b",
            "S -R --random-source=missing --batch-size=1 a",
            "S -R --random-source=missing -S x a",
            "S -R --random-source=missing --files0-from=missing",
            "S -R --random-source=missing -o out -o x a",
            "S -R --random-source=missing -cC a",
            "S -R --random-source=missing -c -o x a",
            "S -R --random-source=missing -k 1R -t ab a",
            "S -R --random-source=missing --parallel=0 a",
            "S -R --random-source=missing -o no/new a",
            "S -n -R -k1 --random-source=missing a",
            "S -n --random-source=missing a",
            "S -c -R --random-source=missing a",
            "S -m -R --random-source=missing a b",
            "S -R --random-source=missing --compress-program=none a",
            "S -g -R -k1 --random-source=a n b",
            "S -n -R -c -k1 --random-source=a b",
            "S -V -R -k1 --random-source=a b w",
            "S -M -R -k2 --debug --random-source=a b w",
            "S -m --compress-program=none a b",
            "S -m --batch-size=2 --compress-program=none a b n",
            "S -m big d | cksum",
            "S -m big big d | cksum",
            "S -m -u big d b | cksum",
            "S -m b big missing | cksum",
            "S -m --batch-size=2 a b n e w",
            "S -m --batch-size=2 -T none a b n e w",
            "S -u -m --batch-size=2 big big big | cksum",
            "ulimit -n 12; for i in $(seq 30); do echo $i > f$i; done; S -m f*",
            "ulimit -n 12; S --batch-size=100 a",
            "ulimit -n 20; S -S 1K --batch-size=1000 big | cksum",
            "S -S 1K --parallel=1 big big | cksum",
            "S -S 100% a",
            "S -S 1Q a",
            "S -u -S 1K big big | cksum",
            "S -s -r -S 64K big big | cksum",
            "S -R --random-source=big -S 64K big big | cksum",
            "S -V -S 1M big big | cksum",
            "S -c -S 1K big",
            "S -c big b",
            "S -m -c big",
            "seq 5000 > l; S -S 100bb -T none l | cksum",
            "seq 5000 > l; S -S 2bb -T none l | cksum",
            // Each run in work holds a file open.
            "ulimit -n 6; S -S 1K big | cksum",
            "ulimit -n 7; S -S 1K big | cksum",
            "ulimit -n 10; S -S 1K big | cksum",
            "ulimit -n 9; S -S 64K --compress-program=gzip big | cksum",
            "ulimit -n 12; S -S 1K --parallel=64 big | cksum",
            "ulimit -n 12; S -S 64K --compress-program=gzip big | cksum",
        ],
    );
    // The limit of the open files decides the count of inputs that one merge opens, and the
    // reference keeps one file more free for a salt.
    let files = "for i in $(seq 30); do echo $i > f$(printf %02d $i); done; echo salt > salt;";
    let lines = [7, 8, 9, 10, 12, 16, 24, 36].map(|limit| {
        format!(
            "{files} for n in $(seq 2 30); do for o in '' '-o out' '-R --random-source=salt'; do
             (ulimit -n {limit}; S -m -T none $o $(ls f?? | head -$n) > /dev/null 2>&1; echo {limit} $n $o $?)
             done; done"
        )
    });
    compare_lines("", &lines);
}

/// Each note of `--debug`, the marks below a line, and the reports of a check.
#[test]
fn a_note_and_a_report_answer_like_uutils() {
    let options = [
        "",
        "-n",
        "-k1n",
        "-k2,1",
        "-k1,1",
        "-k1,1n",
        "-k1b",
        "-n -t.",
        "-n -t-",
        "-n -t+",
        "-g -t,",
        "-k1n,2",
        "-r",
        "-r -s",
        "-ru",
        "-bdf",
        "-bn -k1",
        "-n -k1,1 -r",
        "-k1 -n -g",
        "-i -k1n",
        "-M",
        "-h -k2h",
        "-V",
        "-R",
        "-f -k1f",
        "-b -k1,1 -k2n",
        "+1 -2",
        "+1.2",
        "+0 -1n",
        "-k1,1 +1 -2",
        "-z",
        "-u -k1,1",
        "-c",
        "-C",
        "-m",
        "-dn",
        "-k2.2,2.4 -k3",
        "+9007199254740993",
        "+18446744073709551615",
        "-i -k1id",
        "-i -k1di",
        "-d -k1id",
    ];
    let texts = ["a", "n", "w", "t", "z"];
    let lines: Vec<String> = options
        .iter()
        .flat_map(|options| {
            texts
                .iter()
                .map(move |text| format!("S --debug {options} --random-source=big {text}"))
        })
        .collect();
    let files = format!(
        "{FILES}printf ' a  b\\tc\\n\\n1K 2.5 -3\\n\\xff\\x01 x\\nJan feb 12\\n  7\\t8\\n' > t; printf 'b 1\\0a\\n2\\0\\0' > z"
    );
    compare_lines(&files, &lines);
    let checks = [
        "-c",
        "-cu",
        "-cr",
        "-cz",
        "-cn",
        "-cg",
        "-cM",
        "-cV",
        "-ck2",
        "-cf",
        "-cs",
        "-C",
        "-Cu",
        "--check=quiet",
    ];
    let lines: Vec<String> = checks
        .iter()
        .flat_map(|check| texts.iter().map(move |text| format!("S {check} {text}")))
        .collect();
    compare_lines(&files, &lines);
}

/// Numbers past the range of a float, and the counts of lines where the steps of a sort of
/// numbers change.
#[test]
fn a_far_number_answers_like_uutils() {
    let texts = [
        "1e400 1e399 -1e400 1e-400 2e-400 0 -0 1e4000 1e4932 1e4933 1e-4950 1e-4951 0x1p16383 0x1p16384 0x1p-16445 inf nan",
        "9007199254740993 9007199254740992 9007199254740992.5 9007199254740993.0 9.007199254740993e15 1e22 1e23",
        "0.1 0.10000000000000000001 .1 0.1e0 1e-1 10e-2 0.09999999999999999999 1e00000000000000000000000001",
        "2 1K 10 1e3 2,0 1.9 1.90 01.9 +1.9 -1.9 -01.9 1.9x",
    ];
    let mut lines = Vec::new();
    for text in texts {
        for option in [
            "-n", "-g", "-h", "-gr", "-nu", "-gu", "-gs", "-c -g", "-k1n -s", "-k1g",
        ] {
            lines.push(format!("printf '%s\\n' {text} | S {option}"));
        }
    }
    for count in [3, 19, 20, 21, 1_999, 2_000, 2_001] {
        for option in [
            "-n",
            "-ns",
            "-nu",
            "-nr",
            "-n -k2",
            "-V",
            "-Vs",
            "-R --random-source=big",
        ] {
            let line = format!(
                "seq {count} | awk '{{ print $1 * 7919 % 101 / 4, NR % 3 }}' | S {option} | cksum"
            );
            lines.push(line);
        }
    }
    compare_lines(FILES, &lines);
}

/// The tests of `tests/by-util/test_sort.rs` of uutils coreutils 0.10.0 (commit 28b6856d, MIT
/// license), each as the name of the test and a line of the shell. The input files are the files of
/// uutils. The lines of `--help` and `--version` are left out, because the texts differ on purpose.
///
/// Some builds of the reference hold French texts and choose the language by `LANG`. `snelsort`
/// writes every message in English, so the lines run without a French `LANG` for such a build.
#[test]
fn the_tests_of_uutils_answer_like_uutils() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/uutils");
    let refusal = |language: &str| {
        let mut reference = Command::new(uutils());
        reference.args(["-k", "invalid"]).env("LANG", language);
        reference.output().expect("a program that starts").stderr
    };
    let speaks_french = refusal("fr_FR.UTF-8") != refusal("C");
    let lines = include_str!("fixtures/uutils/test_sort.lines").lines();
    // The name of the test stands in a report as a command that does nothing.
    let lines: Vec<String> = lines
        .map(|line| format!(": {}", line.replacen('\t', "; ", 1)))
        .map(|line| match speaks_french {
            true => line.replace("LANG=fr_FR.UTF-8 ", ""),
            false => line,
        })
        .collect();
    compare_lines(&format!("cp '{folder}'/*.txt ."), &lines);
}

/// The help screen and the version go to standard output, also beside another option.
#[test]
fn a_screen_ends_like_uutils() {
    compare_lines(
        FILES,
        &[
            "S --help | grep -c -- '--key='",
            "S --help > /dev/null",
            "S --version > /dev/null",
            "S -n --help > /dev/null",
            "S --help --nope > /dev/null",
            "S --nope --help > /dev/null",
            "S --version --help | wc -l | grep -c '^1$'",
            "S --hel > /dev/null",
            "S --vers",
            "S --help > /dev/full",
            "S --version > /dev/full",
            "S -k0 --version > /dev/null",
            "CLICOLOR_FORCE=1 S --nope",
            "CLICOLOR_FORCE=1 S --numerc",
            "CLICOLOR_FORCE=1 S --sort=bad",
            "CLICOLOR_FORCE=1 S --parallel=x",
            "CLICOLOR_FORCE=1 S -k",
            "CLICOLOR_FORCE=1 S --rev=x",
            "CLICOLOR_FORCE=0 S --nope",
            "CLICOLOR_FORCE=1 NO_COLOR=1 S --nope",
            "CLICOLOR_FORCE=1 NO_COLOR= S --nope",
            "FORCE_COLOR=1 S --nope",
            "FORCE_COLOR= S --nope",
            "FORCE_COLOR=0 S --nope",
            "FORCE_COLOR=1 CLICOLOR_FORCE=0 S --nope",
            "FORCE_COLOR=0 CLICOLOR_FORCE=1 S --nope",
            "NO_COLOR=1 FORCE_COLOR=1 S --nope",
            "CLICOLOR=1 S --nope",
            "CLICOLOR_FORCE= S --nope",
            "CLICOLOR_FORCE=1 TERM=dumb S --nope",
            "CLICOLOR_FORCE=1 S -k 0 a",
            "CLICOLOR_FORCE=1 S --batch-size=x a",
            "CLICOLOR_FORCE=1 S -k $'\\xff' a",
        ],
    );
}

/// The words of a refusal have colors on a terminal, which `script` gives to the program.
#[test]
fn a_terminal_shows_colors_like_uutils() {
    let before = r#"printf 'exec -a sort "$P" "$@"\n' > run; T() { script -qec "bash run $*" /dev/null < /dev/null | sed 's/: snelsort/: sort/'; }"#;
    compare_lines(
        before,
        &[
            "TERM=xterm T --nope",
            "TERM=dumb T --nope",
            "TERM=xterm NO_COLOR=1 T --nope",
            "TERM=xterm T --sort=bad",
            "TERM=xterm CLICOLOR_FORCE=0 T --nope",
            "TERM=xterm T -k 0",
        ],
    );
}
