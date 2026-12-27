use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::git::{git, without_maintenance};
use crate::home::names_a_home;
use crate::shared::{copy, once};

/// A Git repository whose commit hashes are the same on every run.
///
/// Every Git command it runs is isolated by [`isolate_git`](crate::isolate_git),
/// and the default branch is `main`.
///
/// The steps up to the first commit are the same in many tests, so git does them once for
/// a test binary, and the other tests get a copy of the files, see `shared.rs`.
#[derive(Debug)]
pub struct TestRepo {
    path: PathBuf,
}

impl TestRepo {
    /// Creates `dir` if needed and makes it what `git init -b main` does.
    ///
    /// # Panics
    ///
    /// Panics if the directory or the repository cannot be created.
    #[must_use]
    #[track_caller]
    pub fn init(dir: impl Into<PathBuf>) -> Self {
        let path = dir.into();
        // Not as `.git`, because it is below `target/`, and Nook does not remove build output
        // with a repository in it.
        let empty = once("init", |new| {
            git(new, &["init", "-q", "-b", "main"]);
            // Whoever commits without `set_user` fails, as in CI. Else Git takes the name of the
            // developer, or makes one up on a Mac.
            git(new, &["config", "user.name", ""]);
            without_maintenance(new);
            fs::rename(new.join(".git"), new.join("git")).expect("it should be renamed");
        });
        copy(&empty.join("git"), &path.join(".git"));
        Self { path }
    }

    /// The repository that is at `dir` already, in a [copy](crate::TempHome::copy_of) of a home.
    #[must_use]
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { path: dir.into() }
    }

    /// The working directory of the repository.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs isolated git in the repository and returns its trimmed output.
    ///
    /// # Panics
    ///
    /// Panics with git's standard error if git fails.
    #[track_caller]
    pub fn git(&self, args: &[&str]) -> String {
        match args {
            // Sets an option before the first commit, as many tests do.
            ["config", name, _] if name.starts_with("user.") => {
                self.step(args, || {
                    git(&self.path, args);
                });
                String::new()
            }
            _ => git(&self.path, args),
        }
    }

    /// Gives the repository a name and an email address of its own, as a user would, so that
    /// Nook can commit in it too.
    #[track_caller]
    pub fn set_user(&self) -> &Self {
        self.git(&["config", "user.name", "Dev"]);
        self.git(&["config", "user.email", "dev@example.com"]);
        self
    }

    /// Writes `contents` to `rel_path`, creating parent directories.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    #[track_caller]
    pub fn write(&self, rel_path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> &Self {
        let path = self.path.join(rel_path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent directory should be created");
        }
        std::fs::write(&path, contents).expect("file should be written");
        self
    }

    /// Deletes the file at `rel_path`.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be removed.
    #[track_caller]
    pub fn delete(&self, rel_path: impl AsRef<Path>) -> &Self {
        std::fs::remove_file(self.path.join(rel_path)).expect("file should be removed");
        self
    }

    /// Writes `text` to `nook.toml` at the root of the repository.
    #[track_caller]
    pub fn write_nook_toml(&self, text: &str) -> &Self {
        self.write("nook.toml", text)
    }

    /// Stages every change, commits it with `message`, and returns the hash of
    /// the new commit.
    ///
    /// # Panics
    ///
    /// Panics if there is nothing to commit.
    #[track_caller]
    pub fn commit(&self, message: &str) -> String {
        self.step(&["commit", message], || {
            git(&self.path, &["add", "-A"]);
            git(&self.path, &["commit", "-q", "-m", message]);
        });
        self.head()
    }

    /// Creates a branch at the current commit without switching to it.
    #[track_caller]
    pub fn branch(&self, name: &str) -> &Self {
        self.git(&["branch", name]);
        self
    }

    /// The hash of the current commit.
    #[track_caller]
    pub fn head(&self) -> String {
        let read = |name: &str| fs::read_to_string(self.path.join(".git").join(name)).ok();
        // Git also has other places for a branch, such as `packed-refs`.
        read("HEAD")
            .and_then(|head| read(head.strip_prefix("ref: ")?.trim_end()))
            .map_or_else(
                || self.git(&["rev-parse", "HEAD"]),
                |commit| commit.trim_end().to_owned(),
            )
    }

    /// Lets `run` do `step`, which changes only the Git directory, or copies what it did
    /// in another test that had the same files.
    #[track_caller]
    fn step(&self, step: &[&str], run: impl FnOnce()) {
        let Some(name) = self.name_of(step) else {
            return run();
        };
        let git_dir = self.path.join(".git");
        let mut ran_here = false;
        let built = once(&name, |new| {
            run();
            copy(&git_dir, new);
            ran_here = true;
        });
        if ran_here {
            return;
        }
        // Git makes its objects read-only, so they cannot be written again.
        fs::remove_dir_all(&git_dir).expect("Git directory should be removed");
        copy(&built, &git_dir);
        if git_dir.join("index").exists() {
            // It has the inodes and times of the files of the other test, so a command that
            // does not refresh it, such as `git apply --index`, would take these as changed.
            git(&self.path, &["update-index", "--refresh"]);
        }
    }

    /// A name for `step` in a repository with these files. None after the first commit,
    /// because the index then has the times of the files, and none if something names the
    /// home of the test, because no other test has that.
    #[track_caller]
    fn name_of(&self, step: &[&str]) -> Option<String> {
        if self.path.join(".git/index").exists() || names_a_home(step.concat().as_bytes()) {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        step.hash(&mut hasher);
        hash_files(&self.path, &mut hasher)?;
        Some(format!("{:016x}", hasher.finish()))
    }
}

/// Adds everything in `dir` to `hasher`. None if a file names the home of a test.
#[track_caller]
fn hash_files(dir: &Path, hasher: &mut DefaultHasher) -> Option<()> {
    let entries = fs::read_dir(dir).expect("directory should be read");
    let paths = entries.map(|entry| entry.expect("directory should be read").path());
    let mut paths: Vec<PathBuf> = paths.collect();
    paths.sort();
    paths.len().hash(hasher);
    for path in paths {
        path.file_name().hash(hasher);
        let metadata = fs::symlink_metadata(&path).expect("file should be there");
        metadata.permissions().mode().hash(hasher);
        if metadata.is_dir() {
            hash_files(&path, hasher)?;
            continue;
        }
        let contents = if metadata.is_symlink() {
            let target = fs::read_link(&path).expect("link should be read");
            target.into_os_string().into_encoded_bytes()
        } else {
            fs::read(&path).expect("file should be read")
        };
        if names_a_home(&contents) {
            return None;
        }
        contents.hash(hasher);
    }
    Some(())
}
