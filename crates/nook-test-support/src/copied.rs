//! Homes that many tests begin with. One test of a binary fills a home, and the others get a
//! copy of its files, see `shared.rs` for where they are kept.

use std::ffi::{OsStr, OsString};
use std::fs::{self, Permissions};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::git::git;
use crate::home::TempHome;
use crate::shared::once;

/// How a `.git` is called while it is kept. It is below `target/`, and Nook does not remove build
/// output with a repository in it.
const GIT: (&str, &str) = (".git", "kept.git");

/// How the file of a database of `SQLite` begins.
const DATABASE: &[u8] = b"SQLite format 3\0";

/// The home that a [copy](TempHome::copy_of) was made from.
#[derive(Debug)]
pub struct Original {
    /// Where it was.
    pub path: PathBuf,
    /// How long ago it was filled.
    pub age: Duration,
}

impl TempHome {
    /// A new home with the files of the one that `fill` returns. `fill` is called only if no test
    /// of this binary did so before with the same `begins`, which has to name everything that the
    /// files depend on.
    ///
    /// The path of the original is replaced by that of the copy in the contents of files and in
    /// the targets of links, and every file is as new as the copy. Git has looked at the files of
    /// each repository since then. The caller has to do the rest:
    ///
    /// - A database of `SQLite` is copied as it is, because a page can end within the path.
    ///   Nothing may have it open when `fill` returns.
    /// - Git compresses its objects, so the path must not be in a commit.
    ///
    /// # Panics
    ///
    /// Panics if a file cannot be copied, or is neither a file, a directory, nor a link.
    #[track_caller]
    pub fn copy_of(begins: &[&str], fill: impl FnOnce() -> Self) -> (Self, Original) {
        let mut hasher = DefaultHasher::new();
        begins.hash(&mut hasher);
        let kept = once(&format!("home-{:016x}", hasher.finish()), |new| {
            let home = fill();
            let keep = |name: &OsStr| {
                if name == GIT.0 {
                    GIT.1.into()
                } else {
                    name.into()
                }
            };
            copy(home.path(), &new.join("files"), &keep, &|text| text);
            fs::write(new.join("path"), home.path().as_os_str().as_bytes())
                .expect("the path should be written");
            fs::write(new.join("filled"), since_1970().as_millis().to_string())
                .expect("the time should be written");
        });
        let path = fs::read(kept.join("path")).expect("the path should be read");
        let filled = fs::read_to_string(kept.join("filled")).expect("the time should be read");
        let filled = Duration::from_millis(filled.parse().expect("it should be a number"));

        let home = Self::new();
        let to = home.path().as_os_str().as_bytes();
        let name = |name: &OsStr| {
            if name == GIT.1 {
                GIT.0.into()
            } else {
                name.into()
            }
        };
        copy(&kept.join("files"), home.path(), &name, &|text| {
            replace(&text, &path, to)
        });
        refresh(home.path());
        let original = Original {
            path: OsString::from_vec(path).into(),
            // None if the clock was set back.
            age: since_1970().saturating_sub(filled),
        };
        (home, original)
    }
}

fn since_1970() -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("it is after 1970")
}

/// Copies what is in `from` to `to`, with the `name` of each entry and the `text` of each file and
/// each link. The files are written and not cloned, so that they are new.
#[track_caller]
fn copy(
    from: &Path,
    to: &Path,
    name: &dyn Fn(&OsStr) -> OsString,
    text: &dyn Fn(Vec<u8>) -> Vec<u8>,
) {
    fs::create_dir_all(to).expect("the directory should be created");
    for entry in fs::read_dir(from).expect("the directory should be read") {
        let entry = entry.expect("the directory should be read");
        let (from, to) = (entry.path(), to.join(name(&entry.file_name())));
        let metadata = fs::symlink_metadata(&from).expect("the file should be there");
        if metadata.is_symlink() {
            let target = fs::read_link(&from).expect("the link should be read");
            let target = text(target.into_os_string().into_vec());
            symlink(OsString::from_vec(target), &to).expect("the link should be made");
            continue;
        }
        if metadata.is_dir() {
            copy(&from, &to, name, text);
        } else {
            assert!(metadata.is_file(), "{} cannot be copied", from.display());
            let contents = fs::read(&from).expect("the file should be read");
            let contents = if contents.starts_with(DATABASE) {
                contents
            } else {
                text(contents)
            };
            fs::write(&to, contents).expect("the file should be written");
        }
        let mode = Permissions::from_mode(metadata.permissions().mode());
        fs::set_permissions(&to, mode).expect("the mode should be set");
    }
}

/// Lets Git look again at the files of each repository, worktree, and submodule in `dir`, because
/// their indexes have the inodes of the original. What differs from an index stays a change.
#[track_caller]
fn refresh(dir: &Path) {
    for entry in fs::read_dir(dir).expect("the directory should be read") {
        let entry = entry.expect("the directory should be read");
        if entry.file_name() == GIT.0 {
            // That of a worktree or a submodule is a file, which can name a repository that a
            // test has deleted.
            let file = fs::read_to_string(entry.path()).unwrap_or_default();
            let elsewhere = file.strip_prefix("gitdir: ").map(str::trim_end);
            if elsewhere.is_none_or(|place| dir.join(place).exists()) {
                git(dir, &["update-index", "-q", "--refresh"]);
            }
        } else if entry.file_type().expect("it should have a type").is_dir() {
            refresh(&entry.path());
        }
    }
}

/// `text` with `to` in every place of `from`.
fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut rest = text;
    let mut replaced = Vec::new();
    while let Some(at) = rest.windows(from.len()).position(|part| part == from) {
        replaced.extend_from_slice(&rest[..at]);
        replaced.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    replaced.extend_from_slice(rest);
    replaced
}

#[cfg(test)]
mod tests;
