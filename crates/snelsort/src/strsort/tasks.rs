//! Tasks that several threads share.
//!
//! A task can cut the work in two and add one half as a new task. The halves can differ in length,
//! so no thread belongs to a half: a free thread takes the task that waits longest, which is mostly
//! one of the longest tasks.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use crate::strsort::joined;

/// The tasks of one [`run`].
pub(crate) struct Tasks<Task> {
    open: Mutex<Open<Task>>,
    changed: Condvar,
}

struct Open<Task> {
    waiting: VecDeque<Task>,
    /// The count of the waiting tasks and of the tasks in work.
    count: usize,
}

impl<Task> Tasks<Task> {
    /// `add` adds a task for the next free thread.
    pub(crate) fn add(&self, task: Task) {
        let mut open = self.open();
        open.waiting.push_back(task);
        open.count += 1;
        drop(open);
        self.changed.notify_one();
    }

    fn open(&self) -> MutexGuard<'_, Open<Task>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `next` returns the task that `take` takes out of the waiting tasks. Without a waiting task,
    /// the call waits for a task in work, which can add tasks. None stands for the end.
    fn next(&self, take: fn(&mut VecDeque<Task>) -> Option<Task>) -> Option<Task> {
        let may_come = |open: &mut Open<Task>| open.waiting.is_empty() && open.count > 0;
        let open = self.changed.wait_while(self.open(), may_come);
        take(&mut open.unwrap_or_else(PoisonError::into_inner).waiting)
    }
}

/// The drop ends one task in work, also after a panic of the thread. Without the drop, the other
/// threads would wait for ever.
struct InWork<'run, Task>(&'run Tasks<Task>);

impl<Task> Drop for InWork<'_, Task> {
    fn drop(&mut self) {
        let mut open = self.0.open();
        open.count -= 1;
        if open.count == 0 {
            drop(open);
            self.0.changed.notify_all();
        }
    }
}

/// `run` calls `work` for each task of `tasks` and for each task that `work` adds, on at most
/// `threads` threads. The calling thread is one of the threads.
pub(crate) fn run<Task: Send>(
    tasks: impl IntoIterator<Item = Task>,
    threads: usize,
    work: impl Fn(Task, &Tasks<Task>) + Sync,
) {
    let waiting = VecDeque::from_iter(tasks);
    let tasks = Tasks {
        open: Mutex::new(Open {
            count: waiting.len(),
            waiting,
        }),
        changed: Condvar::new(),
    };
    // One thread takes the last task, because the data of the last task stand in the cache.
    let take = match threads < 2 {
        true => VecDeque::pop_back,
        false => VecDeque::pop_front,
    };
    let work = || {
        while let Some(task) = tasks.next(take) {
            let _in_work = InWork(&tasks);
            work(task, &tasks);
        }
    };
    if threads < 2 {
        return work();
    }
    thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(work)).collect();
        work();
        others.into_iter().for_each(joined);
    });
}

#[cfg(test)]
mod tests {
    use std::panic::catch_unwind;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn each_task_and_each_added_task_runs_once() {
        for threads in [1, 2, 5] {
            let sum = AtomicUsize::new(0);
            // A task of more than one number cuts the numbers in two.
            run([0..1_000, 1_000..1_001], threads, |mut task, tasks| {
                while task.len() > 1 {
                    let middle = task.start + task.len() / 3 + 1;
                    tasks.add(middle..task.end);
                    task.end = middle;
                }
                sum.fetch_add(task.sum::<usize>(), Ordering::Relaxed);
            });
            assert_eq!(sum.into_inner(), 1_000 * 1_001 / 2, "{threads} threads");
        }
    }

    #[test]
    fn a_panic_of_one_task_ends_the_run() {
        for threads in [1, 4] {
            let ended = catch_unwind(|| {
                run(0..100, threads, |task, _| assert!(task != 7));
            });
            assert!(ended.is_err(), "{threads} threads");
        }
    }
}
