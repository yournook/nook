//! Git in the worktree of a task, without trusting what the worktree says.
//!
//! An agent can write to its worktree and to the Git directory, so it can make
//! Git report something else than what is on disk: with flags in the index,
//! with another repository in place of `.git`, or with a nested repository.
//! [`TaskGit`] is opened before the agent starts. It keeps using the Git
//! directory it found then, and an index of its own that it fills from the disk.
//! The settings of the worktree and those that the repository shares with it are not
//! covered here: [`refs`](crate::refs) compares them.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use rustix::fs::OFlags;

use crate::Error;
use crate::git::{self, PATCH_OPTIONS, untracked_path};
use crate::task::TaskId;

/// How many changed files an error names.
const MAX_LISTED: usize = 10;

/// Names more directories in which git looks for objects.
const ALTERNATES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";

/// The mode of an entry that names a commit of another repository.
const GITLINK: &str = "160000";

/// The files that are not as in a commit or a tree.
#[derive(Debug)]
pub(crate) struct Differing {
    /// Those that it has, and that differ or are gone.
    pub(crate) tracked: Vec<String>,
    /// Those that it does not have, without ignored ones. A directory that is a
    /// repository of its own ends with `/`.
    pub(crate) new: Vec<String>,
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
    /// Fails if `worktree` is in no repository or a file of it cannot be read.
    pub fn open(worktree: &Path, index: PathBuf) -> Result<Self, Error> {
        let dir = |which| {
            let args = ["rev-parse", "--path-format=absolute", which];
            git::run_git(worktree, &args).map(|path| PathBuf::from(path.trim_end_matches('\n')))
        };
        let git = Self {
            worktree: worktree.to_path_buf(),
            git_dir: dir("--git-dir")?,
            common_dir: dir("--git-common-dir")?,
            index,
            objects: None,
            filled_in: Vec::new(),
        };
        // Left by a crash.
        remove(&git.index)?;
        Ok(git)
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
    /// run, and if a file of the Git directory cannot be read.
    pub fn reopen(id: TaskId, repo: &Path, worktree: &Path, index: PathBuf) -> Result<Self, Error> {
        let gone = || worktree_gone(id, worktree);
        let dir = |dir: &Path, which| {
            let args = ["rev-parse", "--path-format=absolute", which];
            git::run_git(dir, &args).map(|path| PathBuf::from(path.trim_end_matches('\n')))
        };
        if !worktree.is_dir() {
            return Err(gone());
        }
        let (git_dir, common_dir) = (
            dir(worktree, "--git-dir")?,
            dir(worktree, "--git-common-dir")?,
        );
        let canonical = |path: &Path| path.canonicalize().map_err(|_| gone());
        let repository = canonical(&dir(repo, "--git-common-dir")?)?;
        let common = canonical(&common_dir)?;
        let own = canonical(&git_dir)?;
        if common != repository || own.parent() != Some(common.join("worktrees").as_path()) {
            return Err(gone());
        }
        let pointer = read_if_exists(&own.join("gitdir"))?.ok_or_else(gone)?;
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
        Self::open(worktree, index)
    }

    /// Finds the submodules that are filled in now, also those in other submodules. No
    /// agent may run. [`ensure_matches`](Self::ensure_matches) then expects their files,
    /// and cannot tell without this whether an empty one was ever filled in.
    pub(crate) fn remember_submodules(&mut self) -> Result<(), Error> {
        let args = ["ls-tree", "-r", "-z", "--full-tree", "HEAD"];
        let mut entries = self.run(&args)?;
        let mut found = vec![PathBuf::new()];
        let mut searched = 0;
        while let Some(repository) = found.get(searched).cloned() {
            if searched > 0 {
                // One in which nothing is checked out has no submodules either.
                let dir = self.worktree.join(&repository);
                entries = git::run_git(&dir, &args).unwrap_or_default();
            }
            searched += 1;
            let submodules = gitlinks(&entries).map(|(path, _)| repository.join(path));
            found.extend(submodules.filter(|path| {
                let pointer = self.worktree.join(path).join(".git");
                fs::symlink_metadata(pointer).is_ok()
            }));
        }
        self.filled_in = found.split_off(1);
        Ok(())
    }

    /// Fails unless `branch` is checked out in the worktree.
    pub(crate) fn ensure_on_branch(&self, branch: &str) -> Result<(), Error> {
        let head = self
            .find(&["symbolic-ref", "--quiet", "HEAD"])?
            .map(|head| head.trim().to_owned());
        if head.as_deref() == Some(&format!("refs/heads/{branch}")) {
            return Ok(());
        }
        Err(Error::other(format!(
            "the worktree is on {}, not on the task's branch {branch:?}",
            head.as_deref().unwrap_or("a detached HEAD")
        )))
    }

    /// Runs git and returns its standard output.
    pub(crate) fn run(&self, args: &[&str]) -> Result<String, Error> {
        git::output_of(args, self.command(&self.worktree, &self.index, args))
    }

    /// Like [`run`](Self::run), but returns `None` when git exits with status 1.
    pub(crate) fn find(&self, args: &[&str]) -> Result<Option<String>, Error> {
        git::found(args, self.command(&self.worktree, &self.index, args))
            .map(|output| output.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// What changed between `base_commit` and `commit`, as a patch that
    /// `git apply` accepts on `base_commit`. It is empty if nothing changed. A
    /// binary file is in it as a Git binary patch, which is text. A renamed file
    /// is a deleted and an added one.
    ///
    /// `diff-tree` ignores most of the user's configuration, and the options
    /// undo the rest. The attributes, which decide what counts as binary, come
    /// from `base_commit`, so that the agent cannot hide the lines of a file.
    /// Git before 2.41 reads them from the worktree instead.
    pub(crate) fn diff(&self, base_commit: &str, commit: &str) -> Result<Vec<u8>, Error> {
        let mut args = vec![
            "-c",
            "core.quotePath=true",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "diff.suppressBlankEmpty=false",
            "diff-tree",
        ];
        args.extend(PATCH_OPTIONS);
        args.extend(["--binary", "--full-index", base_commit, commit]);
        let mut command = self.command(&self.worktree, &self.index, &args);
        command.env("GIT_ATTR_SOURCE", base_commit);
        git::bytes_of(&args, command)
    }

    /// The content of the blob `id`, of which at most `limit` bytes are read.
    pub(crate) fn blob(&self, id: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let args = ["cat-file", "blob", id];
        let command = self.command(&self.worktree, &self.index, &args);
        git::bytes_up_to(limit, &args, command)
    }

    /// Fills the index with `commit`. Entries that stay the same keep what is
    /// known about their files.
    pub(crate) fn read(&self, commit: &str) -> Result<(), Error> {
        self.run(&["read-tree", "--reset", commit]).map(drop)
    }

    /// The commit that is checked out.
    pub(crate) fn head(&self) -> Result<String, Error> {
        let head = self.run(&["rev-parse", "HEAD"])?;
        Ok(head.trim().to_owned())
    }

    /// Whether the index has a submodule.
    pub(crate) fn has_submodules(&self) -> Result<bool, Error> {
        let entries = self.run(&["ls-files", "--stage", "-z"])?;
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

    /// Takes out of the index what is at or below the `prepared` paths, unless `HEAD`
    /// has it.
    ///
    /// This is for after `git add`, which fails if a pathspec, even an excluding one,
    /// names an ignored file. It also covers a path that the agent has staged.
    pub(crate) fn leave_out(&self, prepared: &[PathBuf]) -> Result<(), Error> {
        for path in prepared {
            let path = path
                .to_str()
                .ok_or_else(|| Error::NonUtf8Path { path: path.clone() })?;
            let tracked = self.run(&["ls-tree", "HEAD", "--", path])?;
            if tracked.is_empty() {
                self.run(&[
                    "--literal-pathspecs",
                    "rm",
                    "--cached",
                    "-r",
                    "--force",
                    "--quiet",
                    "--ignore-unmatch",
                    "--",
                    path,
                ])?;
            }
        }
        Ok(())
    }

    /// Keeps the files of the worktree as they are now, without ignored ones and
    /// without the `prepared` paths that `HEAD` does not have, and returns the tree
    /// that has them. Their objects go to the new directory `objects`, not to the
    /// repository, and every later command finds them there.
    pub(crate) fn keep_files(
        &mut self,
        objects: PathBuf,
        prepared: &[PathBuf],
    ) -> Result<String, Error> {
        // Left by a crash.
        remove_dir(&objects)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&objects)
            .map_err(|error| file_error(&objects, &error))?;
        let kept = (|| {
            self.read("HEAD")?;
            let run = |args: &[&str]| {
                let mut command = self.command(&self.worktree, &self.index, args);
                let repository = alternate(&self.common_dir.join("objects"));
                command
                    .env("GIT_OBJECT_DIRECTORY", &objects)
                    .env(ALTERNATES, repository);
                git::output_of(args, command)
            };
            run(&["add", "--all"])?;
            self.leave_out(prepared)?;
            run(&["write-tree"]).map(|tree| tree.trim().to_owned())
        })();
        if kept.is_ok() {
            self.objects = Some(objects);
        } else {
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
        let mut args = vec![
            "--literal-pathspecs",
            "-c",
            "core.quotePath=false",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "diff.suppressBlankEmpty=false",
            "-c",
            &threshold,
            "diff-files",
        ];
        args.extend(PATCH_OPTIONS);
        // The last one counts. Git would run in a submodule with its settings.
        args.extend(["--ignore-submodules=dirty", "--"]);
        args.extend(paths);
        let mut command = self.command(&self.worktree, &self.index, &args);
        command.env("GIT_ATTR_SOURCE", start);
        git::bytes_up_to(limit, &args, command)
    }

    /// The paths of the files that are not as in `commit`, which the index has to
    /// hold. It can also be a tree. As for [`diff`](Self::diff), the attributes come
    /// from `commit`.
    pub(crate) fn paths_that_differ(&self, commit: &str) -> Result<Differing, Error> {
        let command = |args: &[&str]| {
            let mut command = self.command(&self.worktree, &self.index, args);
            command.env("GIT_ATTR_SOURCE", commit);
            command
        };
        // Reads the files. Exits with status 1 if one of them differs.
        let refresh = ["update-index", "-q", "--refresh"];
        git::found(&refresh, command(&refresh))?;
        let differs = [
            "diff-files",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=dirty",
        ];
        let new = ["ls-files", "--others", "--exclude-standard", "-z"];
        let paths = |args: &[&str]| {
            let output = git::output_of(args, command(args))?;
            let paths = output.split_terminator('\0').map(str::to_owned);
            Ok::<_, Error>(paths.collect())
        };
        Ok(Differing {
            tracked: paths(&differs)?,
            new: paths(&new)?,
        })
    }

    /// Gives the worktree itself the index that was committed, so that Git
    /// shows the files as committed there too.
    pub(crate) fn publish_index(&self) -> Result<(), Error> {
        // Renamed into place, so that a link in its place is not followed.
        let new = self.git_dir.join("nook-index");
        remove(&new)?;
        fs::copy(&self.index, &new)
            .and_then(|_| fs::rename(&new, self.git_dir.join("index")))
            .map_err(|error| file_error(&new, &error))
    }

    /// Fails if a commit of another repository is in the index and not in
    /// `base_commit`. The task branch would name it, but nothing would have it.
    pub(crate) fn refuse_new_repositories(&self, base_commit: &str) -> Result<(), Error> {
        let known = self.run(&["ls-tree", "-r", "-z", "--full-tree", base_commit])?;
        let known: Vec<&str> = gitlinks(&known).map(|(path, _)| path).collect();
        let entries = self.run(&["ls-files", "--stage", "-z"])?;
        match gitlinks(&entries).find(|(path, _)| !known.contains(path)) {
            Some((path, _)) => Err(Error::other(format!(
                "{path} is a git repository of its own, so its files would not be in the commit; \
                 add a submodule to the base branch first"
            ))),
            None => Ok(()),
        }
    }

    /// Fails if the worktree holds something else than `commit`: another commit
    /// is checked out, or a file differs from it or is not in it. Ignored files
    /// do not count, and neither does what is untracked at or below `prepared`.
    ///
    /// Every file is read. Git takes a file for unchanged if its size and times are those
    /// in the index, but it compares the times in whole seconds, so an index from before a
    /// check does not do. The attributes come from `commit`: with a `.gitattributes` that
    /// is ignored, the agent could make Git convert a file to what the commit has. Git
    /// before 2.41 reads them from the worktree instead.
    pub(crate) fn ensure_matches(&self, commit: &str, prepared: &[PathBuf]) -> Result<(), Error> {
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
            let mut command = self.command(&self.worktree, &self.index, &args);
            command.env("GIT_ATTR_SOURCE", commit);
            let status = git::output_of(&args, command)?;
            let is_prepared = |path: &Path| prepared.iter().any(|entry| path.starts_with(entry));
            changes.extend(
                status
                    .split_terminator('\0')
                    .filter(|record| !untracked_path(record).is_some_and(is_prepared))
                    .map(str::to_owned),
            );
            let entries = self.run(&["ls-files", "--stage", "-z"])?;
            for (path, commit) in gitlinks(&entries) {
                self.compare_submodule(Path::new(path), commit, &mut changes)?;
            }
        } else {
            changes.push(format!("HEAD is {head}"));
        }
        if changes.is_empty() {
            return Ok(());
        }
        let hidden = changes.len().saturating_sub(MAX_LISTED);
        changes.truncate(MAX_LISTED);
        if hidden > 0 {
            changes.push(format!("and {hidden} more"));
        }
        // A path may contain control characters, even a newline.
        let changes: Vec<String> = changes
            .iter()
            .map(|change| change.replace(char::is_control, "?"))
            .collect();
        Err(Error::other(format!(
            "the worktree does not match the commit {commit}, so a result would not belong to it \
             (ignore the files that a check writes):\n{}",
            changes.join("\n")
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
        changes: &mut Vec<String>,
    ) -> Result<(), Error> {
        let dir = self.worktree.join(path);
        let is_empty = match fs::read_dir(&dir) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) if error.kind() == ErrorKind::NotFound => true,
            Err(error) => return Err(file_error(&dir, &error)),
        };
        if is_empty {
            if self.filled_in.iter().any(|filled| filled == path) {
                changes.push(format!(" D {}/", path.display()));
            }
            return Ok(());
        }
        if fs::symlink_metadata(dir.join(".git")).is_err() {
            changes.push(format!("?? {}/", path.display()));
            return Ok(());
        }
        let args = [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ];
        let objects = git::run_git(&dir, &args)?;
        let index = self.index.with_extension("submodule");
        let command = |args: &[&str]| {
            let mut command = self.command(&dir, &index, args);
            command
                .env(ALTERNATES, objects.trim_end_matches('\n'))
                .env("GIT_ATTR_SOURCE", commit);
            command
        };
        let run = |args: &[&str]| git::output_of(args, command(args));
        remove(&index)?;
        let found = (|| {
            run(&["read-tree", commit])?;
            // Reads the files. Exits with status 1 if one of them differs.
            let refresh = ["update-index", "-q", "--refresh"];
            git::found(&refresh, command(&refresh))?;
            let modified = run(&["diff-files", "--name-only", "-z"])?;
            let untracked = run(&["ls-files", "--others", "--exclude-standard", "-z"])?;
            let entries = run(&["ls-files", "--stage", "-z"])?;
            Ok::<_, Error>((modified, untracked, entries))
        })();
        remove(&index)?;
        let (modified, untracked, entries) = found?;
        for (kind, paths) in [(" M", modified), ("??", untracked)] {
            for changed in paths.split_terminator('\0') {
                changes.push(format!("{kind} {}", path.join(changed).display()));
            }
        }
        for (nested, commit) in gitlinks(&entries) {
            self.compare_submodule(&path.join(nested), commit, changes)?;
        }
        Ok(())
    }

    fn command(&self, worktree: &Path, index: &Path, args: &[&str]) -> Command {
        let mut command = git::command(worktree);
        command
            .env("GIT_DIR", &self.git_dir)
            .env("GIT_COMMON_DIR", &self.common_dir)
            .env("GIT_WORK_TREE", worktree)
            .env("GIT_INDEX_FILE", index)
            // The index must be one file, and the files must be read again if Git can
            // tell that anything about them changed.
            .args(["-c", "core.splitIndex=false"])
            .args(["-c", "core.untrackedCache=false"])
            .args(["-c", "core.trustctime=true"])
            .args(["-c", "core.checkStat=default"])
            .args(args);
        if let Some(objects) = &self.objects {
            command.env(ALTERNATES, alternate(objects));
        }
        command
    }
}

impl Drop for TaskGit {
    fn drop(&mut self) {
        if let Err(error) = remove(&self.index) {
            tracing::warn!(%error, "could not delete the index of a task");
        }
        if let Some(Err(error)) = self.objects.as_deref().map(remove_dir) {
            tracing::warn!(%error, "could not delete the files from before a conversation");
        }
    }
}

/// The paths and commits of other repositories in the output of `git ls-files
/// --stage -z` or `git ls-tree -z`.
fn gitlinks(entries: &str) -> impl Iterator<Item = (&str, &str)> {
    entries.split_terminator('\0').filter_map(|entry| {
        let (fields, path) = entry.split_once('\t')?;
        let mut fields = fields.split(' ');
        let mode = fields.next()?;
        let commit = fields.find(|field| *field != "commit")?;
        (mode == GITLINK).then_some((path, commit))
    })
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

fn remove_dir(path: &Path) -> Result<(), Error> {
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
    Error::GitFile {
        path: path.to_path_buf(),
        detail: error.to_string(),
    }
}
