//! Parts that several threads make ahead of one thread that takes the parts in order.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError, mpsc};
use std::thread;

use crate::strsort::joined;

/// The parts of each thread that stand in memory: the part in work, and parts that wait.
const PARTS_PER_THREAD: usize = 2;

/// The end that stops every thread.
const STOPPED: usize = 0;

/// The end of the parts that a thread may start.
struct Limit {
    /// The end, or [`STOPPED`].
    end: Mutex<usize>,
    moved: Condvar,
}

impl Limit {
    /// `set` moves the end to `end`.
    fn set(&self, end: usize) {
        *self.end.lock().unwrap_or_else(PoisonError::into_inner) = end;
        self.moved.notify_all();
    }

    /// `allows` waits until the part `number` stands in front of the end, and returns false for a
    /// stop.
    fn allows(&self, number: usize) -> bool {
        let end = self.end.lock().unwrap_or_else(PoisonError::into_inner);
        let waits = |end: &mut usize| *end <= number && *end != STOPPED;
        let waited = self.moved.wait_while(end, waits);
        *waited.unwrap_or_else(PoisonError::into_inner) != STOPPED
    }
}

/// `in_order` makes the parts below `count` with `make` on `threads` threads, and hands the parts
/// in order to `take` on the calling thread. The first answer of `take` that is not None ends the
/// work and comes back.
///
/// # Panics
///
/// A panic of `make` comes back on the calling thread.
pub(crate) fn in_order<Part: Send, Answer>(
    count: usize,
    threads: usize,
    make: impl Fn(usize) -> Part + Sync,
    mut take: impl FnMut(usize, Part) -> Option<Answer>,
) -> Option<Answer> {
    let ahead = threads * PARTS_PER_THREAD;
    let (next, limit) = (
        AtomicUsize::new(0),
        Limit {
            end: Mutex::new(ahead),
            moved: Condvar::new(),
        },
    );
    thread::scope(|scope| {
        let (sender, made) = mpsc::channel();
        let mut workers = Vec::with_capacity(threads.min(count));
        for _ in 0..threads.min(count) {
            let (sender, next, limit, make) = (sender.clone(), &next, &limit, &make);
            workers.push(scope.spawn(move || {
                loop {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    if number >= count || !limit.allows(number) {
                        return;
                    }
                    let part = catch_unwind(AssertUnwindSafe(|| make(number)));
                    if sender.send((number, part)).is_err() {
                        return;
                    }
                }
            }));
        }
        let mut answer = None;
        let mut waiting = BTreeMap::new();
        for number in 0..count {
            while !waiting.contains_key(&number) {
                let (other, part) = made.recv().expect("a thread for each part");
                waiting.insert(other, part);
            }
            let part = waiting.remove(&number).expect("the next part");
            let part = part.unwrap_or_else(|panic| {
                limit.set(STOPPED);
                resume_unwind(panic)
            });
            answer = take(number, part);
            if answer.is_some() {
                break;
            }
            limit.set(number + 1 + ahead);
        }
        limit.set(STOPPED);
        workers.into_iter().for_each(joined);
        answer
    })
}

#[cfg(test)]
mod tests {
    use super::{PARTS_PER_THREAD, in_order};
    use std::panic::catch_unwind;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn the_parts_come_in_order_and_few_parts_wait() {
        for threads in [1, 3, 8] {
            let (taken, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let make = |number: usize| {
                std::thread::sleep(Duration::from_micros(number as u64 * 7 % 50));
                most.fetch_max(number - taken.load(Ordering::SeqCst), Ordering::SeqCst);
                number * 2
            };
            let mut parts = Vec::new();
            let answer: Option<()> = in_order(200, threads, make, |number, part| {
                taken.store(number, Ordering::SeqCst);
                parts.push(part);
                None
            });
            assert!(answer.is_none() && parts.iter().copied().eq((0..200).map(|part| part * 2)));
            assert!(most.into_inner() <= threads * PARTS_PER_THREAD);
        }
    }

    #[test]
    fn an_answer_and_a_panic_end_the_work() {
        let made = AtomicUsize::new(0);
        let make = |number: usize| {
            made.fetch_add(1, Ordering::SeqCst);
            assert_ne!(number, 50, "the planted panic");
            number
        };
        let answer = in_order(1_000, 4, make, |number, _| (number == 20).then_some(number));
        assert_eq!(answer, Some(20));
        assert!(made.load(Ordering::SeqCst) <= 21 + 4 * PARTS_PER_THREAD);
        let ends = catch_unwind(|| in_order(1_000, 4, make, |_, _| None::<()>));
        assert!(ends.is_err());
    }
}
