use std::path::{Path, PathBuf};

use crate::git::git;

/// A Git repository whose commit hashes are the same on every run.
///
/// Every Git command it runs is isolated by [`isolate_git`](crate::isolate_git),
/// and the default branch is `main`.
#[derive(Debug)]
pub struct TestRepo {
    path: PathBuf,
}

impl TestRepo {
    /// Creates `dir` if needed and runs `git init -b main` in it.
    ///
    /// # Panics
    ///
    /// Panics if the directory or the repository cannot be created.
    #[must_use]
    #[track_caller]
    pub fn init(dir: impl Into<PathBuf>) -> Self {
        let path = dir.into();
        std::fs::create_dir_all(&path).expect("repository directory should be created");
        git(&path, &["init", "-q", "-b", "main"]);
        Self { path }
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
        git(&self.path, args)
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
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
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
        self.git(&["rev-parse", "HEAD"])
    }
}
