//! Git in the worktree of a task, without trusting what the worktree says.
//!
//! An agent can write to its worktree and to the Git directory, so it can make
//! Git report something else than what is on disk: with flags in the index,
//! with another repository in place of `.git`, or with a nested repository.
//! [`TaskGit`] is opened before the agent starts. It keeps using the Git
//! directory it found then, and an index of its own that it fills from the disk.
//! The settings of the worktree and those that the repository shares with it are not
//! covered here: [`refs`](crate::refs) compares them.

pub(crate) mod apart;
#[cfg(test)]
pub(crate) mod fixture;
mod inventory;
mod moved;
pub(crate) mod sparse;
mod submodules;
#[cfg(test)]
mod tests;
mod uncommitted;

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, ErrorKind, Read as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

pub(crate) use self::uncommitted::Uncommitted;
use crate::Error;
use crate::error::describe;
use crate::git::{
    Git, Hooks, PATCH_OPTIONS, PATCH_SETTINGS, PROTOCOLS, git, listed, untracked_path,
};
use crate::prepared::made::{LeftOut, is_below};
use crate::task::TaskId;
use crate::task_git::sparse::staged::Expected;
use crate::worktree::is_gone;

/// How many changed files an error names.
const MAX_LISTED: usize = 10;

/// Names more directories in which git looks for objects.
const ALTERNATES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";

/// Lists what the commit after it has, for [`gitlinks`].
const LIST_TREE: [&str; 4] = ["ls-tree", "-r", "-z", "--full-tree"];

/// The mode of an entry that names a commit of another repository.
pub(crate) const GITLINK: &str = "160000";

/// The files that are not as in a commit or a tree.
#[derive(Debug)]
pub(crate) struct Differing {
    /// Those that it has, and that differ or are gone.
    pub(crate) tracked: Vec<String>,
    /// Those that it does not have, without ignored ones. A directory that is a
    /// repository of its own ends with `/`.
    pub(crate) new: Vec<String>,
}

/// What counts as a change in a submodule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compared {
    /// The files, for whether they are those of a commit.
    Files,
    /// Everything that would be lost with the worktree: also what is staged, and each file by
    /// itself if there is no repository that could tell which are new.
    All,
}

/// How the files of a submodule differ from a commit. The paths are relative to the submodule.
#[derive(Debug)]
pub(crate) struct InSubmodule {
    /// Those that the commit has, and that differ or are gone.
    pub(crate) modified: Vec<PathBuf>,
    /// Those that it does not have, without ignored ones.
    untracked: Vec<PathBuf>,
    /// What the commit has, for [`gitlinks`].
    pub(crate) entries: String,
}

/// Runs git in one worktree. The index is deleted on drop.
#[derive(Debug)]
pub struct TaskGit {
    worktree: PathBuf,
    /// The Git directory of the worktree itself.
    git_dir: PathBuf,
    common_dir: PathBuf,
    index: PathBuf,
    /// Where [`keep_files`](Self::keep_files) put its objects. Deleted on drop.
    objects: Option<PathBuf>,
    /// The submodules that [`remember_submodules`](Self::remember_submodules) found.
    filled_in: Vec<PathBuf>,
    /// Whether it works [apart](Self::apart) from the repository.
    is_apart: bool,
}

/// The worktree of a task that was to run again is gone, or is no longer one of the
/// repository.
pub(crate) fn worktree_gone(id: TaskId, worktree: &Path) -> Error {
    Error::other(format!(
        "the worktree {} of task {id} is gone, or is no longer a worktree of this repository, so \
         the task cannot run again",
        worktree.display()
    ))
}

impl TaskGit {
    /// Finds the repository of `worktree`, which no agent may have changed yet.
    /// `index` is where to keep the index, from
    /// [`NookDir::task_index`](crate::paths::NookDir::task_index).
    ///
    /// # Errors
    ///
    /// Fails if `worktree` is in no repository or a file of it cannot be read, or if the index of
    /// the worktree itself is from before Nook moved the branch and cannot be brought up to date.
    pub fn open(worktree: &Path, index: PathBuf) -> Result<Self, Error> {
        let (git_dir, common_dir) = dirs_of(worktree)?;
        let git = Self::with_dirs(worktree, git_dir, common_dir, index)?;
        git.finish_move()?;
        Ok(git)
    }

