//! One strict comparison of `snelsort` with the `sort` of uutils. Both programs run the same case,
//! each in a new folder, and have to give the same answer: the end of the run, the bytes of the two
//! outputs, and every file of the folder.
//!
//! Both programs run under the name `sort`, so the messages name one program. The rules that stand
//! between two answers are [`Case::salted`], the two rules of [`comparable`] for the usage line and
//! for the files that the reference leaves behind, and the runs of the reference in [`compare`].

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use snelsort_testkit::reference::uutils;
use snelsort_testkit::{FNV_BASIS, Rng, SEED, fnv1a, lines};

/// The time that one run may take.
const LIMIT: Duration = Duration::from_secs(60);

/// The runs that go on at the same time.
const WORKERS: usize = 8;

/// The further runs of the reference for an answer that differs.
const MORE_RUNS: usize = 5;

/// The bytes of a text that a report shows.
const SHOWN: usize = 400;

/// The failed cases that a report shows.
const REPORTED: usize = 5;

/// One command line with everything that the program reads.
#[derive(Clone, Debug, Default)]
pub(crate) struct Case {
    pub(crate) args: Vec<String>,
    /// The lines of `bash` that run the program as `S`, in place of `args`.
    pub(crate) script: Option<String>,
    /// The files of the folder. A name with a `/` at the end is a folder, and a text that starts
    /// with `#!` is a program.
    pub(crate) files: Vec<(String, Vec<u8>)>,
    pub(crate) stdin: Vec<u8>,
    /// Whether standard input is a pipe, and not a file.
    pub(crate) piped: bool,
    pub(crate) locale: String,
    /// The value of `_POSIX2_VERSION`.
    pub(crate) posix2: Option<&'static str>,
    /// Whether each program draws the salt of `-R`. The comparison then sorts the lines of the two
    /// outputs, and asks that equal lines of `snelsort` stand together where the equal lines of the
    /// reference do. The hash of the reference is equal for some pairs of different lines.
    pub(crate) salted: bool,
}

impl Case {
    /// `terminator` returns the byte that ends a line.
    pub(crate) fn terminator(&self) -> u8 {
        let zero = |arg: &String| arg == "-z" || arg == "--zero-terminated";
        if self.args.iter().any(zero) { 0 } else { b'\n' }
    }
}

/// What one run left.
#[derive(Clone, PartialEq, Eq)]
struct Answer {
    /// The status or the signal.
    end: String,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// The files of the folder, and None for a folder and for a pipe.
    files: BTreeMap<PathBuf, Option<Vec<u8>>>,
    /// Whether equal lines of a salted case stand apart.
    apart: bool,
}

/// `run` runs `program` on `case` in a new folder.
fn run(program: &Path, case: &Case) -> Answer {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("strict-{}-{number}", std::process::id());
    let outside = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let folder = outside.join("folder");
    fs::create_dir_all(folder.join("default-tmp")).expect("a new folder");
    for (name, text) in &case.files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().expect("a file in the folder")).expect("a new folder");
        if name.ends_with('/') {
            fs::create_dir_all(&path).expect("a new folder");
            continue;
        }
        if !text.starts_with(b"#!") {
            fs::write(&path, text).expect("a new file");
            continue;
        }
        // Linux starts no program that a process holds open for a write. A child of another thread
        // can hold every open file of this process, so another process writes the program.
        let source = outside.join("program");
        fs::write(&source, text).expect("a new file");
        let mut install = Command::new("install");
        let installed = install.args(["-m", "755"]).arg(&source).arg(&path).status();
        assert!(installed.is_ok_and(|status| status.success()), "no program");
    }
    let place = |name: &str| outside.join(name);
    fs::write(place("stdin"), &case.stdin).expect("a new file");
    let mut command = match &case.script {
        None => Command::new(program),
        Some(_) => {
            // Tests in the background of a shell inherit INT and QUIT as ignored, and `bash` cannot
            // undo that.
            let mut bash = Command::new("env");
            bash.args(["--default-signal=INT,QUIT", "bash"]);
            bash
        }
    };
    match &case.script {
        None => command.arg0("sort").args(&case.args),
        Some(script) => command
            .env("P", program)
            .arg("-c")
            .arg(format!("S() {{ (exec -a sort \"$P\" \"$@\"); }}\n{script}")),
    };
    command
        .process_group(0)
        .current_dir(&folder)
        .env_remove("LANG")
        .env_remove("_POSIX2_VERSION")
        .env("LC_ALL", &case.locale)
        .env("TMPDIR", folder.join("default-tmp"))
        .stdout(File::create(place("stdout")).expect("a new file"))
        .stderr(File::create(place("stderr")).expect("a new file"));
    if let Some(version) = case.posix2 {
        command.env("_POSIX2_VERSION", version);
    }
    match case.piped {
        true => command.stdin(Stdio::piped()),
        false => command.stdin(File::open(place("stdin")).expect("the new file")),
    };
    let mut child = command.spawn().expect("a program that starts");
    let end = thread::scope(|scope| {
        if let Some(mut stdin) = child.stdin.take() {
            // The program can end before the last byte.
            scope.spawn(move || stdin.write_all(&case.stdin).ok());
        }
        end_of(&mut child)
    });
    let read = |name: &str| fs::read(place(name)).expect("the file of an output");
    let mut files = BTreeMap::new();
    gather(&folder, &folder, &mut files);
    let answer = Answer {
        end,
        stdout: read("stdout"),
        stderr: read("stderr"),
        files,
        apart: false,
    };
    fs::remove_dir_all(&outside).expect("the folder of the run");
    answer
}

