//! Repositories that many tests begin with. Each is built once for a test binary, and a
//! test gets a copy of the files, which starts no process. Only a copied commit needs one,
//! to refresh its index.
//!
//! They are in a directory next to the test binary and not in memory, because nextest,
//! and with it `cargo mutants`, runs every test in a process of its own. A binary that was
//! built again begins with none, because the code that builds them may have changed.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

/// Names another directory for them, for a test of how they are built.
const DIRECTORY: &str = "NOOK_TEST_REPOSITORIES";

/// The directory `name`, which `fill` fills if no test of this binary did so before. It
/// is given an empty directory. The result must not be changed, only [copied](copy).
#[track_caller]
pub(crate) fn once(name: &str, fill: impl FnOnce(&Path)) -> PathBuf {
    static SHARED: OnceLock<PathBuf> = OnceLock::new();
    let shared = SHARED.get_or_init(|| match std::env::var_os(DIRECTORY) {
        Some(directory) => directory.into(),
        None => directory_of(&std::env::current_exe().expect("test binary should be known")),
    });
    fs::create_dir_all(shared).expect("directory for repositories should be created");
    let built = shared.join(name);
    if !built.exists() {
        let lock = File::create(built.with_extension("lock")).expect("lock should be created");
        lock.lock().expect("lock should be taken");
        // Another test may have built it meanwhile.
        if !built.exists() {
            let new = built.with_extension("new");
            // Left by a test that was killed.
            let _ = fs::remove_dir_all(&new);
            fs::create_dir(&new).expect("directory should be created");
            fill(&new);
            fs::rename(&new, &built).expect("directory should be renamed");
        }
    }
    built
}

/// The directory for the repositories of the test binary `binary` as it was built last.
/// Deletes those of earlier builds.
fn directory_of(binary: &Path) -> PathBuf {
    let built = fs::metadata(binary).and_then(|metadata| metadata.modified());
    let built = built.expect("test binary should have a time");
    let built = built.duration_since(UNIX_EPOCH).expect("it is after 1970");
    let mut of_binary = binary.as_os_str().to_owned();
    of_binary.push(".repositories");
    let of_binary = PathBuf::from(of_binary);
    let directory = of_binary.join(built.as_nanos().to_string());
    for earlier in fs::read_dir(&of_binary).into_iter().flatten().flatten() {
        if earlier.path() != directory {
            // Another test may be deleting it too.
            let _ = fs::remove_dir_all(earlier.path());
        }
    }
    directory
}

/// Copies the files in `from` to `to`, which is created if needed.
#[track_caller]
pub(crate) fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("directory should be created");
    for entry in fs::read_dir(from).expect("directory should be read") {
        let entry = entry.expect("directory should be read");
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() {
            copy(&from, &to);
        } else {
            fs::copy(&from, &to).expect("file should be copied");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::time::{Duration, UNIX_EPOCH};

    use super::directory_of;
    use crate::TempHome;

    #[test]
    fn a_binary_that_was_built_again_begins_with_no_repositories() {
        let home = TempHome::new();
        let binary = home.path().join("all-1234");
        let build_at = |second| {
            let time = UNIX_EPOCH + Duration::from_secs(second);
            File::create(&binary).unwrap().set_modified(time).unwrap();
        };
        build_at(1);
        let first = directory_of(&binary);
        fs::create_dir_all(first.join("a repository")).unwrap();
        assert_eq!(directory_of(&binary), first);
        assert!(first.join("a repository").exists(), "it is still the same");

        build_at(2);
        let second = directory_of(&binary);

        assert_ne!(second, first);
        assert!(!first.exists());
    }
}
