//! The rules of the library that no output of a program shows: the kind of an error, the count of
//! open files, the compress programs that run at the same time, one key for each line, and the end
//! of a merge after a failure. The tests of `snelsort` compare the output of the merges and of the
//! sorts with uutils.

#![cfg(target_os = "linux")]

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use snelsort::extsort::{
    Batch, Budget, ByPairs, Error, Format, Input, Key, Merging, Output, Scratch,
};

/// The bytes of one run, the least budget.
const RUN: usize = 64 * 1024;

const FORMAT: Format = Format {
    terminator: b'\n',
    unique: false,
};

/// `merging` returns the order of `compare`.
fn merging<C>(format: Format, compare: C, key: Key) -> Merging<'static, C> {
    Merging {
        format,
        compare,
        key,
        print: None,
        by_pairs: ByPairs::NoLine,
        threads: 1,
    }
}

/// A folder for the files of one test, which the end of the test removes. The folder `t` is for
/// the temporary files.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let name = format!("extsort-{name}-{}", std::process::id());
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(path.join("t")).unwrap();
        Folder(path)
    }

    /// `inputs` writes the numbers below `lines` in turn to `files` files, so each file is in
    /// order.
    fn inputs(&self, files: usize, lines: usize) -> Vec<Input> {
        let text = |file| {
            let numbers = (file..lines).step_by(files);
            numbers
                .map(|number| format!("{number:07}\n"))
                .collect::<String>()
        };
        let input = |file| {
            let path = self.0.join(format!("f{file}"));
            fs::write(&path, text(file)).unwrap();
            Input::Path(path)
        };
        (0..files).map(input).collect()
    }

    fn scratch(&self) -> Scratch {
        Scratch::new(self.0.join("t"))
    }

    /// `merge` returns the output of a merge.
    fn merge(
        &self,
        inputs: &[Input],
        batch: Batch,
        compare: impl Fn(&[u8], &[u8]) -> Ordering + Sync,
        key: Key,
    ) -> Result<Vec<u8>, Error> {
        let out = self.0.join("out");
        let mut output = Output::open(&out).unwrap();
        let scratch = self.scratch();
        let merging = merging(FORMAT, compare, key);
        snelsort::extsort::merge(inputs, &mut output, &merging, batch, &scratch)?;
        Ok(fs::read(out).unwrap())
    }

    /// `sort` returns the output of a sort in runs of [`RUN`] bytes.
    fn sort(
        &self,
        inputs: &[Input],
        batch: Batch,
        scratch: &Scratch,
        compare: impl Fn(&[u8], &[u8]) -> Ordering + Sync,
        key: Key,
    ) -> Result<Vec<u8>, Error> {
        let out = self.0.join("out");
        let sorted = snelsort::extsort::sort(
            inputs,
            &mut Output::open(&out).unwrap(),
            &merging(FORMAT, compare, key),
            Budget::new(RUN),
            batch,
            scratch,
            snelsort::strsort::sorted_positions,
            None,
        );
        assert!(
            sorted?.is_none(),
            "a sort without a hand back writes the output"
        );
        Ok(fs::read(out).unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `numbers` returns the numbers below `lines` in order, the output of every merge and sort here.
fn numbers(lines: usize) -> Vec<u8> {
    let lines = (0..lines).map(|number| format!("{number:07}\n"));
    lines.collect::<String>().into_bytes()
}

#[test]
fn an_error_names_the_file_or_the_folder() {
    let folder = Folder::new("errors");
    let missing = folder.0.join("missing");
    let read = folder.merge(
        &[Input::Path(missing.clone())],
        Batch::default(),
        Ord::cmp,
        None,
    );
    assert!(matches!(read, Err(Error::Open { path, .. }) if path == missing));

    let shut = folder.0.join("shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).unwrap();
    let scratch = Scratch::new(shut.clone());
    let inputs = folder.inputs(1, 40_000);
    let refused = folder.sort(&inputs, Batch::default(), &scratch, Ord::cmp, None);
    assert!(matches!(refused, Err(Error::TemporaryFolder { parent, .. }) if parent == shut));
}

/// `open_below` returns the count of files below `folder` that the process holds open.
fn open_below(folder: &Path) -> usize {
    let open = fs::read_dir("/proc/self/fd").unwrap().flatten();
    let target = open.filter_map(|entry| fs::read_link(entry.path()).ok());
    target.filter(|path| path.starts_with(folder)).count()
}

/// A batch of two holds two inputs, the file of the batch and the output open.
#[test]
fn a_merge_and_a_sort_hold_no_more_files_open_than_the_batch_allows() {
    let (folder, most) = (Folder::new("open"), AtomicUsize::new(0));
    let compare = |a: &[u8], b: &[u8]| {
        most.fetch_max(open_below(&folder.0), Atomic::Relaxed);
        a.cmp(b)
    };
    let batch = Batch::new(2).unwrap();
    let merged = folder.merge(&folder.inputs(60, 1_200), batch, compare, None);
    assert_eq!(merged.unwrap(), numbers(1_200));
    assert!((1..=4).contains(&most.swap(0, Atomic::Relaxed)));
    let sorted = folder.sort(
        &folder.inputs(60, 40_000),
        batch,
        &folder.scratch(),
        compare,
        None,
    );
    assert_eq!(sorted.unwrap(), numbers(40_000));
    assert!((1..=4).contains(&most.load(Atomic::Relaxed)));
}

/// The temporary files hold the lines of the inputs, also of an input that other users cannot read.
#[test]
fn no_other_user_can_open_the_folder_of_the_temporary_files() {
    let (folder, seen) = (Folder::new("private"), AtomicUsize::new(0));
    let compare = |a: &[u8], b: &[u8]| {
        for entry in fs::read_dir(folder.0.join("t")).unwrap().flatten() {
            let rights = entry.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(rights, 0o700);
            seen.fetch_add(1, Atomic::Relaxed);
        }
        a.cmp(b)
    };
    let inputs = folder.inputs(1, 40_000);
    let sorted = folder.sort(&inputs, Batch::default(), &folder.scratch(), compare, None);
    assert_eq!(sorted.unwrap(), numbers(40_000));
    assert!(seen.into_inner() > 0);
}

/// Each compress program that reads a temporary file waits for three others, so a merge that takes
/// one program after the other never ends.
#[test]
fn the_compress_programs_of_one_merge_run_at_the_same_time() {
    let folder = Folder::new("programs");
    let (program, running) = (folder.0.join("program"), folder.0.join("running"));
    fs::create_dir(&running).unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = -d ]; then\n  : > '{0}'/$$\n  i=0\n  \
         while [ \"$(ls '{0}' | wc -l)\" -lt 4 ]; do i=$((i + 1)); [ $i -lt 400 ] || exit 1; sleep 0.05; done\n\
         fi\nexec cat\n",
        running.display()
    );
    // Another process writes the program: Linux starts no program that a process holds open.
    let source = folder.0.join("source");
    fs::write(&source, script).unwrap();
    let installed = Command::new("install")
        .args(["-m", "755"])
        .args([&source, &program])
        .status();
    assert!(installed.unwrap().success());
    let scratch = folder.scratch().compressing(program.into_os_string());
    let sorted = folder.sort(
        &folder.inputs(3, 80_000),
        Batch::default(),
        &scratch,
        Ord::cmp,
        None,
    );
    assert_eq!(sorted.unwrap(), numbers(80_000));
    assert_eq!(fs::read_dir(folder.0.join("t")).unwrap().count(), 0);
}

#[test]
fn a_key_is_built_once_for_each_line() {
    let folder = Folder::new("keys");
    let built = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&built);
    let key: Key = Some(Arc::new(move |line, key| {
        counted.fetch_add(1, Atomic::Relaxed);
        key.extend_from_slice(line);
    }));
    let merged = folder.merge(
        &folder.inputs(10, 1_000),
        Batch::default(),
        Ord::cmp,
        key.clone(),
    );
    assert_eq!(merged.unwrap(), numbers(1_000));
    assert_eq!(built.swap(0, Atomic::Relaxed), 1_000);
    for lines in [10_000, 40_000] {
        let inputs = folder.inputs(1, lines);
        let sorted = folder.sort(
            &inputs,
            Batch::default(),
            &folder.scratch(),
            Ord::cmp,
            key.clone(),
        );
        assert_eq!(sorted.unwrap(), numbers(lines));
        assert_eq!(built.swap(0, Atomic::Relaxed), lines);
    }
}

/// A merge with a failed write ends, also for an input without an end and for an input that stays
/// open without another byte.
#[test]
fn a_failed_write_ends_a_merge_of_inputs_that_never_end() {
    let folder = Folder::new("endless");
    let silent = folder.0.join("silent");
    let made = Command::new("mkfifo").arg(&silent).status();
    assert!(made.unwrap().success());
    // The test holds the pipe open. The pipe takes the bytes of one buffer without a reader.
    let mut pipe = File::options()
        .read(true)
        .write(true)
        .open(&silent)
        .unwrap();
    pipe.write_all(&[0; RUN]).unwrap();
    for inputs in [vec!["/dev/zero".into(), silent], vec!["/dev/zero".into()]] {
        let inputs: Vec<Input> = inputs.into_iter().map(Input::Path).collect();
        let (scratch, (answer, answered)) = (folder.scratch(), mpsc::channel());
        thread::spawn(move || {
            let mut full = Output::open(Path::new("/dev/full")).unwrap();
            let format = Format {
                terminator: 0,
                unique: false,
            };
            let (merging, batch) = (merging(format, Ord::cmp, None), Batch::default());
            let merged = snelsort::extsort::merge(&inputs, &mut full, &merging, batch, &scratch);
            answer.send(merged).unwrap();
        });
        let merged = answered
            .recv_timeout(Duration::from_secs(20))
            .expect("the merge ends");
        assert!(matches!(merged, Err(Error::Write(_))));
    }
}

/// A panic of the function that builds a key fails the merge, and no line is lost in silence.
#[test]
fn a_panic_on_the_thread_of_an_input_fails_the_merge() {
    let folder = Folder::new("panic");
    let key: Key = Some(Arc::new(|line, _| {
        assert_ne!(line, b"0000001", "the planted panic")
    }));
    let merged = folder.merge(&folder.inputs(2, 2), Batch::default(), Ord::cmp, key);
    assert!(matches!(merged, Err(Error::Read(_))));
}