/// `end_of` waits for the end of `child`, and stops a run that takes longer than [`LIMIT`].
fn end_of(child: &mut Child) -> String {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("a started program") {
            return match status.code() {
                Some(code) => format!("status {code}"),
                None => format!("signal {}", status.signal().unwrap_or_default()),
            };
        }
        if start.elapsed() > LIMIT {
            // The group holds the programs that the program started.
            let group = format!("-{}", child.id());
            let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
            child.wait().expect("a stopped program");
            return format!("no end in {LIMIT:?}");
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// `gather` puts every file below `folder` into `files`, with the path below `root`.
fn gather(root: &Path, folder: &Path, files: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
    for entry in fs::read_dir(folder).expect("a folder of the run") {
        let path = entry.expect("an entry").path();
        let name = path.strip_prefix(root).expect("a path below the root");
        // A read of a pipe has no end.
        let text = path.is_file().then(|| fs::read(&path).unwrap_or_default());
        files.insert(name.to_path_buf(), text);
        if path.is_dir() {
            gather(root, &path, files);
        }
    }
}

/// `compare` returns a report where `snelsort` gives no answer of the reference.
///
/// The reference answers some cases in two ways from run to run, so an answer that differs is held
/// against [`MORE_RUNS`] further runs. A run of the reference with a panic gives no answer: the
/// reference panics for a line without a letter in the locale `fr_CA`, and at times for a missing
/// folder of `-T`.
pub(crate) fn compare(case: &Case) -> Result<(), String> {
    let ours = run(Path::new(env!("CARGO_BIN_EXE_snelsort")), case);
    let ours = comparable(ours, case);
    let panicked = |answer: &Answer| {
        let words = String::from_utf8_lossy(&answer.stderr);
        words.contains("panicked at")
    };
    let mut other = None;
    for _ in 0..=MORE_RUNS {
        let mut reference = comparable(run(&uutils(), case), case);
        reference.apart &= ours.apart;
        if ours == reference {
            return Ok(());
        }
        if !panicked(&reference) || panicked(&ours) {
            other = Some(reference);
        }
    }
    other.map_or(Ok(()), |reference| Err(differences(&reference, &ours)))
}

/// `comparable` returns `answer` with the lines in the byte order where the case is salted, and
/// with the name `sort` in the usage line, where `snelsort` always writes the own name.
fn comparable(mut answer: Answer, case: &Case) -> Answer {
    // The reference leaves the temporary files behind when a closed pipe ends the run.
    let left = |name: &Path| name.to_string_lossy().contains("uutils_sort");
    answer.files.retain(|name, _| !left(name));
    if let Ok(words) = std::str::from_utf8(&answer.stderr) {
        answer.stderr = words
            .replace("Usage: snelsort ", "Usage: sort ")
            .into_bytes();
    }
    if case.salted {
        let terminator = case.terminator();
        answer.apart = !stands_together(&answer.stdout, terminator);
        let mut lines: Vec<&[u8]> = answer.stdout.split(|&byte| byte == terminator).collect();
        lines.sort_unstable();
        answer.stdout = lines.join(&terminator);
    }
    answer
}

/// `stands_together` tells whether equal lines of `text` are neighbors.
fn stands_together(text: &[u8], terminator: u8) -> bool {
    let mut seen = HashSet::new();
    let mut before = None;
    lines(text, terminator).into_iter().all(|line| {
        let same = before == Some(line);
        before = Some(line);
        same || seen.insert(line)
    })
}

/// `differences` shows the first four parts of the two answers that differ.
fn differences(reference: &Answer, ours: &Answer) -> String {
    let mut report = String::new();
    let mut left = 4;
    let mut part = |name: &str, reference: &[u8], ours: &[u8]| {
        if reference != ours && left > 0 {
            left -= 1;
            let at = reference.iter().zip(ours).take_while(|(a, b)| a == b);
            let from = at.count().saturating_sub(SHOWN / 4);
            let (reference, ours) = (shown(reference, from), shown(ours, from));
            let _ = write!(
                report,
                "\n  {name}, from byte {from}:\n    uutils   {reference}\n    snelsort {ours}"
            );
        }
    };
    part("end", reference.end.as_bytes(), ours.end.as_bytes());
    part("stdout", &reference.stdout, &ours.stdout);
    part("stderr", &reference.stderr, &ours.stderr);
    let apart = |answer: &Answer| format!("{}", answer.apart).into_bytes();
    part("equal lines stand apart", &apart(reference), &apart(ours));
    let names: BTreeSet<&PathBuf> = reference.files.keys().chain(ours.files.keys()).collect();
    for name in names {
        let text = |answer: &Answer| match answer.files.get(name) {
            Some(Some(text)) => text.clone(),
            Some(None) => b"(no text)".to_vec(),
            None => b"(no file)".to_vec(),
        };
        part(
            &format!("file {}", name.display()),
            &text(reference),
            &text(ours),
        );
    }
    report
}

/// `shown` returns at most [`SHOWN`] bytes of `text` from the byte `from` on, for a report.
fn shown(text: &[u8], from: usize) -> String {
    let end = text.len().min(from + SHOWN);
    let more = if end < text.len() { " ..." } else { "" };
    format!("\"{}\"{more}", text[from.min(end)..end].escape_ascii())
}

/// `described` returns the command line of `case` and the texts that the program reads.
fn described(case: &Case) -> String {
    if let Some(script) = &case.script {
        return format!("LC_ALL={} bash: {}", case.locale, script.trim());
    }
    let quoted = |arg: &String| format!("'{}'", arg.replace('\'', r"'\''"));
    let args: Vec<String> = case.args.iter().map(quoted).collect();
    let posix2 = case
        .posix2
        .map(|version| format!(" _POSIX2_VERSION={version}"));
    let mut text = format!(
        "LC_ALL={}{} sort {}",
        case.locale,
        posix2.unwrap_or_default(),
        args.join(" ")
    );
    let stdin = ("standard input".to_string(), case.stdin.clone());
    for (name, bytes) in case.files.iter().chain([&stdin]) {
        let _ = write!(
            text,
            "\n  {name}: {} bytes {}",
            bytes.len(),
            shown(bytes, 0)
        );
    }
    text
}

/// `drawn` returns the case with the number `index` of the family `name`.
pub(crate) fn drawn(name: &str, index: usize, draw: impl Fn(&mut Rng) -> Case) -> Case {
    let seed = fnv1a(FNV_BASIS ^ SEED, name.as_bytes());
    draw(&mut Rng::new(seed.wrapping_add(index as u64)))
}

/// `compare_lines` compares each of `lines`, a line of `bash`, behind the lines `before`.
pub(crate) fn compare_lines(before: &str, lines: &[impl AsRef<str> + Sync]) {
    compare_all("lines", lines.len(), |index| Case {
        script: Some(format!("{before}\n{}", lines[index].as_ref())),
        locale: "C".to_string(),
        ..Case::default()
    });
}

/// `compare_drawn` compares `count` drawn cases of the family `name`.
pub(crate) fn compare_drawn(name: &str, count: usize, draw: impl Fn(&mut Rng) -> Case + Sync) {
    compare_all(name, count, |index| drawn(name, index, &draw));
}

/// `compare_all` compares the cases with the numbers below `count`, and fails with the first
/// reports.
fn compare_all(name: &str, count: usize, case: impl Fn(usize) -> Case + Sync) {
    // The families of one test program take turns, so no more than the workers run at once.
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(BTreeMap::new());
    thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    let case = case(index);
                    if let Err(report) = compare(&case) {
                        let report = format!("case {index}: {}{report}", described(&case));
                        failed.lock().expect("no panic").insert(index, report);
                    }
                }
            });
        }
    });
    drop(turn);
    let failed = failed.into_inner().expect("no panic");
    let reports: Vec<&str> = failed.values().map(String::as_str).take(REPORTED).collect();
    assert!(
        failed.is_empty(),
        "{} of {count} cases of the family {name} differ from uutils (seed {SEED:#x}):\n\n{}",
        failed.len(),
        reports.join("\n\n")
    );
}

/// `locales` returns `C` and each installed UTF-8 locale whose messages the reference writes in
/// English. `snelsort` writes every message in English.
pub(crate) fn locales() -> &'static [String] {
    static FOUND: OnceLock<Vec<String>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let listed = Command::new("locale").arg("-a").output().ok();
        let listed = listed.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
        let message = |locale: &str| {
            let case = Case {
                args: vec!["-k".to_string(), "invalid".to_string()],
                locale: locale.to_string(),
                ..Case::default()
            };
            run(&uutils(), &case).stderr
        };
        let english = message("C");
        let listed = listed.unwrap_or_default();
        let utf8 = listed.lines().filter(|name| {
            let name = name.to_lowercase();
            name.contains('_') && (name.ends_with(".utf8") || name.ends_with(".utf-8"))
        });
        let kept = utf8.filter(|name| message(name) == english);
        std::iter::once("C")
            .chain(kept)
            .map(str::to_string)
            .collect()
    })
}