    fn with_dirs(
        worktree: &Path,
        git_dir: PathBuf,
        common_dir: PathBuf,
        index: PathBuf,
    ) -> Result<Self, Error> {
        let git = Self {
            worktree: worktree.to_path_buf(),
            git_dir,
            common_dir,
            index,
            objects: None,
            filled_in: Vec::new(),
            is_apart: false,
        };
        git.unlock()?;
        remove(&git.index)?;
        Ok(git)
    }

    /// Removes the lock that a Git left that was killed. Git makes it next to the index, and does not
    /// write that while there is one. No Git may work with this index.
    fn unlock(&self) -> Result<(), Error> {
        let mut lock = self.index.clone().into_os_string();
        lock.push(".lock");
        remove(Path::new(&lock))
    }

    /// Finds the repository of `worktree` for a later run, after an agent has had
    /// the chance to change what `.git` of the worktree points to. `repo` is any
    /// path inside the repository of the project, and `index` as for
    /// [`open`](Self::open).
    ///
    /// The worktree must belong to the repository: its Git directory is one of
    /// the repository's `worktrees`, and the `gitdir` file in there points back
    /// to the `.git` of this worktree. A copy of the repository, or the Git
    /// directory of another worktree, does not do.
    ///
    /// The settings of the worktree itself are taken as they are.
    ///
    /// # Errors
    ///
    /// Fails if the worktree is not one of the repository in this sense, if git cannot be
    /// run, if a file of the Git directory cannot be read, and as [`open`](Self::open) does if the
    /// index of the worktree itself cannot be brought up to date.
    pub(crate) fn reopen(
        id: TaskId,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        Self::reopen_or(|| worktree_gone(id, worktree), repo, worktree, index)
    }

    /// Like [`reopen`](Self::reopen), but fails with `gone` if it is certain that the worktree is
    /// not one of the repository. If something only cannot be read, the error says that.
    pub(crate) fn reopen_or(
        gone: impl Fn() -> Error,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        let git = Self::find(gone, repo, worktree, index)?;
        git.finish_move()?;
        Ok(git)
    }

    /// Like [`reopen`](Self::reopen), but leaves the index of the worktree itself as it is, for
    /// what does not read it.
    pub(crate) fn reopen_as_it_is(
        id: TaskId,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        Self::find(|| worktree_gone(id, worktree), repo, worktree, index)
    }

    /// Like [`reopen_or`](Self::reopen_or), but leaves the index of the worktree itself as it is.
    pub(crate) fn find(
        gone: impl Fn() -> Error,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        // One on a disk that is away is not gone.
        is_gone(worktree).map_err(Error::other)?;
        // Every other error can be over in a moment.
        let failed = |path: &Path, error: &io::Error| {
            if error.kind() == ErrorKind::NotFound {
                gone()
            } else {
                file_error(path, error)
            }
        };
        let found = fs::metadata(worktree).map_err(|error| failed(worktree, &error))?;
        if !found.is_dir() {
            return Err(gone());
        }
        let (git_dir, common_dir) = dirs_of(worktree)?;
        let canonical = |path: &Path| path.canonicalize().map_err(|error| failed(path, &error));
        let repository = canonical(&dir_of(repo, "--git-common-dir")?)?;
        let common = canonical(&common_dir)?;
        let own = canonical(&git_dir)?;
        if common != repository || own.parent() != Some(common.join("worktrees").as_path()) {
            return Err(gone());
        }
        let pointer = read_if_exists(&own.join("gitdir"))?.ok_or_else(&gone)?;
        let pointer = PathBuf::from(String::from_utf8_lossy(&pointer).trim_end_matches('\n'));
        let pointer = own.join(pointer);
        // The file itself, which may be a link to somewhere else.
        let points_back = match (pointer.parent().map(canonical), pointer.file_name()) {
            (Some(parent), Some(name)) => parent?.join(name),
            _ => return Err(gone()),
        };
        if points_back != canonical(worktree)?.join(".git") {
            return Err(gone());
        }
        Self::with_dirs(worktree, git_dir, common_dir, index)
    }

    /// Remembers which [submodules are filled in](Self::submodules) now. No agent may run.
    /// [`ensure_matches`](Self::ensure_matches) then expects their files, and cannot tell without
    /// this whether an empty one was ever filled in.
    pub(crate) fn remember_submodules(&mut self) -> Result<(), Error> {
        self.filled_in = self.submodules()?;
        Ok(())
    }

