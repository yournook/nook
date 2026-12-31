//! Merging two commits without a worktree.

use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{self, Output};
use std::{env, io};

use super::{Git, PROTOCOLS, git};
use crate::Error;
use crate::system::files::{file_error, remove_dir};

/// What a merge of two commits gives.
#[derive(Debug)]
pub(crate) struct Merged {
    /// The hash of the tree, in which a file in conflict has the marks of it.
    pub(crate) tree: String,
    /// The files in conflict.
    pub(crate) files: Vec<String>,
}

impl Merged {
    /// What `git merge-tree` has `printed` with `--name-only` and `-z`, if that is whole. If the merge
    /// is not `clean`, an empty entry ends the files, and what follows is for a person. Git ends with
    /// status 1 as for every conflict if it could not write all of that, as on a full disk, and with
    /// another one if the merge is clean.
    fn read(clean: bool, printed: &[u8]) -> Option<Self> {
        let printed = String::from_utf8_lossy(printed);
        let mut entries = printed.split_terminator('\0').map(str::to_owned);
        let tree = entries.next()?;
        let mut files: Vec<String> = entries.collect();
        if !clean {
            let end = files.iter().position(String::is_empty)?;
            files.truncate(end);
        }
        Some(Self { tree, files })
    }
}

/// Merges `theirs` into `ours`. Changes nothing but the objects of the repository.
///
/// The attributes come from `base`, a commit of the base branch. Without one, Git reads them where
/// it is started, and an agent can write a file there that selects a merge driver.
pub(crate) fn merge(repo: &Path, base: &str, ours: &str, theirs: &str) -> Result<Merged, Error> {
    let git = || git(repo, [""; 0]).attributes_from(base);
    merge_with(git, ours, theirs)
}

/// Like [`merge`], but in the repository of what `git` returns.
pub(crate) fn merge_with(git: impl Fn() -> Git, ours: &str, theirs: &str) -> Result<Merged, Error> {
    let output = merge_tree(git, &["--name-only", "-z"], [ours, theirs])?;
    Merged::read(output.status.success(), &output.stdout)
        .ok_or_else(|| Error::git("merge-tree", "it could not write its whole answer"))
}

/// Whether `git merge-tree` could merge, also with a conflict. It also ends with 1 if it does not know
/// a commit, but it prints no tree then.
pub(crate) fn is_merged(output: &Output) -> bool {
    matches!(output.status.code(), Some(0 | 1)) && !output.stdout.is_empty()
}

/// Merges `theirs` into `ours` with `git merge-tree` and the `options`, and returns what it
/// printed. It makes objects only, and ends with status 1 if there is a conflict. `git` gives Git
/// in the repository.
///
/// If both moved a submodule, Git looks for the commits in the submodule. It would fetch one that
/// is missing there with a program that the settings of the submodule name, and an agent can write
/// those. So the merge fetches nothing for a submodule. One whose commit is missing is in conflict.
///
/// # Errors
///
/// Fails if git cannot be run, if it does not know a commit, or if an object is missing.
pub(crate) fn merge_tree(
    git: impl Fn() -> Git,
    options: &[&str],
    [ours, theirs]: [&str; 2],
) -> Result<Output, Error> {
    let merge = || {
        let merge = git()
            .env(PROTOCOLS, "")
            .args(["merge-tree", "--write-tree"]);
        merge.args(options).args([ours, theirs])
    };
    let is_done = is_merged;
    let output = merge().output()?;
    if is_done(&output) {
        return Ok(output);
    }
    // The repository itself can be a partial clone, in which files are missing until somebody
    // needs them. This reads all that changed, with all settings of the repository, and never
    // looks into a submodule. It ends with an error if the two have several merge bases.
    let read = |sides: [&str; 2]| {
        let read = git().args(["diff-tree", "-r", "--numstat", "--no-ext-diff"]);
        let read = read.args(["--no-textconv", "--merge-base"]);
        read.args(sides).run().is_ok()
    };
    if read([ours, theirs]) && read([theirs, ours]) {
        let output = merge().output()?;
        if is_done(&output) {
            return Ok(output);
        }
    }
    // To merge the bases first, Git needs more files. The same merge gets them where Git finds no
    // submodule. Only that is different in its result, so the one that counts comes after it.
    let nowhere = Nowhere::new()?;
    let fetching = nowhere.git(&git)?.args(["merge-tree", "--write-tree"]);
    let mut fetching = fetching.args(options).args([ours, theirs]);
    let output = fetching.output()?;
    if !is_done(&output) {
        return Err(fetching.failure(&output));
    }
    let mut again = merge();
    let output = again.output()?;
    if is_done(&output) {
        Ok(output)
    } else {
        Err(again.failure(&output))
    }
}

/// An empty worktree, as far as Git knows, with nothing checked out. Deleted on drop.
///
/// Git finds the repository of a submodule through the worktree, or through the `.gitmodules` in
/// the worktree, in the index, or in `HEAD`. There is none of them here.
struct Nowhere {
    dir: PathBuf,
}

impl Nowhere {
    #[expect(
        clippy::disallowed_methods,
        reason = "it goes right after the merge, and only a daemon that was started by hand keeps \
                  the `TMPDIR` of somebody else"
    )]
    fn new() -> Result<Self, Error> {
        let name = format!("nook-merge-{}-{:016x}", process::id(), fastrand::u64(..));
        let dir = env::temp_dir().join(name);
        let error = |error: io::Error| file_error(&dir, &error);
        // Fails if somebody else has put something there.
        DirBuilder::new().mode(0o700).create(&dir).map_err(error)?;
        let nowhere = Self { dir: dir.clone() };
        fs::create_dir(nowhere.worktree()).map_err(error)?;
        // Git looks for such a ref only in this directory, so no other worktree can have it.
        let head = "ref: refs/worktree/none\n";
        fs::write(dir.join("HEAD"), head).map_err(error)?;
        Ok(nowhere)
    }

    fn worktree(&self) -> PathBuf {
        self.dir.join("worktree")
    }

    /// Git here, with the objects and the settings of the repository of `git`.
    fn git(&self, git: impl Fn() -> Git) -> Result<Git, Error> {
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let common = git().args(common).path()?;
        // What Git would do in the background after a fetch would outlive this directory.
        let git = git().settings(&["maintenance.auto=false", "gc.auto=0"]);
        Ok(git
            .env("GIT_DIR", &self.dir)
            .env("GIT_COMMON_DIR", common)
            .env("GIT_WORK_TREE", self.worktree())
            .env("GIT_INDEX_FILE", self.dir.join("index")))
    }
}

impl Drop for Nowhere {
    fn drop(&mut self) {
        if let Err(error) = remove_dir(&self.dir) {
            tracing::warn!(%error, "could not delete the directory of a merge");
        }
    }
}

#[cfg(test)]
mod tests;
