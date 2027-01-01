//! The folders and the files of the temporary data, and the removal.
//!
//! Each merge and each sort makes one private folder in the folder of the caller, and names the
//! files by number, as `src/tmp_dir.rs` of `uu_sort` 0.10.0 (commit 28b6856d, MIT license). The
//! folder goes at the end of the work, at a failure, and at a signal that ends the program.

use std::collections::hash_map::DefaultHasher;
use std::fs::{self, DirBuilder, File};
use std::hash::{Hash, Hasher};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::extsort::{Error, Scratch};

/// The count of private folders of the process, for a new name each time.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The private folders of the running merges and sorts. Every change of a folder holds the lock.
/// The signal thread takes the lock, removes the folders and ends the program with the lock.
static TEMP: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The start of the name of a private folder.
const PREFIX: &str = "sortnet";

/// The files that the reference keeps free during a merge: the file of a merged batch, two files
/// for the signals, and one file more.
pub(crate) const RESERVED: usize = 4;

/// `hold` takes the lock of the private folders.
fn hold() -> MutexGuard<'static, Vec<PathBuf>> {
    TEMP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `remove_temporary_files` removes the private folders of every running merge and sort. A
/// program that ends in the middle of a merge or a sort calls the function first.
pub fn remove_temporary_files() {
    hold().drain(..).for_each(|path| remove_folder(&path));
}

/// `remove_folder` removes the files of the folder `path`, and the folder. A second thread can
/// remove the folder first.
fn remove_folder(path: &Path) {
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        let _ = fs::remove_file(entry.path());
    }
    let _ = fs::remove_dir(path);
}

/// `remove` removes the temporary file at `path`. The thread of a signal can remove the file first.
pub(crate) fn remove(path: Option<PathBuf>) {
    let _ = path.map(fs::remove_file);
}

/// The temporary files of one merge or sort.
pub(crate) struct Temp {
    /// The private folder, from the first file on.
    folder: Option<PathBuf>,
    /// The count of made files, the name of the next file.
    made: usize,
}

impl Temp {
    pub(crate) fn new() -> Temp {
        Temp {
            folder: None,
            made: 0,
        }
    }

    /// `reserve` returns the private folder, and makes the folder at the first call. The reference
    /// asks for the folder at the start of the second run, also where every line stays in memory.
    pub(crate) fn reserve(&mut self, scratch: &Scratch) -> Result<&Path, Error> {
        let folder = match self.folder.take() {
            Some(folder) => folder,
            None => make_folder(&scratch.folder)?,
        };
        Ok(self.folder.insert(folder))
    }

    /// `file` makes the next temporary file and returns the open file and the path.
    pub(crate) fn file(&mut self, scratch: &Scratch) -> Result<(File, PathBuf), Error> {
        let name = self.made.to_string();
        let path = self.reserve(scratch)?.join(name);
        self.made += 1;
        let held = hold();
        let file = File::create(&path);
        drop(held);
        Ok((file.map_err(Error::TemporaryFile)?, path))
    }
}

impl Drop for Temp {
    /// The drop takes the lock also without a folder. The thread of a signal can hold the lock, and
    /// then removes the folders and ends the program, as `TmpDirWrapper::wait_if_signal` of the
    /// reference awaits.
    fn drop(&mut self) {
        let mut held = hold();
        if let Some(folder) = &self.folder {
            held.retain(|path| path != folder);
            remove_folder(folder);
        }
    }
}

/// `make_folder` makes a private folder in `parent` and returns the path. The name is not
/// guessable: a hash of the process, a count, and the address of the code. An error names
/// `parent`, the folder of the caller.
fn make_folder(parent: &Path) -> Result<PathBuf, Error> {
    // A signal that comes between the folder and the handler would leave the folder behind.
    #[cfg(unix)]
    remove_at_a_signal();
    loop {
        let drawn = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut hasher = DefaultHasher::new();
        (process::id(), drawn, make_folder as *const () as usize).hash(&mut hasher);
        let name = format!("{PREFIX}-{}-{:016x}", process::id(), hasher.finish());
        let path = parent.join(name);
        let mut held = hold();
        match make_private(&path) {
            Ok(()) => {
                held.push(path.clone());
                return Ok(path);
            }
            Err(source) if source.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => {
                let parent = parent.to_path_buf();
                return Err(Error::TemporaryFolder { parent, source });
            }
        }
    }
}

/// `make_private` makes the folder `path`, which no other user can open. The files of the folder
/// hold the lines of the inputs, also of an input that other users cannot read.
fn make_private(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut, reason = "only Unix has the rights"))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// `open` opens the temporary file at `path` for a read.
pub(crate) fn open(path: &Path) -> Result<File, Error> {
    File::open(path).map_err(Error::TemporaryFile)
}

/// `remove_at_a_signal` starts, once for the process, the thread that removes the private folders
/// at `SIGHUP`, `SIGINT` or `SIGTERM` and ends the program with the status 2.
///
/// The reference installs the handlers with the first temporary file, in `init_tmp_dir`, and goes
/// on without handlers where the system refuses. So a run that needs no folder dies by the signal.
/// A thread does the work, because the removal takes a lock and allocates, which a signal handler
/// must not do. The thread waits without an open file, so a run works under a small limit of files.
#[cfg(unix)]
fn remove_at_a_signal() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = ctrlc::set_handler(|| {
            // A merge or a sort that ends waits for the lock in the drop of `Temp`.
            let mut held = hold();
            held.drain(..).for_each(|path| remove_folder(&path));
            process::exit(2);
        });
    });
}

/// `descriptor_limit` returns the count of file descriptors that the process may hold open, or
/// None without a known limit.
#[must_use]
pub fn descriptor_limit() -> Option<usize> {
    let text = fs::read_to_string("/proc/self/limits").ok()?;
    let line = text
        .lines()
        .find(|line| line.starts_with("Max open files"))?;
    line.split_whitespace().nth(3)?.parse().ok()
}

/// `free_files` returns the count of files that the process can open beside the open files and
/// `kept` files, or None without a known limit. The folder `/proc/self/fd` is open during the
/// count, and counts as in the reference.
pub(crate) fn free_files(kept: usize) -> Option<usize> {
    let limit = descriptor_limit()?;
    let entries = fs::read_dir("/proc/self/fd").ok();
    let open = entries.map_or(3, |entries| entries.flatten().count());
    Some(limit.saturating_sub(open.saturating_add(kept)))
}