    /// The paths of the submodules that are filled in now, also of those in other submodules.
    pub(crate) fn submodules(&self) -> Result<Vec<PathBuf>, Error> {
        self.submodules_in("HEAD")
    }

    /// Like [`submodules`](Self::submodules), but as if `commit` was checked out in the worktree
    /// itself. It can also be a tree.
    pub(crate) fn submodules_in(&self, commit: &str) -> Result<Vec<PathBuf>, Error> {
        let entries = self.git(LIST_TREE).args([commit]).text()?;
        let found = self.submodules_among(Path::new(""), &entries);
        // Whoever looks into one that cannot be read hears of it then.
        self.with_inner(found, |path| Ok(self.entries_in(path).unwrap_or_default()))
    }

    /// The `repositories` at these paths in the worktree, and the submodules in them that are
    /// filled in. Fails if one cannot be read, because it could have more of them.
    pub(crate) fn with_submodules(
        &self,
        repositories: Vec<PathBuf>,
    ) -> Result<Vec<PathBuf>, Error> {
        self.with_inner(repositories, |path| self.entries_in(path))
    }

    /// The `found` repositories and the submodules that are filled in in what each one has.
    fn with_inner(
        &self,
        mut found: Vec<PathBuf>,
        entries_in: impl Fn(&Path) -> Result<String, Error>,
    ) -> Result<Vec<PathBuf>, Error> {
        let mut searched = 0;
        while let Some(repository) = found.get(searched) {
            // One in which nothing is checked out has no submodules either.
            let inner = self.submodules_among(repository, &entries_in(repository)?);
            found.extend(inner);
            searched += 1;
        }
        Ok(found)
    }

    /// The submodules in `entries`, which the `repository` at that path has, that are filled in.
    fn submodules_among(&self, repository: &Path, entries: &str) -> Vec<PathBuf> {
        let submodules = gitlinks(entries).map(|(path, _)| repository.join(path));
        let is_filled_in = |path: &PathBuf| {
            let pointer = self.worktree.join(path).join(".git");
            fs::symlink_metadata(pointer).is_ok()
        };
        submodules.filter(is_filled_in).collect()
    }

    /// Git in the same worktree and with the same Git directories, but with an index of its own
    /// at `index`, so that both can be used at the same time.
    pub(crate) fn with_index(&self, index: PathBuf) -> Result<Self, Error> {
        let (git_dir, common_dir) = (self.git_dir.clone(), self.common_dir.clone());
        Self::with_dirs(&self.worktree, git_dir, common_dir, index)
    }

    /// Fails unless `branch` is checked out in the worktree.
    pub(crate) fn ensure_on_branch(&self, branch: &str) -> Result<(), Error> {
        let head = self.checked_out()?;
        if is_branch(head.as_deref(), branch) {
            return Ok(());
        }
        Err(Error::refused(format!(
            "the worktree is on {}, not on the task's branch {branch:?}",
            head.as_deref().unwrap_or("a detached HEAD")
        )))
    }

    /// Whether `branch` is checked out in the worktree.
    pub(crate) fn is_on_branch(&self, branch: &str) -> Result<bool, Error> {
        Ok(is_branch(self.checked_out()?.as_deref(), branch))
    }

    /// The ref that is checked out, or `None` for a detached HEAD.
    fn checked_out(&self) -> Result<Option<String>, Error> {
        self.git(["symbolic-ref", "--quiet", "HEAD"]).line()
    }

    /// Git in the worktree with `args`.
    pub(crate) fn git(&self, args: impl IntoIterator<Item: AsRef<OsStr>>) -> Git {
        self.git_in(&self.worktree, &self.index, args)
    }

    /// What changed between `base_commit` and `commit`, as a patch that
    /// `git apply` accepts on `base_commit`. It is empty if nothing changed. A
    /// binary file is in it as a Git binary patch, which is text. A renamed file
    /// is a deleted and an added one.
    ///
    /// `diff-tree` ignores most of the user's configuration, and the options
    /// undo the rest. The attributes, which decide what counts as binary, come
    /// from `base_commit`, so that the agent cannot hide the lines of a file.
    pub(crate) fn diff(&self, base_commit: &str, commit: &str) -> Result<Vec<u8>, Error> {
        self.git(["-c", "core.quotePath=true"])
            .args(PATCH_SETTINGS)
            .args(["diff-tree"])
            .args(PATCH_OPTIONS)
            .args(["--binary", "--full-index", base_commit, commit])
            .attributes_from(base_commit)
            .bytes()
    }

