//! The end of a run at a pipe without a reader.
//!
//! The start of a Rust program ignores `SIGPIPE`, so a write to such a pipe fails. The reference
//! takes the signal back where the parent does not ignore the signal, by `src/lib.rs` of
//! `uucore_procs` 0.10.0 and `src/lib/features/signals.rs` of `uucore` 0.10.0 (commit 28b6856d, MIT
//! license). So the signal ends the reference at the write. `snelsort` removes the temporary files
//! first, and then ends by the signal.
//!
//! A parent that ignores the signal, such as a service of `systemd`, gets the message about a
//! failed write, from both programs.

#![cfg_attr(
    target_os = "linux",
    allow(
        unsafe_code,
        reason = "only the C library knows the signals of the parent and raises a signal"
    )
)]

use std::io::{self, ErrorKind};
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};

/// The status that a shell reports for a program that `SIGPIPE` ended.
const CLOSED_PIPE: i32 = 141;

/// Whether the parent ignores `SIGPIPE`.
static IGNORED: AtomicBool = AtomicBool::new(false);

/// The loader calls each function of the section in front of the start of Rust.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(link_section = ".init_array")]
static LOOK: extern "C" fn() = look;

/// `look` reads the answer to `SIGPIPE` that the parent left.
#[cfg(target_os = "linux")]
extern "C" fn look() {
    let mut answer = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: the null pointer changes no answer, and `answer` has the room for the old answer.
    if unsafe { libc::sigaction(libc::SIGPIPE, std::ptr::null(), answer.as_mut_ptr()) } == 0 {
        // SAFETY: the call succeeded, so the C library filled `answer`.
        let answer = unsafe { answer.assume_init() };
        IGNORED.store(answer.sa_sigaction == libc::SIG_IGN, Ordering::Relaxed);
    }
}

/// `end` returns the function that ends the run at a closed pipe, or None where the parent ignores
/// `SIGPIPE`.
pub(crate) fn end() -> Option<fn() -> !> {
    (!IGNORED.load(Ordering::Relaxed)).then_some(end_by_the_signal as fn() -> !)
}

/// `end_at` ends the run where `error` is the answer of a closed pipe. Every other failure of a
/// message changes nothing.
pub(crate) fn end_at(error: &io::Error) {
    if let Some(end) = end().filter(|_| error.kind() == ErrorKind::BrokenPipe) {
        end()
    }
}

/// `end_by_the_signal` removes the temporary files and ends the program by `SIGPIPE`.
fn end_by_the_signal() -> ! {
    snelsort::extsort::remove_temporary_files();
    #[cfg(target_os = "linux")]
    // SAFETY: both calls take a valid signal, and the default answer runs no code of the program.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::raise(libc::SIGPIPE);
    }
    // Only a parent that blocks the signal, or another system, gets here.
    process::exit(CLOSED_PIPE)
}
