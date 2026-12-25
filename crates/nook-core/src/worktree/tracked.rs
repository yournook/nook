//! Finding out whether tracked files changed while a setup ran again.
//!
//! A setup that runs again works in a worktree with a commit to check. What it changed there and
//! did not finish would be taken for a change of the task: a recheck would refuse the worktree,
//! and a retry would commit it as the work of the agent. Nook changes nothing itself, because it
//! cannot know whether the setup or a person made a change.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use tokio::task::spawn_blocking;

use crate::Error;
use crate::git::{git, listed};
use crate::prepared::file_hash;

/// How many files an error names.
const MAX_NAMED: usize = 10;

/// What stands for the commit that is checked out among the paths. A person can read it, and no
/// file is likely to have this name.
const HEAD: &str = "HEAD (the commit that is checked out)";

/// The commit of a worktree, and the tracked files that differ from it, also those in its
/// submodules.
#[derive(Debug)]
pub(super) struct Tracked(BTreeMap<PathBuf, State>);

/// How a file differs from the commit.
#[derive(Debug, PartialEq, Eq)]
struct State {
    /// What Git says about it: its modes, and its content in the commit and in the index.
    record: Vec<u8>,
    /// What is on the disk, of which Git says only that it differs.
    content: Option<String>,
    link: Option<PathBuf>,
}

impl Tracked {
    pub(super) async fn look(worktree: &Path) -> Result<Self, Error> {
        let worktree = worktree.to_path_buf();
        spawn_blocking(move || Self::read(&worktree))
            .await
            .expect("comparing the tracked files does not panic")
    }

    fn read(worktree: &Path) -> Result<Self, Error> {
        let mut files = BTreeMap::new();
        add_repository(worktree, Path::new(""), &mut files)?;
        Ok(Self(files))
    }

    /// The paths of what is not the same in `later`.
    pub(super) fn changed_until(&self, later: &Self) -> Vec<PathBuf> {
        let paths: BTreeSet<&PathBuf> = self.0.keys().chain(later.0.keys()).collect();
        let changed = paths.into_iter();
        let changed = changed.filter(|path| self.0.get(*path) != later.0.get(*path));
        changed.cloned().collect()
    }
}

/// Adds what differs in the repository at `below` in `worktree` to `files`.
fn add_repository(
    worktree: &Path,
    below: &Path,
    files: &mut BTreeMap<PathBuf, State>,
) -> Result<(), Error> {
    let args = [
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-ahead-behind",
        "-z",
        "--untracked-files=no",
        "--ignore-submodules=untracked",
        "--no-renames",
    ];
    // Git would write what it finds to the index, and a person can work in the worktree.
    let status = git(&worktree.join(below), args).env("GIT_OPTIONAL_LOCKS", "0");
    for record in status.bytes()?.split(|&byte| byte == 0) {
        let Some((path, is_submodule)) = path_in(record) else {
            continue;
        };
        let path = below.join(path);
        let full = worktree.join(&path);
        let state = State {
            record: record.to_vec(),
            content: file_hash(&full),
            link: fs::read_link(&full).ok(),
        };
        // Git says only that something in a submodule differs. Without its own `.git`, Git would
        // look at the repository around it.
        if is_submodule && fs::symlink_metadata(full.join(".git")).is_ok() {
            add_repository(worktree, &path, files)?;
        }
        files.insert(path, state);
    }
    Ok(())
}

/// The path in a `record` of `git status --porcelain=v2`, and whether it is a submodule. `None`
/// for a line that is about no file and no commit.
fn path_in(record: &[u8]) -> Option<(&Path, bool)> {
    if record.starts_with(b"# branch.oid ") {
        return Some((Path::new(HEAD), false));
    }
    let count = match record.first()? {
        b'1' => 9,
        // It has a conflict.
        b'u' => 11,
        _ => return None,
    };
    let mut fields = record.splitn(count, |&byte| byte == b' ');
    let is_submodule = fields.nth(2)?.starts_with(b"S");
    let path = Path::new(OsStr::from_bytes(fields.last()?));
    Some((path, is_submodule))
}