    /// The content of the blob `id`, of which at most `limit` bytes are read.
    pub(crate) fn blob(&self, id: &str, limit: usize) -> Result<Vec<u8>, Error> {
        self.git(["cat-file", "blob", id]).bytes_up_to(limit)
    }

    /// Fills the index with `commit`. Entries that stay the same keep what is
    /// known about their files. A file that a sparse checkout leaves out does not count as deleted
    /// then.
    pub(crate) fn read(&self, commit: &str) -> Result<(), Error> {
        self.git(["read-tree", "--reset", commit]).run()?;
        self.mark_left_out(&self.index).map(drop)
    }

    /// The commit that is checked out.
    pub(crate) fn head(&self) -> Result<String, Error> {
        let head = self.git(["rev-parse", "HEAD"]).text()?;
        Ok(head.trim().to_owned())
    }

    /// Whether the index has a submodule.
    pub(crate) fn has_submodules(&self) -> Result<bool, Error> {
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        Ok(gitlinks(&entries).next().is_some())
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }

    /// The Git directory of the worktree itself.
    pub(crate) fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The Git directory that the worktrees of the repository share.
    pub(crate) fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Adds every change in the worktree to the index, which has to hold `HEAD`, except
    /// what is `left_out` and not in `HEAD`.
    pub(crate) fn add_changes(&self, left_out: &LeftOut) -> Result<(), Error> {
        let made = left_out.made_in(&self.worktree);
        let mut excluded = BTreeSet::new();
        if !made.is_empty() {
            // Only what is untracked and not ignored now, because Git fails if a pathspec,
            // even an excluding one, names an ignored file. The agent may have added it to
            // the `.gitignore`.
            let others = ["ls-files", "--others", "--exclude-standard", "-z"];
            for file in self.git(others).entries()? {
                let mut dirs = Path::new(&file).ancestors();
                excluded.extend(dirs.find_map(|dir| made.get(dir)));
            }
        }
        let submodules = self.hide_submodules()?;
        // First what is tracked, which counts also in a directory that is left out.
        self.git(["add", "--update", "--", ":/"]).run()?;
        self.show_submodules(&submodules)?;
        // Git does not read what is excluded, which can be a lot. The submodules are staged, and
        // nothing hides them anymore.
        let excluded = excluded.into_iter().map(|path| excluding(path));
        let submodules = submodules.iter().map(|it| excluding_submodule(&it.path));
        let all = self.git(["add", "--all", "--", ":/"]);
        all.args(excluded).args(submodules).run()?;
        self.leave_out(left_out.placed())
    }

    /// Takes out of the index what is at or below the `placed` paths, unless `HEAD`
    /// has it.
    ///
    /// This is for after `git add`, which fails if a pathspec, even an excluding one,
    /// names an ignored file. It also covers a path that the agent has staged.
    fn leave_out(&self, placed: &[PathBuf]) -> Result<(), Error> {
        for path in placed {
            let path = path.to_str().ok_or_else(|| Error::non_utf8_path(path))?;
            let tracked = self.git(["ls-tree", "HEAD", "--", path]).bytes()?;
            if tracked.is_empty() {
                self.git([
                    "--literal-pathspecs",
                    "rm",
                    "--cached",
                    "-r",
                    "--force",
                    "--quiet",
                    "--ignore-unmatch",
                    "--",
                    path,
                ])
                .run()?;
            }
        }
        Ok(())
    }

