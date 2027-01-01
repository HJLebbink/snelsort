//! The rule that the libraries wait for every thread that ends. The test takes the place of
//! `pthread_detach` of the C library, which the drop of a handle calls, and counts the calls.
//! `joined` in `src/strsort.rs` tells why no thread may get the call.

#![cfg(target_os = "linux")]
#![allow(unsafe_code, reason = "the test replaces a function of the C library")]

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use snelsort::extsort::{Batch, Budget, ByPairs, Format, Input, Merging, Output, Scratch};
use snelsort::strsort::{file, lines};
use snelsort_testkit::Folder;

/// The threads of the test.
const THREADS: usize = 4;

/// The lines of a sort in memory, enough for a second thread in every step.
const LINES: usize = 200_000;

/// The files of a merge, enough for a merge in parts, and the bytes of one file.
const FILES: usize = 9;
const BYTES: usize = 160_000;

/// The calls of [`pthread_detach`].
static DETACHED: AtomicUsize = AtomicUsize::new(0);

/// `pthread_detach` counts a call, and leaves the thread alone.
#[unsafe(no_mangle)]
extern "C" fn pthread_detach(_thread: usize) -> i32 {
    DETACHED.fetch_add(1, Ordering::Relaxed);
    0
}

/// `detached` returns the count of threads that `step` detached.
fn detached(step: impl FnOnce()) -> usize {
    let before = DETACHED.load(Ordering::Relaxed);
    step();
    DETACHED.load(Ordering::Relaxed) - before
}

#[test]
fn every_thread_that_ends_is_joined() {
    let folder = Folder::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "threads");
    let text: String = (0..LINES).map(|number| format!("{number:07}\n")).collect();
    let input = |number: usize| {
        let path = folder.path().join(format!("f{number}"));
        fs::write(&path, &text[..BYTES]).unwrap();
        Input::Path(path)
    };
    let inputs: Vec<Input> = (0..FILES).map(input).collect();
    let open = || Output::open(&folder.path().join("out")).unwrap();
    let scratch = || Scratch::new(folder.path().to_path_buf());
    let merging = |threads| Merging {
        format: Format {
            terminator: b'\n',
            unique: false,
        },
        compare: |one: &[u8], two: &[u8]| one.cmp(two),
        key: None,
        print: None,
        by_pairs: ByPairs::NoLine,
        threads,
    };
    let batch = Batch::new(FILES).unwrap();
    let merge = |threads| {
        snelsort::extsort::merge(&inputs, &mut open(), &merging(threads), batch, &scratch())
            .unwrap();
    };
    let sort = |scratch: Scratch| {
        let (budget, order) = (Budget::new(BYTES / 3), snelsort::strsort::sorted_positions);
        let (mut out, merging) = (open(), merging(THREADS));
        snelsort::extsort::sort(
            &inputs, &mut out, &merging, budget, batch, &scratch, order, None,
        )
        .unwrap();
    };
    // The thread that waits for a signal starts with the first temporary file, and never ends.
    assert_eq!(detached(|| sort(scratch())), 1, "the first sort");

    let gzip = || scratch().compressing(OsString::from("gzip"));
    let strings = lines::split(text.as_bytes(), b'\n', THREADS);
    let turned: Vec<u64> = (0..LINES as u64).rev().collect();
    let scattered = |number: u64| number.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mixed: Vec<u64> = (0..LINES as u64).map(scattered).collect();
    let less = |one: &u64, two: &u64| one < two;
    let steps: [(&str, &dyn Fn()); 9] = [
        ("a sort through files", &|| sort(scratch())),
        ("a sort through a compress program", &|| sort(gzip())),
        ("a merge on one thread", &|| merge(1)),
        ("a merge on several threads", &|| merge(THREADS)),
        ("a sort of strings", &|| {
            let _ = snelsort::strsort::sorted_positions(&strings, THREADS);
        }),
        ("a write of lines", &|| {
            lines::write_ordered(&mut Vec::new(), &strings, &turned, b'\n', THREADS).unwrap();
        }),
        ("a stable sort by a compare", &|| {
            snelsort::strsort::ordered_by_merging(&mut mixed.clone(), THREADS, less);
        }),
        ("a sort by a compare", &|| {
            snelsort::strsort::ordered_by_partitioning(&mut mixed.clone(), THREADS, less);
        }),
        ("a read of a file", &|| {
            let path = folder.path().join("whole");
            fs::write(&path, &text).unwrap();
            let file = File::open(path).unwrap();
            file::read(&file, &(0..text.len() as u64), THREADS).unwrap();
        }),
    ];
    for (name, step) in steps {
        assert_eq!(detached(step), 0, "{name}");
    }
}
