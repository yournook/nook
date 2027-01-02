//! Git in the worktree of a task, without trusting what the worktree says.
//!
//! An agent can make Git report something else than what is on disk: with flags in the index, with
//! another repository in place of `.git`, or with a nested repository. [`TaskGit`] is opened before
//! the agent starts, and keeps the Git directory that it found then and an index of its own.
//! [`refs`](crate::run::refs) compares the settings.

mod blobs;
#[cfg(test)]
pub(crate) mod fixture;
pub(crate) mod ignored;
mod moved;
mod now;
pub(crate) mod sparse;
mod submodules;
#[cfg(test)]
mod tests;
mod uncommitted;

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::repository::git::{
    Git, Hooks, PATCH_OPTIONS, PATCH_SETTINGS, PROTOCOLS, git, listed, untracked_path,
};
use crate::repository::prepared::made::{LeftOut, is_below};
pub(crate) use crate::repository::task_git::blobs::Blobs;
use crate::repository::task_git::ignored::Ignored;
use crate::repository::task_git::sparse::staged::Expected;
use crate::system::error::describe;
use crate::system::files::{file_error, is_gone, read_if_exists, remove, remove_dir};
use nook_protocol::task::TaskId;

const MAX_LISTED: usize = 10;

const ALTERNATES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";

const LIST_TREE: [&str; 4] = ["ls-tree", "-r", "-z", "--full-tree"];

/// The mode of an entry that names a commit of another repository.
pub(crate) const GITLINK: &str = "160000";