/// The first of `paths`, for an error, and how many there are besides.
pub(super) fn named(paths: &[PathBuf]) -> String {
    let first = paths.iter().take(MAX_NAMED);
    let first: Vec<_> = first.map(|path| path.to_string_lossy()).collect();
    let mut named = listed(&first).replace('\n', ", ");
    if paths.len() > MAX_NAMED {
        let _ = write!(named, ", and {} more", paths.len() - MAX_NAMED);
    }
    named
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    /// A repository with the submodule `sub`. The files `edited` and `sub/edited` differ from the
    /// commit already.
    fn repo(home: &TempHome) -> TestRepo {
        let library = TestRepo::init(home.path().join("library"));
        library.write("edited", "x\n").write("clean", "x\n");
        library.commit("a library");
        let repo = TestRepo::init(home.path().join("repo"));
        for path in ["clean", "edited", "link", "src/file"] {
            repo.write(path, "x\n");
        }
        repo.write(".gitignore", "ignored\n");
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, "sub"];
        repo.git(&[&["-c", "protocol.file.allow=always"][..], &add].concat());
        repo.commit("initial commit");
        repo.write("edited", "of the agent\n");
        repo.write("sub/edited", "of the agent\n");
        repo
    }

    fn changed_by(change: impl FnOnce(&TestRepo)) -> Vec<String> {
        let home = TempHome::new();
        let repo = repo(&home);
        let before = Tracked::read(repo.path()).unwrap();
        change(&repo);
        let changed = before.changed_until(&Tracked::read(repo.path()).unwrap());
        let changed = changed.iter().map(|path| path.to_str().unwrap().to_owned());
        changed.collect()
    }

    fn writes(path: &str, contents: &str) -> impl FnOnce(&TestRepo) {
        move |repo| {
            repo.write(path, contents);
        }
    }

    #[test]
    fn every_change_of_a_tracked_file_is_found() {
        assert_eq!(changed_by(writes("clean", "y\n")), ["clean"]);
        let deletes = |repo: &TestRepo| {
            repo.delete("clean");
        };
        assert_eq!(changed_by(deletes), ["clean"]);
        let executable = |repo: &TestRepo| {
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(repo.path().join("clean"), mode).unwrap();
        };
        assert_eq!(changed_by(executable), ["clean"]);
        assert_eq!(changed_by(writes(".gitignore", "*\n")), [".gitignore"]);
        let to_link = |repo: &TestRepo| {
            repo.delete("link");
            symlink("clean", repo.path().join("link")).unwrap();
        };
        assert_eq!(changed_by(to_link), ["link"]);
        for option in ["--force", "--intent-to-add"] {
            let adds = |repo: &TestRepo| {
                repo.write("new", "y\n");
                repo.git(&["add", option, "new"]);
            };
            assert_eq!(changed_by(adds), ["new"], "{option}");
        }
    }

    /// Git says the same about such a file before and after it.
    #[test]
    fn another_change_of_a_file_that_differed_before_is_found() {
        for path in ["edited", "sub/edited"] {
            assert_eq!(changed_by(writes(path, "of the setup\n")), [path]);
        }
        let adds = |repo: &TestRepo| {
            repo.git(&["add", "edited"]);
        };
        assert_eq!(changed_by(adds), ["edited"]);
        let home = TempHome::new();
        let repo = repo(&home);
        let link_to = |target: &str| {
            fs::remove_file(repo.path().join("link")).unwrap();
            symlink(target, repo.path().join("link")).unwrap();
            Tracked::read(repo.path()).unwrap()
        };
        let (before, later) = (link_to("clean"), link_to("edited"));
        assert_eq!(before.changed_until(&later), [PathBuf::from("link")]);
    }

    #[test]
    fn a_commit_is_found_also_one_in_a_submodule() {
        let commits = |repo: &TestRepo| drop(repo.commit("of the setup"));
        assert_eq!(changed_by(commits), [HEAD, "edited"]);
        let in_submodule = |repo: &TestRepo| {
            let sub = repo.path().join("sub");
            let sub = ["-C", sub.to_str().unwrap()];
            repo.git(&[&sub[..], &["commit", "-qam", "of the setup"]].concat());
        };
        let head = format!("sub/{HEAD}");
        assert_eq!(changed_by(in_submodule), ["sub", &head, "sub/edited"]);
    }

    #[test]
    fn untracked_files_are_no_change_also_in_a_submodule() {
        let builds = |repo: &TestRepo| {
            for path in ["new", "ignored", "src/new", "sub/new"] {
                repo.write(path, "y\n");
            }
            // The same content, written again.
            repo.write("clean", "x\n").write("edited", "of the agent\n");
        };
        assert_eq!(changed_by(builds), Vec::<String>::new());
    }

    #[test]
    fn a_path_is_read_with_all_its_bytes_also_with_a_conflict() {
        let path = Path::new(OsStr::from_bytes(b"a \xff b"));
        let changed = b"1 .M N... 100644 100644 100644 c0de c0de a \xff b";
        assert_eq!(path_in(changed), Some((path, false)));
        let submodule = b"1 .M S.M. 160000 160000 160000 c0de c0de a \xff b";
        assert_eq!(path_in(submodule), Some((path, true)));
        let conflict = b"u UU N... 100644 100644 100644 100644 c0 c1 c2 a \xff b";
        assert_eq!(path_in(conflict), Some((path, false)));
        for other in [&b""[..], b"# branch.head main", b"? new"] {
            assert_eq!(path_in(other), None);
        }
    }

    #[test]
    fn an_error_names_ten_files_at_most() {
        let paths: Vec<_> = (1..=12)
            .map(|number| PathBuf::from(number.to_string()))
            .collect();
        assert_eq!(named(&paths[..1]), "1");
        assert_eq!(named(&paths[..10]), "1, 2, 3, 4, 5, 6, 7, 8, 9, 10");
        let all = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, and 2 more";
        assert_eq!(named(&paths), all);
    }
}
