//! The `sort` of uutils for the comparison tests: one finder for every crate, so a machine
//! without the right release fails in front of the first case.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// The release of the `sort` of uutils for every comparison. Another release writes other bytes.
pub const RELEASE: &str = "0.10.0";

/// The command names of the `sort` of uutils, in the order of the search.
pub const NAMES: [&str; 3] = ["sort", "uu-sort", "uusort"];

/// The words of `--version` that name the `sort` of uutils. The name `sort` is also the name of
/// the program of the system.
const MARK: &str = "uutils coreutils";

/// `version_line` returns the first line of `--version` of the program at `path`, or None for a
/// program that does not run or refuses the option.
#[must_use]
pub fn version_line(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    let output = command
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let line = || text.lines().next().unwrap_or_default().to_string();
    output.status.success().then(line)
}

/// `release_of` returns the release in the version line `line`, or None for a line of another
/// program. The release stands behind the bracket that closes the name of the program.
#[must_use]
pub fn release_of(line: &str) -> Option<&str> {
    let (_, after) = line.split_once(MARK)?;
    after.split([')', ' ']).find(|word| !word.is_empty())
}

/// `uutils` returns the path of the `sort` of uutils: the first of [`NAMES`] in a folder of the
/// `PATH` whose `--version` names [`RELEASE`]. The search runs once for the process.
///
/// # Panics
///
/// A `sort` of uutils of another release, and a machine without the `sort` of uutils.
#[must_use]
pub fn uutils() -> PathBuf {
    static FOUND: OnceLock<PathBuf> = OnceLock::new();
    let find = || {
        let folders = std::env::var_os("PATH").unwrap_or_default();
        let in_path = |name: &str| {
            let files = std::env::split_paths(&folders).map(|folder| folder.join(name));
            files.into_iter().find(|path| path.is_file())
        };
        for candidate in NAMES.into_iter().filter_map(in_path) {
            match version_line(&candidate).as_deref().and_then(release_of) {
                None => {}
                Some(RELEASE) => return candidate,
                Some(other) => panic!(
                    "{candidate:?} is the sort of uutils of release {other}, but the comparisons \
                     need release {RELEASE}"
                ),
            }
        }
        panic!("the comparisons need the sort of uutils {RELEASE}: none of {NAMES:?} in the PATH");
    };
    FOUND.get_or_init(find).clone()
}

#[cfg(test)]
mod tests {
    use super::{MARK, RELEASE, release_of};

    #[test]
    fn only_a_version_line_of_uutils_names_a_release() {
        assert_eq!(
            release_of(&format!("sort ({MARK}) {RELEASE}")),
            Some(RELEASE)
        );
        assert_eq!(release_of(&format!("sort ({MARK}) 0.9.9")), Some("0.9.9"));
        assert_eq!(release_of("sort (GNU coreutils) 9.4"), None);
        assert_eq!(release_of(""), None);
    }
}