    /// Keeps the files of the worktree as they are now, without ignored ones and
    /// without what is `left_out` and `HEAD` does not have, and returns the tree
    /// that has them. Their objects go to the new directory `objects`, not to the
    /// repository, and so does what every later command writes.
    ///
    /// If the tree is to have what a commit would, `to_commit` says what it takes over from the
    /// index of the worktree itself, and this fails if a commit would.
    pub(crate) fn keep_files(
        &mut self,
        objects: PathBuf,
        left_out: &LeftOut,
        to_commit: Option<&Expected>,
    ) -> Result<String, Error> {
        // Left by a crash.
        remove_dir(&objects)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&objects)
            .map_err(|error| file_error(&objects, &error))?;
        self.objects = Some(objects);
        let kept = (|| {
            match to_commit {
                Some(expected) => self.read_to_replace(expected)?,
                None => self.read("HEAD")?,
            }
            self.add_changes(left_out)?;
            let tree = self.git(["write-tree"]).text()?;
            Ok(tree.trim().to_owned())
        })();
        if kept.is_err()
            && let Some(objects) = self.objects.take()
        {
            remove_dir(&objects)?;
        }
        kept
    }

    /// What changed between `start`, which the index has to hold, and the files at
    /// `paths`, as a patch of at most `limit` bytes. Files of more than `max_file`
    /// bytes count as binary. The attributes come from `start`.
    pub(crate) fn patch_of_tracked(
        &self,
        start: &str,
        paths: &[&str],
        max_file: u64,
        limit: usize,
    ) -> Result<Vec<u8>, Error> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let threshold = format!("core.bigFileThreshold={max_file}");
        self.git(["--literal-pathspecs", "-c", "core.quotePath=false"])
            .args(PATCH_SETTINGS)
            .args(["-c", &threshold, "diff-files"])
            .args(PATCH_OPTIONS)
            // The last one counts. Git would run in a submodule with its settings.
            .args(["--ignore-submodules=dirty", "--"])
            .args(paths)
            .attributes_from(start)
            .bytes_up_to(limit)
    }

    /// The paths of the files that are not as in `commit`, which the index has to
    /// hold. It can also be a tree. As for [`diff`](Self::diff), the attributes come
    /// from `commit`.
    pub(crate) fn paths_that_differ(&self, commit: &str) -> Result<Differing, Error> {
        let git = |args: &[&str]| self.git(args).attributes_from(commit);
        // Reads the files. Exits with status 1 if one of them differs.
        git(&["update-index", "-q", "--refresh"]).find()?;
        let differs = [
            "diff-files",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=dirty",
        ];
        let new = ["ls-files", "--others", "--exclude-standard", "-z"];
        Ok(Differing {
            tracked: git(&differs).entries()?,
            new: git(&new).entries()?,
        })
    }

    /// Gives the worktree itself the index that was committed, so that Git
    /// shows the files as committed there too.
    pub(crate) fn publish_index(&self) -> Result<(), Error> {
        self.publish(&self.index)
    }

    /// Gives the worktree itself a copy of `index`.
    fn publish(&self, index: &Path) -> Result<(), Error> {
        // Renamed into place, so that a link in its place is not followed.
        let new = self.git_dir.join("nook-index");
        remove(&new)?;
        fs::copy(index, &new)
            .and_then(|_| fs::rename(&new, self.git_dir.join("index")))
            .map_err(|error| file_error(&new, &error))
    }

    /// Fails if a commit of another repository is in the index and not in
    /// `base_commit`. The task branch would name it, but nothing would have it.
    pub(crate) fn refuse_new_repositories(&self, base_commit: &str) -> Result<(), Error> {
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        let mut found = gitlinks(&entries).peekable();
        // As in most repositories, whatever the base has.
        if found.peek().is_none() {
            return Ok(());
        }
        let known = self
            .git(["ls-tree", "-r", "-z", "--full-tree", base_commit])
            .text()?;
        let known: Vec<&str> = gitlinks(&known).map(|(path, _)| path).collect();
        match found.find(|(path, _)| !known.contains(path)) {
            Some((path, _)) => Err(Error::refused(format!(
                "{path} is a git repository of its own, so its files would not be in the commit; \
                 add a submodule to the base branch first"
            ))),
            None => Ok(()),
        }
    }

    /// Fails if the worktree holds something else than `commit`: another commit
    /// is checked out, or a file differs from it or is not in it. Ignored files
    /// do not count, and neither does what is untracked and `left_out`.
    ///
    /// Every file is read. Git takes a file for unchanged if its size and times are those
    /// in the index, but it compares the times in whole seconds, so an index from before a
    /// check does not do. The attributes come from `commit`: with a `.gitattributes` that
    /// is ignored, the agent could make Git convert a file to what the commit has. Git
    /// before 2.41 reads them from the worktree instead.
    pub(crate) fn ensure_matches(&self, commit: &str, left_out: &LeftOut) -> Result<(), Error> {
        remove(&self.index)?;
        self.read(commit)?;
        let head = self.head()?;
        let mut changes = Vec::new();
        if head == commit {
            let args = [
                "status",
                "--porcelain",
                "-z",
                "--untracked-files=all",
                // Compared below. Git would run in them with their settings.
                "--ignore-submodules=dirty",
                "--no-renames",
            ];
            let status = self.git(args).attributes_from(commit).entries()?;
            let left_out = left_out.paths_in(&self.worktree);
            let is_left_out = |path: &Path| is_below(&left_out, path);
            changes.extend(
                status
                    .into_iter()
                    .filter(|record| !untracked_path(record).is_some_and(is_left_out)),
            );
            let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
            for (path, commit) in gitlinks(&entries) {
                let path = known_path(path)?;
                self.compare_submodule(path, commit, Compared::Files, &mut changes)?;
            }
        } else {
            changes.push(format!("HEAD is {head}"));
        }
        if changes.is_empty() {
            return Ok(());
        }
        let why = self.why_not_committed(&changes);
        let hidden = changes.len().saturating_sub(MAX_LISTED);
        changes.truncate(MAX_LISTED);
        if hidden > 0 {
            changes.push(format!("and {hidden} more"));
        }
        Err(Error::other(format!(
            "the worktree does not match the commit {commit}, so a result would not belong to it \
             (ignore the files that a check writes):\n{}{why}",
            listed(&changes)
        )))
    }

    /// Adds to `changes` how the submodule at `path` differs from `commit`. Git
    /// itself would ask the repository in there, which the agent controls. Only
    /// its objects are used here. A submodule that is not filled in is empty, or its
    /// directory is missing. Git says nothing about either.
    fn compare_submodule(
        &self,
        path: &Path,
        commit: &str,
        compared: Compared,
        changes: &mut Vec<String>,
    ) -> Result<(), Error> {
        let dir = self.worktree.join(path);
        let is_empty = match self.directory_at(path)? {
            Some(dir) => fs::read_dir(&dir)
                .map_err(|error| file_error(&dir, &error))?
                .next()
                .is_none(),
            // What is in its place instead is a change in the repository around it.
            None => true,
        };
        if is_empty {
            if self.filled_in.iter().any(|filled| filled == path) {
                changes.push(format!(" D {}/", path.display()));
            }
            return Ok(());
        }
        if fs::symlink_metadata(dir.join(".git")).is_err() {
            match compared {
                Compared::Files => changes.push(format!("?? {}/", path.display())),
                Compared::All => {
                    let files = self.files_without_repository(path)?.into_iter();
                    changes.extend(files.map(|file| format!("?? {}", file.display())));
                }
            }
            return Ok(());
        }
        let not_compared = |error| {
            let (path, error) = (path.display(), describe(&error));
            Error::other(format!(
                "the submodule {path} could not be compared: {error}"
            ))
        };
        let found = self.look_into_submodule(path, commit);
        let found = found.map_err(not_compared)?;
        let mut staged = match compared {
            Compared::Files => Vec::new(),
            Compared::All => self.staged_in(path, commit).map_err(not_compared)?,
        };
        // Those that are named already.
        staged.retain(|file| !found.modified.contains(file) && !found.untracked.contains(file));
        let kinds = [
            (" M", found.modified),
            ("??", found.untracked),
            ("M ", staged),
        ];
        for (kind, paths) in kinds {
            for changed in paths {
                changes.push(format!("{kind} {}", path.join(changed).display()));
            }
        }
        for (nested, commit) in gitlinks(&found.entries) {
            let nested = path.join(known_path(nested)?);
            self.compare_submodule(&nested, commit, compared, changes)?;
        }
        Ok(())
    }

    /// The commit that is checked out in the submodule at `path`, which is filled in. `None` if
    /// there is none. Only the ref is read and not the commit, which Git could fetch with a
    /// program that the settings of the submodule name.
    ///
    /// # Errors
    ///
    /// Fails if its `.git` is no repository. Git would take the one around it if this did not
    /// name it.
    pub(crate) fn checked_out_in(&self, path: &Path) -> Result<Option<String>, Error> {
        let args = ["--git-dir=.git", "rev-parse", "--verify", "--quiet", "HEAD"];
        let head = git(&self.worktree.join(path), args);
        head.env(PROTOCOLS, "").line()
    }

    /// Where the repository in the submodule at `path` has `what`, such as its objects.
    ///
    /// # Errors
    ///
    /// Fails as [`checked_out_in`](Self::checked_out_in) does.
    fn place_in(&self, path: &Path, what: &str) -> Result<PathBuf, Error> {
        let args = ["--git-dir=.git", "rev-parse", "--path-format=absolute"];
        let place = git(&self.worktree.join(path), args);
        place.env(PROTOCOLS, "").args(["--git-path", what]).path()
    }

    /// Git with `args` on the files of the submodule at `path` and with the index `index`. Of the
    /// repository in there, it uses only the `objects`. It fetches none that is missing, also if
    /// the repository around it is one that would, because nobody may ever answer.
    fn git_in_submodule(&self, path: &Path, index: &Path, objects: &Path, args: &[&str]) -> Git {
        self.git_in(&self.worktree.join(path), index, args)
            .env(ALTERNATES, alternate(objects))
            .env(PROTOCOLS, "")
    }

    /// What the commit that is checked out in the submodule at `path` has, or nothing if there is
    /// none. An agent of an earlier run can have written the settings in there.
    fn entries_in(&self, path: &Path) -> Result<String, Error> {
        let Some(commit) = self.checked_out_in(path)? else {
            return Ok(String::new());
        };
        let objects = self.place_in(path, "objects")?;
        let list = self.git_in_submodule(path, &self.index, &objects, &LIST_TREE);
        list.args([commit]).text()
    }

    /// How the files of the submodule at `path`, which is filled in, differ from its `commit`.
    /// Of the repository in there, only the objects are used, and never its settings, because
    /// they can name programs that Git would run.
    pub(crate) fn look_into_submodule(
        &self,
        path: &Path,
        commit: &str,
    ) -> Result<InSubmodule, Error> {
        let objects = self.place_in(path, "objects")?;
        let index = self.index.with_extension("submodule");
        let git = |args: &[&str]| {
            let git = self.git_in_submodule(path, &index, &objects, args);
            git.attributes_from(commit)
        };
        remove(&index)?;
        let found = (|| {
            git(&["read-tree", commit]).run()?;
            // Reads the files. Exits with status 1 if one of them differs.
            git(&["update-index", "-q", "--refresh"]).find()?;
            // The nested ones are for the caller. Git would run in them with their settings.
            let modified = [
                "diff-files",
                "--name-only",
                "-z",
                "--ignore-submodules=dirty",
            ];
            let new = ["ls-files", "--others", "--exclude-standard", "-z"];
            Ok(InSubmodule {
                modified: paths(&git(&modified).bytes()?),
                untracked: paths(&git(&new).bytes()?),
                entries: git(&["ls-files", "--stage", "-z"]).text()?,
            })
        })();
        remove(&index)?;
        found
    }

    /// Git with `args` in the worktree and with the index of the worktree itself, which has what
    /// somebody has staged. Git does not write to it, because a person can work there.
    pub(crate) fn git_with_its_index(&self, args: &[&str]) -> Git {
        self.git_in(&self.worktree, &self.git_dir.join("index"), args)
            .env("GIT_OPTIONAL_LOCKS", "0")
    }

    /// Git with `args` on the files in `worktree`, which is that of the task or a
    /// submodule in it, and with the index `index`.
    fn git_in(
        &self,
        worktree: &Path,
        index: &Path,
        args: impl IntoIterator<Item: AsRef<OsStr>>,
    ) -> Git {
        let git = Git::new(Hooks::Off, None, worktree)
            .env("GIT_DIR", &self.git_dir)
            .env("GIT_COMMON_DIR", &self.common_dir)
            .env("GIT_WORK_TREE", worktree)
            .env("GIT_INDEX_FILE", index)
            // The index must be one file, and the files must be read again if Git can
            // tell that anything about them changed.
            .settings(&[
                "core.splitIndex=false",
                "core.untrackedCache=false",
                "core.trustctime=true",
                "core.checkStat=default",
            ])
            .args(args);
        let git = if self.is_apart {
            apart::alone(git)
        } else {
            git
        };
        match &self.objects {
            Some(objects) => git
                .env("GIT_OBJECT_DIRECTORY", objects)
                .env(ALTERNATES, alternate(&self.common_dir.join("objects"))),
            None => git,
        }
    }
}

