use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{self, Output};
use std::{env, io};

use super::{Git, PROTOCOLS, git};
use crate::Error;
use crate::system::files::{file_error, remove_dir};

#[derive(Debug)]
pub(crate) struct Merged {
    pub(crate) tree: String,
    pub(crate) files: Vec<String>,
}

impl Merged {
    /// `None` if `printed` is not whole: on a full disk, Git ends with status 1 as for a conflict.
    /// An empty entry ends the files of a merge that is not `clean`. What follows is for a person.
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

/// Changes nothing but the objects of the repository. The attributes come from `base`, a commit of
/// the base branch, because an agent can write some that select a merge driver.
pub(crate) fn merge(repo: &Path, base: &str, ours: &str, theirs: &str) -> Result<Merged, Error> {
    let git = || git(repo, [""; 0]).attributes_from(base);
    merge_with(git, ours, theirs)
}

pub(crate) fn merge_with(git: impl Fn() -> Git, ours: &str, theirs: &str) -> Result<Merged, Error> {
    let output = merge_tree(git, &["--name-only", "-z"], [ours, theirs])?;
    Merged::read(output.status.success(), &output.stdout)
        .ok_or_else(|| Error::git("merge-tree", "it could not write its whole answer"))
}

/// Also true with a conflict. Git ends with 1 also if it does not know a commit, but prints no tree
/// then.
pub(crate) fn is_merged(output: &Output) -> bool {
    matches!(output.status.code(), Some(0 | 1)) && !output.stdout.is_empty()
}

/// Fetches nothing for a submodule, because Git would do that with a program that the settings of
/// the submodule name, and an agent can write those. One whose commit is missing is in conflict.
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
    // In a partial clone, files are missing until somebody needs them. This reads all that changed
    // and never looks into a submodule. It fails if there are several merge bases.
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
    // To merge several bases, Git needs more files. This merge gets them where Git finds no
    // submodule, which changes the result, so the merge that counts comes after it.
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

/// An empty worktree, in which Git finds no submodule through `.gitmodules`, the index, or `HEAD`.
/// Deleted on drop.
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
        DirBuilder::new().mode(0o700).create(&dir).map_err(error)?;
        let nowhere = Self { dir: dir.clone() };
        fs::create_dir(nowhere.worktree()).map_err(error)?;
        // Git looks for such a ref only in this directory.
        let head = "ref: refs/worktree/none\n";
        fs::write(dir.join("HEAD"), head).map_err(error)?;
        Ok(nowhere)
    }

    fn worktree(&self) -> PathBuf {
        self.dir.join("worktree")
    }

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