#[derive(Debug)]
pub(crate) struct Differing {
    pub(crate) tracked: Vec<String>,
    /// Without ignored ones. A directory that is a repository of its own ends with `/`.
    pub(crate) new: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compared {
    Files,
    /// Everything that would be lost with the worktree, also what is staged.
    All,
}

#[derive(Debug)]
pub(crate) struct InSubmodule {
    pub(crate) modified: Vec<PathBuf>,
    untracked: Vec<PathBuf>,
    pub(crate) entries: String,
}

#[derive(Debug)]
pub struct TaskGit {
    worktree: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    index: PathBuf,
    /// Where [`keep_files`](Self::keep_files) put its objects. Deleted on drop.
    objects: Option<PathBuf>,
    filled_in: Vec<PathBuf>,
}

pub(crate) fn worktree_gone(id: TaskId, worktree: &Path) -> Error {
    Error::other(format!(
        "the worktree {} of task {id} is gone, or is no longer a worktree of this repository, so \
         the task cannot run again",
        worktree.display()
    ))
}

impl TaskGit {
    /// No agent may have changed `worktree` yet. `index` is from
    /// [`NookDir::task_index`](crate::system::paths::NookDir::task_index).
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
        };
        git.unlock()?;
        remove(&git.index)?;
        Ok(git)
    }

    /// Removes the lock that a killed Git left next to the index, because Git does not write the
    /// index then. No Git may work with it.
    fn unlock(&self) -> Result<(), Error> {
        let mut lock = self.index.clone().into_os_string();
        lock.push(".lock");
        remove(Path::new(&lock))
    }

    /// Finds the repository of `worktree` for a later run, after an agent could change its `.git`.
    /// `repo` is any path inside the repository of the project, and `index` as for
    /// [`open`](Self::open).
    ///
    /// The Git directory of the worktree must be one of the repository's `worktrees`, and the
    /// `gitdir` file in there must point back to this worktree. A copy of the repository, or the
    /// Git directory of another worktree, does not do. The settings of the worktree itself are
    /// taken as they are.
    pub(crate) fn reopen(
        id: TaskId,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        Self::reopen_or(|| worktree_gone(id, worktree), repo, worktree, index)
    }

    /// Fails with `gone` only if it is certain that the worktree is not one of the repository.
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

    /// Leaves the index of the worktree itself as it is, for what does not read it.
    pub(crate) fn reopen_as_it_is(
        id: TaskId,
        repo: &Path,
        worktree: &Path,
        index: PathBuf,
    ) -> Result<Self, Error> {
        Self::find(|| worktree_gone(id, worktree), repo, worktree, index)
    }

    /// Leaves the index of the worktree itself as it is.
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

    /// No agent may run. Without this, [`ensure_matches`](Self::ensure_matches) cannot tell whether
    /// an empty submodule was ever filled in.
    pub(crate) fn remember_submodules(&mut self) -> Result<(), Error> {
        self.filled_in = self.submodules()?;
        Ok(())
    }

    pub(crate) fn submodules(&self) -> Result<Vec<PathBuf>, Error> {
        self.submodules_in("HEAD")
    }

    /// `commit` can also be a tree.
    pub(crate) fn submodules_in(&self, commit: &str) -> Result<Vec<PathBuf>, Error> {
        let entries = self.git(LIST_TREE).args([commit]).text()?;
        let mut found = self.submodules_among(Path::new(""), &entries);
        let mut searched = 0;
        while let Some(submodule) = found.get(searched) {
            // A submodule without a checkout has no submodules either. Whoever looks into one that
            // cannot be read hears of it then.
            let entries = self.entries_in(submodule).unwrap_or_default();
            let inner = self.submodules_among(submodule, &entries);
            found.extend(inner);
            searched += 1;
        }
        Ok(found)
    }

    fn submodules_among(&self, repository: &Path, entries: &str) -> Vec<PathBuf> {
        let submodules = gitlinks(entries).map(|(path, _)| repository.join(path));
        let is_filled_in = |path: &PathBuf| {
            let pointer = self.worktree.join(path).join(".git");
            fs::symlink_metadata(pointer).is_ok()
        };
        submodules.filter(is_filled_in).collect()
    }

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

    pub(crate) fn is_on_branch(&self, branch: &str) -> Result<bool, Error> {
        Ok(is_branch(self.checked_out()?.as_deref(), branch))
    }

    /// `None` for a detached HEAD.
    fn checked_out(&self) -> Result<Option<String>, Error> {
        self.git(["symbolic-ref", "--quiet", "HEAD"]).line()
    }

    pub(crate) fn git(&self, args: impl IntoIterator<Item: AsRef<OsStr>>) -> Git {
        self.git_in(&self.worktree, &self.index, args)
    }

    /// A patch that `git apply` accepts on `base_commit`, empty if nothing changed. A binary file
    /// is in it as text, and a renamed file is a deleted and an added one. The attributes come from
    /// `base_commit`, so that the agent cannot hide the lines of a file.
    pub(crate) fn diff(&self, base_commit: &str, commit: &str) -> Result<Vec<u8>, Error> {
        self.git(["-c", "core.quotePath=true"])
            .args(PATCH_SETTINGS)
            .args(["diff-tree"])
            .args(PATCH_OPTIONS)
            .args(["--binary", "--full-index", base_commit, commit])
            .attributes_from(base_commit)
            .bytes()
    }

    pub(crate) fn blobs(&self) -> Blobs<'_> {
        Blobs::new(self)
    }

    /// A file that a sparse checkout leaves out does not count as deleted then.
    pub(crate) fn read(&self, commit: &str) -> Result<(), Error> {
        self.git(["read-tree", "--reset", commit]).run()?;
        self.mark_left_out(&self.index).map(drop)
    }

    pub(crate) fn head(&self) -> Result<String, Error> {
        let head = self.git(["rev-parse", "HEAD"]).text()?;
        Ok(head.trim().to_owned())
    }

    pub(crate) fn has_submodules(&self) -> Result<bool, Error> {
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        Ok(gitlinks(&entries).next().is_some())
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub(crate) fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub(crate) fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// The index has to hold `HEAD`. What is `left_out` and not in `HEAD` is not added.
    pub(crate) fn add_changes(&self, left_out: &LeftOut) -> Result<(), Error> {
        let hidden = self.ignored_in_index(left_out.ignored())?;
        let hidden: Vec<_> = hidden.iter().map(|it| it.as_os_str().as_bytes()).collect();
        self.set_bits(&self.index, "--assume-unchanged", &hidden)?;
        let submodules = self.hide_submodules()?;
        // What is tracked counts also in a directory that is left out.
        self.git(["add", "--update", "--", ":/"]).run()?;
        self.show_submodules(&submodules)?;
        match self.new_besides(left_out)? {
            Some(new) if new.is_empty() => {}
            Some(new) => self.add(&["--literal-pathspecs"], &new)?,
            None => {
                // The submodules are staged already.
                let submodules = submodules.iter().map(|it| excluding_submodule(&it.path));
                let mut all = vec![OsString::from(":/")];
                all.extend(submodules);
                self.add(&[], &all)?;
            }
        }
        // Git would pass over them in the worktree too, which can get this index.
        self.set_bits(&self.index, "--no-assume-unchanged", &hidden)?;
        self.leave_out(left_out.placed())
    }

    /// What of the worktree is new and not `left_out`, or `None` if nothing has to be left out. Git
    /// would take minutes if thousands of paths were excluded instead.
    fn new_besides(&self, left_out: &LeftOut) -> Result<Option<Vec<OsString>>, Error> {
        let made = left_out.made_in(&self.worktree);
        if made.is_empty() && left_out.ignored().is_empty() {
            return Ok(None);
        }
        let others = ["ls-files", "--others", "--exclude-standard", "-z"];
        let mut new = paths(&self.git(others).bytes()?);
        let all = new.len();
        new.retain(|path| !is_below(&made, path) && !left_out.ignored().has(path));
        let has_all = new.len() == all;
        Ok((!has_all).then(|| new.into_iter().map(PathBuf::into_os_string).collect()))
    }

    fn add(&self, options: &[&str], pathspecs: &[OsString]) -> Result<(), Error> {
        // They can be more than fits into arguments.
        let add = [
            "add",
            "--all",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        let add = [options, &add].concat();
        let pathspecs = pathspecs.join(OsStr::new("\0"));
        self.feed(&self.index, &add, pathspecs.as_bytes())
    }

    /// Another commit can have one of these files. Git then takes the file in the worktree for the
    /// same, and does not read it.
    fn ignored_in_index(&self, ignored: &Ignored) -> Result<Vec<PathBuf>, Error> {
        if ignored.is_empty() {
            return Ok(Vec::new());
        }
        let mut tracked = paths(&self.git(["ls-files", "-z"]).bytes()?);
        tracked.retain(|path| ignored.has(path));
        Ok(tracked)
    }

    /// For after `git add`, which fails if a pathspec names an ignored file. This also covers a
    /// path that the agent has staged.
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

    /// Returns a tree with the files as they are now, without ignored ones and what is `left_out`
    /// and not in `HEAD`. Its objects, and those of every later command, go to the new directory
    /// `objects`, not to the repository.
    ///
    /// With `to_commit`, the tree is what a commit would have, and this fails if a commit would.
    pub(crate) fn keep_files(
        &mut self,
        objects: PathBuf,
        left_out: &LeftOut,
        to_commit: Option<&Expected>,
    ) -> Result<String, Error> {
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

    /// The index has to hold `start`, from which the attributes come. The patch has at most `limit`
    /// bytes, and files of more than `max_file` bytes count as binary.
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
            // The last one counts. Git would run in a submodule.
            .args(["--ignore-submodules=dirty", "--"])
            .args(paths)
            .attributes_from(start)
            .bytes_up_to(limit)
    }

    /// The index has to hold `commit`, which can also be a tree. The attributes come from it.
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

    /// So that Git shows the files as committed in the worktree itself too.
    pub(crate) fn publish_index(&self) -> Result<(), Error> {
        self.publish(&self.index)
    }

    fn publish(&self, index: &Path) -> Result<(), Error> {
        // Renamed into place, so that a link in its place is not followed.
        let new = self.git_dir.join("nook-index");
        remove(&new)?;
        fs::copy(index, &new)
            .and_then(|_| fs::rename(&new, self.git_dir.join("index")))
            .map_err(|error| file_error(&new, &error))
    }

    /// Fails if a commit of another repository is in the index and not in `base_commit`, because
    /// nothing would have it.
    pub(crate) fn refuse_new_repositories(&self, base_commit: &str) -> Result<(), Error> {
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        let mut found = gitlinks(&entries).peekable();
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

    /// Fails if another commit is checked out, or a file differs from `commit` or is not in it.
    /// Ignored files do not count, and neither does what is untracked and `left_out`.
    ///
    /// Every file is read, because Git compares times in whole seconds, so an index from before a
    /// check does not do. The attributes come from `commit`: with a `.gitattributes` that is
    /// ignored, the agent could make Git convert a file to what the commit has.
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
            let is_left_out = left_out.untracked_in(&self.worktree);
            changes.extend(
                status
                    .into_iter()
                    .filter(|record| !untracked_path(record).is_some_and(&is_left_out)),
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

    /// Git itself would ask the repository in the submodule, which the agent controls. Only its
    /// objects are used here. A submodule that is not filled in is empty or missing.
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

    /// `None` if no commit is checked out. Only the ref is read, because Git could fetch the commit
    /// with a program that the settings of the submodule name.
    ///
    /// The submodule has to be filled in, or Git would take the repository around it.
    pub(crate) fn checked_out_in(&self, path: &Path) -> Result<Option<String>, Error> {
        let args = ["--git-dir=.git", "rev-parse", "--verify", "--quiet", "HEAD"];
        let head = git(&self.worktree.join(path), args);
        head.env(PROTOCOLS, "").line()
    }

    fn place_in(&self, path: &Path, what: &str) -> Result<PathBuf, Error> {
        let args = ["--git-dir=.git", "rev-parse", "--path-format=absolute"];
        let place = git(&self.worktree.join(path), args);
        place.env(PROTOCOLS, "").args(["--git-path", what]).path()
    }

    /// Uses only the `objects` of the submodule. It fetches none that is missing, because nobody
    /// may ever answer.
    fn git_in_submodule(&self, path: &Path, index: &Path, objects: &Path, args: &[&str]) -> Git {
        self.git_in(&self.worktree.join(path), index, args)
            .env(ALTERNATES, alternate(objects))
            .env(PROTOCOLS, "")
    }

    /// Empty if no commit is checked out. An agent can have written the settings in there.
    fn entries_in(&self, path: &Path) -> Result<String, Error> {
        let Some(commit) = self.checked_out_in(path)? else {
            return Ok(String::new());
        };
        let objects = self.place_in(path, "objects")?;
        let list = self.git_in_submodule(path, &self.index, &objects, &LIST_TREE);
        list.args([commit]).text()
    }

    /// Uses only the objects of the repository in there, because its settings can name programs
    /// that Git would run.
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
            git(&["update-index", "-q", "--refresh"]).find()?;
            // The caller looks into the nested ones. Git would run in them.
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

    /// The index of the worktree itself has what somebody has staged. Git does not write to it,
    /// because a person can work there.
    pub(crate) fn git_with_its_index(&self, args: &[&str]) -> Git {
        self.git_in(&self.worktree, &self.git_dir.join("index"), args)
            .env("GIT_OPTIONAL_LOCKS", "0")
    }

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
            // The index must be one file, and Git must read a file again if anything about it
            // changed.
            .settings(&[
                "core.splitIndex=false",
                "core.untrackedCache=false",
                "core.trustctime=true",
                "core.checkStat=default",
            ])
            .args(args);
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

/// `which` is an option of `git rev-parse`.
pub(crate) fn dir_of(dir: &Path, which: &str) -> Result<PathBuf, Error> {
    git(dir, ["rev-parse", "--path-format=absolute", which]).path()
}

fn dirs_of(dir: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let (own, common) = ("--git-dir", "--git-common-dir");
    let both = git(dir, ["rev-parse", "--path-format=absolute", own, common]).text();
    let both = both.unwrap_or_default();
    let lines: Vec<&str> = both.split_terminator('\n').collect();
    if let [own, common] = lines[..] {
        return Ok((own.into(), common.into()));
    }
    // With a line break in a path, nothing tells where the first one ends.
    Ok((dir_of(dir, own)?, dir_of(dir, common)?))
}

pub(crate) fn paths(listed: &[u8]) -> Vec<PathBuf> {
    let paths = listed.split(|&byte| byte == 0);
    let paths = paths.filter(|path| !path.is_empty());
    paths.map(|path| OsStr::from_bytes(path).into()).collect()
}

pub(crate) fn gitlinks(entries: &str) -> impl Iterator<Item = (&str, &str)> {
    entries.split_terminator('\0').filter_map(|entry| {
        let (fields, path) = entry.split_once('\t')?;
        let mut fields = fields.split(' ');
        let mode = fields.next()?;
        let commit = fields.find(|field| *field != "commit")?;
        (mode == GITLINK).then_some((path, commit))
    })
}

/// If the path is not UTF-8, the submodule is at another one, where nobody would look into it.
fn known_path(path: &str) -> Result<&Path, Error> {
    if path.contains(char::REPLACEMENT_CHARACTER) {
        return Err(Error::non_utf8_path(Path::new(path)));
    }
    Ok(Path::new(path))
}

/// `git add` fails if a pathspec names something ignored, but it compares only what is before the
/// first wildcard, so this one starts with a wildcard.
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

/// [`ALTERNATES`] separates its entries with colons.
fn alternate(path: &Path) -> String {
    let path = path.to_string_lossy();
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

fn is_branch(head: Option<&str>, branch: &str) -> bool {
    head.and_then(|head| head.strip_prefix("refs/heads/")) == Some(branch)
}