impl Drop for TaskGit {
    fn drop(&mut self) {
        if let Err(error) = remove(&self.index) {
            tracing::warn!(%error, "could not delete the index of a task");
        }
        if let Some(Err(error)) = self.objects.as_deref().map(remove_dir) {
            tracing::warn!(%error, "could not delete the files that were kept");
        }
    }
}

/// The Git directory of `dir` that `which` names, an option of `git rev-parse`.
pub(crate) fn dir_of(dir: &Path, which: &str) -> Result<PathBuf, Error> {
    git(dir, ["rev-parse", "--path-format=absolute", which]).path()
}

/// The Git directory of `dir` itself, and the one that it shares with other worktrees.
fn dirs_of(dir: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let (own, common) = ("--git-dir", "--git-common-dir");
    let both = git(dir, ["rev-parse", "--path-format=absolute", own, common]).text();
    let both = both.unwrap_or_default();
    let lines: Vec<&str> = both.split_terminator('\n').collect();
    if let [own, common] = lines[..] {
        return Ok((own.into(), common.into()));
    }
    // Git failed, or a path has a line break in it, so that nothing tells where the first
    // one ends.
    Ok((dir_of(dir, own)?, dir_of(dir, common)?))
}

/// The paths that git prints with a zero byte after each.
pub(crate) fn paths(listed: &[u8]) -> Vec<PathBuf> {
    let paths = listed.split(|&byte| byte == 0);
    let paths = paths.filter(|path| !path.is_empty());
    paths.map(|path| OsStr::from_bytes(path).into()).collect()
}

/// The paths and commits of other repositories in the output of `git ls-files
/// --stage -z` or `git ls-tree -z`.
pub(crate) fn gitlinks(entries: &str) -> impl Iterator<Item = (&str, &str)> {
    entries.split_terminator('\0').filter_map(|entry| {
        let (fields, path) = entry.split_once('\t')?;
        let mut fields = fields.split(' ');
        let mode = fields.next()?;
        let commit = fields.find(|field| *field != "commit")?;
        (mode == GITLINK).then_some((path, commit))
    })
}

/// The `path` of a submodule that [`gitlinks`] found. Fails if Git printed something that is not
/// UTF-8, because the submodule is then at another path, where nobody would look into it.
fn known_path(path: &str) -> Result<&Path, Error> {
    if path.contains(char::REPLACEMENT_CHARACTER) {
        return Err(Error::non_utf8_path(Path::new(path)));
    }
    Ok(Path::new(path))
}

/// The pathspec that leaves out `path`, relative to the worktree, and what is below it.
fn excluding(path: &Path) -> OsString {
    let mut pathspec = OsString::from(":(exclude,top,literal)");
    pathspec.push(path);
    pathspec
}

/// The pathspec that leaves out the submodule at `path`, relative to the worktree, also if it is
/// in an ignored directory. `git add` fails if a pathspec names something ignored, but it compares
/// only what is before the first wildcard, so this one starts with a wildcard.
fn excluding_submodule(path: &Path) -> OsString {
    let mut pathspec = b":(exclude,top,glob)".to_vec();
    for (index, &byte) in path.as_os_str().as_bytes().iter().enumerate() {
        match (index, byte) {
            (0, _) => pathspec.extend([b'[', b'\\', byte, b']']),
            (_, b'*' | b'?' | b'[' | b'\\') => pathspec.extend([b'\\', byte]),
            _ => pathspec.push(byte),
        }
    }
    OsString::from_vec(pathspec)
}

/// The content of the file at `path`, or `None` if there is none.
pub(crate) fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let read = || {
        let mut content = Vec::new();
        // The agent can put a FIFO in its place, which would wait for a writer.
        OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
            .open(path)?
            .read_to_end(&mut content)?;
        Ok::<_, std::io::Error>(content)
    };
    match read() {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(file_error(path, &error)),
    }
}

fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(file_error(path, &error)),
        _ => Ok(()),
    }
}

pub(crate) fn remove_dir(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(file_error(path, &error)),
        _ => Ok(()),
    }
}

/// `path` as an entry of [`ALTERNATES`], which separates them with colons.
fn alternate(path: &Path) -> String {
    let path = path.to_string_lossy();
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(crate) fn file_error(path: &Path, error: &std::io::Error) -> Error {
    Error::other(format!("could not use {}: {error}", path.display()))
}

/// Whether the ref `head` is the one of `branch`.
fn is_branch(head: Option<&str>, branch: &str) -> bool {
    head.and_then(|head| head.strip_prefix("refs/heads/")) == Some(branch)
}
