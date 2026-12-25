//! What an interactive agent has changed since the conversation started, while it runs.
//!
//! [`Changes::open`] keeps the files as they are before the agent starts, and
//! [`Changes::since`] compares the worktree with them, whether the agent committed
//! something or not. If the agent merges the base branch, what others changed there
//! would count too, so the worktree is then compared with the merged commit, see
//! [`crate::bases`].
//!
//! Nothing in the worktree, its index, the branch, or the objects of the repository is
//! touched: the index and the files from the start are in files of their own below the
//! data directory.
//!
//! However many clients ask, the changes are computed at most once in [`INTERVAL`],
//! and Git is at rest for most of the time also if it is slow.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::Bases;
use crate::commits::{FILE_HEADER, name_in_header};
use crate::error::describe;
use crate::prepared::made::{LeftOut, is_below};
use crate::protocol::base64_text;
use crate::task_git::{Differing, TaskGit};

/// The shortest time between two computations.
const INTERVAL: Duration = Duration::from_secs(1);

/// After a computation, this many times its duration pass before the next one.
const REST: u32 = 4;

/// A larger file is named, but its lines are not shown.
pub const MAX_FILE: u64 = 1024 * 1024;

/// The most bytes of patches that are shown.
const MAX_PATCH: usize = 2 * 1024 * 1024;

/// The most files that are named.
const MAX_FILES: usize = 500;

/// The most bytes of paths that one Git command gets.
const MAX_PATHS: usize = 64 * 1024;

/// How far Git looks for a zero byte, which makes a file binary.
const BINARY_WITHIN: usize = 8000;

/// What the agent of a conversation has changed so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesSoFar {
    /// The changed files, ordered by path. With a lot of changes, some are left out.
    pub files: Vec<FileSoFar>,
    /// How many files have changed, also those that are left out. Ignored files do
    /// not count.
    pub total: u64,
}

/// A file in [`ChangesSoFar`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSoFar {
    /// The path, relative to the root of the worktree. Git escapes special characters.
    pub path: String,
    /// What happened to it. A renamed file is a deleted and an added one.
    pub change: Change,
    /// Its lines, or why they are not there.
    pub content: Content,
}

/// What happened to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// It is new.
    Added,
    /// It was there before.
    Modified,
    /// It is gone.
    Deleted,
}

/// The lines of a changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Content {
    /// The lines that changed.
    Lines {
        /// The number of added lines.
        added: u64,
        /// The number of deleted lines.
        deleted: u64,
        /// The hunks, and before them a change of the mode.
        #[serde(with = "base64_text")]
        patch: Vec<u8>,
    },
    /// It is binary, or it was larger than [`MAX_FILE`].
    Binary,
    /// It is larger than [`MAX_FILE`].
    TooLarge {
        /// Its size.
        bytes: u64,
    },
    /// It is a directory with a Git repository of its own.
    Repository,
    /// It cannot be read.
    Unreadable,
}

/// The changes of the session of a task, once its agent is about to start.
pub(crate) type Shared = Arc<Mutex<Option<Changes>>>;

/// What a comparison with the start found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Compared {
    /// Everything is as it was.
    Untouched,
    /// Something is not.
    Changed,
    /// Nook cannot tell.
    Unknown,
}

/// The worktree of one conversation and what is known about it.
#[derive(Debug)]
pub(crate) struct Changes {
    git: TaskGit,
    /// The tree with the files from the start, or the commit that was checked out
    /// then if they could not be kept.
    start: String,
    /// Whether they could be kept.
    is_kept: bool,
    /// The commit that was checked out then.
    head_at_start: String,
    /// The commit that the task branch started at.
    base_commit: String,
    bases: Bases,
    /// What [`Bases::merged`] said at the start.
    merged_at_start: String,
    /// What is not a change unless it is committed.
    left_out: LeftOut,
    /// How often the changes were computed.
    computed: u64,
    /// The computation that found something else than the one before.
    changed_at: u64,
    /// What the last computation found, or why it failed.
    latest: Result<ChangesSoFar, String>,
    /// When the next computation may begin.
    rests_until: Option<Instant>,
}

impl Changes {
    /// Keeps the files of the worktree of `git` as they are. No agent may run.
    ///
    /// `base_commit` is the commit that the task branch started at, `left_out` what is not
    /// committed, and `objects` a directory that nothing else uses.
    ///
    /// # Errors
    ///
    /// Fails if git fails, but not if only the files that are not committed cannot be
    /// kept. Those then count as changes of the agent.
    pub(crate) fn open(
        mut git: TaskGit,
        base_commit: String,
        bases: Bases,
        left_out: LeftOut,
        objects: PathBuf,
    ) -> Result<Self, Error> {
        let head = git.head()?;
        let kept = git.keep_files(objects, &left_out);
        let is_kept = kept.is_ok();
        let start = kept.unwrap_or_else(|error| {
            let error = describe(&error);
            tracing::warn!(error, "could not keep the files from before the agent");
            head.clone()
        });
        Ok(Self {
            is_kept,
            merged_at_start: bases.merged(&git, &base_commit)?,
            git,
            start,
            head_at_start: head,
            base_commit,
            bases,
            left_out,
            computed: 0,
            changed_at: 0,
            latest: Ok(ChangesSoFar::default()),
            rests_until: None,
        })
    }

    /// The number of the last computation, counted from 1, and what it found. That is
    /// left out if it is the same as at the computation `known`.
    ///
    /// # Errors
    ///
    /// Fails if the last computation failed.
    pub(crate) fn since(
        &mut self,
        known: Option<u64>,
    ) -> Result<(u64, Option<ChangesSoFar>), Error> {
        let began = Instant::now();
        if self.rests_until.is_none_or(|until| began >= until) {
            let found = self.compute().map_err(|error| describe(&error));
            self.rests_until = Some(Instant::now() + rest_after(began.elapsed()));
            self.computed += 1;
            if self.computed == 1 || found != self.latest {
                self.changed_at = self.computed;
                self.latest = found;
            }
        }
        match &self.latest {
            Err(detail) => Err(Error::other(format!(
                "could not read the changes: {detail}"
            ))),
            Ok(_) if known.is_some_and(|known| known >= self.changed_at) => {
                Ok((self.computed, None))
            }
            Ok(latest) => Ok((self.computed, Some(latest.clone()))),
        }
    }

    /// Whether the worktree is as it was at the start: `branch` is checked out, with the
    /// same commit and the same files. Ignored files do not count. What was in a
    /// submodule at the start is not known, and neither are files that could not be kept.
    ///
    /// # Errors
    ///
    /// Fails if git fails or the worktree is not on the branch of the task.
    pub(crate) fn compare(&self, branch: &str) -> Result<Compared, Error> {
        self.git.ensure_on_branch(branch)?;
        if self.git.head()? != self.head_at_start {
            return Ok(Compared::Changed);
        }
        let Differing { tracked, new } = self.differing(&self.start)?;
        let is_same = tracked.is_empty() && new.is_empty();
        Ok(match (is_same, self.is_kept) {
            (false, true) => Compared::Changed,
            (false, false) => Compared::Unknown,
            (true, _) if self.git.has_submodules()? => Compared::Unknown,
            (true, _) => Compared::Untouched,
        })
    }

    /// The paths of the files that are not as in `start`, without what is left out.
    fn differing(&self, start: &str) -> Result<Differing, Error> {
        self.git.read(start)?;
        let mut differing = self.git.paths_that_differ(start)?;
        // It is not committed either.
        let left_out = self.left_out.paths_in(self.git.worktree());
        let new = &mut differing.new;
        new.retain(|path| !is_below(&left_out, Path::new(path)));
        Ok(differing)
    }

    fn compute(&self) -> Result<ChangesSoFar, Error> {
        let merged = self.bases.merged(&self.git, &self.base_commit)?;
        let start = if merged == self.merged_at_start {
            &self.start
        } else {
            &merged
        };
        let Differing { tracked, new } = self.differing(start)?;
        let mut total = tracked.len() + new.len();

        let mut files = Vec::new();
        let mut asked = Vec::new();
        let mut room = MAX_PATHS;
        for path in tracked.iter().take(MAX_FILES) {
            let size = fs::symlink_metadata(self.git.worktree().join(path))
                .map_or(0, |metadata| metadata.len());
            if size > MAX_FILE {
                files.push(FileSoFar {
                    path: path.clone(),
                    change: Change::Modified,
                    content: Content::TooLarge { bytes: size },
                });
            } else if let Some(left) = room.checked_sub(path.len()) {
                room = left;
                asked.push(path.as_str());
            }
        }
        let patch = self
            .git
            .patch_of_tracked(start, &asked, MAX_FILE, MAX_PATCH + 1)?;
        let is_cut = patch.len() > MAX_PATCH;
        let mut room = MAX_PATCH.saturating_sub(patch.len());
        let mut patched = files_in(&patch);
        if is_cut {
            // It has only a part of its lines.
            patched.pop();
        }
        files.extend(patched);

        for path in &new {
            if files.len() >= MAX_FILES || room == 0 {
                break;
            }
            let Some(content) = content_of_new(self.git.worktree(), path) else {
                // It is gone already.
                total -= 1;
                continue;
            };
            if let Content::Lines { patch, .. } = &content {
                match room.checked_sub(patch.len()) {
                    Some(left) => room = left,
                    None => break,
                }
            }
            files.push(FileSoFar {
                path: path.clone(),
                change: Change::Added,
                content,
            });
        }
        files.sort_by(|one, other| one.path.cmp(&other.path));
        Ok(ChangesSoFar {
            files,
            total: total as u64,
        })
    }
}

/// How long nothing is computed after a computation that took `took`.
fn rest_after(took: Duration) -> Duration {
    INTERVAL.max(took * REST)
}

/// The files of a patch of Git.
fn files_in(whole: &[u8]) -> Vec<FileSoFar> {
    let mut files: Vec<FileSoFar> = Vec::new();
    let mut in_header = false;
    for line in whole.split_inclusive(|&byte| byte == b'\n') {
        if let Some(names) = line.strip_prefix(FILE_HEADER) {
            in_header = true;
            let name = name_in_header(names.trim_ascii_end());
            files.push(FileSoFar {
                path: String::from_utf8_lossy(name).into_owned(),
                change: Change::Modified,
                content: Content::Lines {
                    added: 0,
                    deleted: 0,
                    patch: Vec::new(),
                },
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        in_header &= !line.starts_with(b"@@");
        if in_header {
            if line.starts_with(b"new file mode ") {
                file.change = Change::Added;
            } else if line.starts_with(b"deleted file mode ") {
                file.change = Change::Deleted;
            } else if line.starts_with(b"Binary files ") {
                file.content = Content::Binary;
            }
        }
        let is_shown =
            !in_header || line.starts_with(b"old mode ") || line.starts_with(b"new mode ");
        if let Content::Lines {
            added,
            deleted,
            patch,
        } = &mut file.content
            && is_shown
        {
            patch.extend_from_slice(line);
            *added += u64::from(line.starts_with(b"+"));
            *deleted += u64::from(line.starts_with(b"-"));
        }
    }
    files
}

/// The lines of the file `path` in `worktree`, which Git does not know. `None` if it
/// is not there.
///
/// Nook reads it on its own, because Git would first need it in an index, and the agent
/// can delete it in between.
fn content_of_new(worktree: &Path, path: &str) -> Option<Content> {
    if path.ends_with('/') {
        return Some(Content::Repository);
    }
    let path = worktree.join(path);
    let read = || -> io::Result<Content> {
        if fs::symlink_metadata(&path)?.is_symlink() {
            return Ok(lines_of_new(fs::read_link(&path)?.as_os_str().as_bytes()));
        }
        // The agent can put something else in its place meanwhile.
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(&path)?;
        read_new(&file)
    };
    match read() {
        Ok(content) => Some(content),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            None
        }
        Err(_) => Some(Content::Unreadable),
    }
}

fn read_new(file: &File) -> io::Result<Content> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(Content::Unreadable);
    }
    if metadata.len() > MAX_FILE {
        let bytes = metadata.len();
        return Ok(Content::TooLarge { bytes });
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE).read_to_end(&mut bytes)?;
    if bytes.iter().take(BINARY_WITHIN).any(|&byte| byte == 0) {
        return Ok(Content::Binary);
    }
    Ok(lines_of_new(&bytes))
}

/// All of `bytes` as added lines, like Git shows a new file.
fn lines_of_new(bytes: &[u8]) -> Content {
    let mut patch = Vec::new();
    let mut added = 0;
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        patch.push(b'+');
        patch.extend_from_slice(line);
        added += 1;
    }
    if added > 0 {
        if !bytes.ends_with(b"\n") {
            patch.extend_from_slice(b"\n\\ No newline at end of file\n");
        }
        let header = format!("@@ -0,0 +1,{added} @@\n");
        patch.splice(0..0, header.into_bytes());
    }
    Content::Lines {
        added,
        deleted: 0,
        patch,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};
    use std::thread::sleep;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::{TempHome, TestRepo};

    use super::{
        Change, Changes, ChangesSoFar, Compared, Content, INTERVAL, MAX_FILE, MAX_PATCH, rest_after,
    };
    use crate::bases::Bases;
    use crate::config;
    use crate::event::WorktreePrepared;
    use crate::prepared::made::{self, LeftOut};
    use crate::task_git::TaskGit;

    fn repo(home: &TempHome) -> TestRepo {
        // Both characters mean something in the variable that names more objects.
        let repo = TestRepo::init(home.path().join("a: \"repo\""));
        repo.set_user();
        repo
    }

    fn open(home: &TempHome, repo: &TestRepo, bases: Bases, prepared: &[&str]) -> Changes {
        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_secs(1),
            copy: prepared.iter().map(PathBuf::from).collect(),
            shared: Vec::new(),
        };
        open_without(home, repo, bases, LeftOut::new(&config, None))
    }

    fn open_without(home: &TempHome, repo: &TestRepo, bases: Bases, left_out: LeftOut) -> Changes {
        let git = TaskGit::open(repo.path(), home.path().join("changes")).unwrap();
        let objects = home.path().join("changes: \"objects\"");
        Changes::open(git, repo.head(), bases, left_out, objects).unwrap()
    }

    /// The changes as they are now, without waiting for the next computation.
    fn now(changes: &mut Changes) -> ChangesSoFar {
        changes.rests_until = None;
        changes.since(None).unwrap().1.unwrap()
    }

    /// One line for each file: what happened to it, its path, and its content.
    fn lines(found: &ChangesSoFar) -> Vec<String> {
        let files = found.files.iter().map(|file| {
            let content = match &file.content {
                Content::Lines {
                    added,
                    deleted,
                    patch,
                } => format!("+{added} -{deleted} {:?}", String::from_utf8_lossy(patch)),
                other => format!("{other:?}"),
            };
            format!("{:?} {} {content}", file.change, file.path)
        });
        files.collect()
    }

    /// The path of every file below `dir`, with its content.
    fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                all.extend(contents(&path));
            } else {
                all.push((path.clone(), fs::read(&path).unwrap()));
            }
        }
        all.sort();
        all
    }

    #[test]
    fn each_kind_of_change_since_the_start_is_found_and_the_repository_is_not_touched() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write(".gitignore", "ignored\n");
        for path in [
            "edited",
            "deleted",
            "becomes-link",
            "runs",
            "staged",
            "same",
        ] {
            repo.write(path, "one\ntwo\n");
        }
        repo.write("q\"uote", "one\n");
        repo.write("old-big", "x".repeat(2 * 1024 * 1024));
        repo.commit("base");
        // What an agent before this one left is there at the start.
        repo.write("edited", "one\ntwo\nthree\n");
        repo.write("left", "left\n");
        repo.write("same-left", "left\n");
        let mut changes = open(&home, &repo, Bases::default(), &[]);
        assert_eq!(now(&mut changes), ChangesSoFar::default());

        repo.write("edited", "one\n2\nthree\n").write("left", "");
        for path in ["deleted", "becomes-link", "old-big"] {
            fs::remove_file(repo.path().join(path)).unwrap();
        }
        symlink("same", repo.path().join("becomes-link")).unwrap();
        let runs = repo.path().join("runs");
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o755)).unwrap();
        repo.write("q\"uote", "two\n").write("ignored", "x\n");
        repo.write("new/file", "a\nb").write("empty", "");
        repo.write("binary", "a\0b")
            .write("huge", "x".repeat(2 * 1024 * 1024));
        repo.write("limit", "x".repeat(usize::try_from(MAX_FILE).unwrap()));
        let _ = TestRepo::init(repo.path().join("nested"));
        symlink("nowhere", repo.path().join("link")).unwrap();
        repo.write("staged", "one\n");
        repo.git(&["add", "staged"]);
        let before = contents(&repo.path().join(".git"));

        let found = now(&mut changes);

        let mut shown = lines(&found);
        for line in &mut shown {
            line.truncate(100);
        }
        let limit = shown
            .iter()
            .position(|line| line.starts_with("Added limit +1 -0 "));
        shown.remove(limit.expect("a file of exactly the limit is shown"));
        assert_eq!(
            shown,
            [
                r#"Deleted becomes-link +0 -2 "@@ -1,2 +0,0 @@\n-one\n-two\n""#,
                r#"Added becomes-link +1 -0 "@@ -0,0 +1 @@\n+same\n\\ No newline at end of file\n""#,
                "Added binary Binary",
                r#"Deleted deleted +0 -2 "@@ -1,2 +0,0 @@\n-one\n-two\n""#,
                r#"Modified edited +1 -1 "@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n""#,
                r#"Added empty +0 -0 """#,
                "Added huge TooLarge { bytes: 2097152 }",
                r#"Modified left +0 -1 "@@ -1 +0,0 @@\n-left\n""#,
                r#"Added link +1 -0 "@@ -0,0 +1,1 @@\n+nowhere\n\\ No newline at end of file\n""#,
                "Added nested/ Repository",
                r#"Added new/file +2 -0 "@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n""#,
                "Deleted old-big Binary",
                r#"Modified q\"uote +1 -1 "@@ -1 +1 @@\n-one\n+two\n""#,
                r#"Modified runs +0 -0 "old mode 100644\nnew mode 100755\n""#,
                r#"Modified staged +0 -1 "@@ -1,2 +1 @@\n one\n-two\n""#,
            ]
        );
        assert_eq!(found.total, 15, "a file that became a link is one");
        assert_eq!(contents(&repo.path().join(".git")), before);

        // A commit changes nothing about it.
        fs::remove_dir_all(repo.path().join("nested")).unwrap();
        let before = now(&mut changes);
        repo.commit("all of it");
        let after = now(&mut changes);
        assert_eq!(after.total, before.total);
        let paths = |found: &ChangesSoFar| -> Vec<(String, Change)> {
            let files = found.files.iter();
            files.map(|file| (file.path.clone(), file.change)).collect()
        };
        assert_eq!(paths(&after), paths(&before));
        // What was undone is no change.
        repo.git(&["checkout", "-q", "HEAD^", "--", "deleted"]);
        assert_eq!(now(&mut changes).total, before.total - 1);
    }

    #[test]
    fn a_tracked_file_that_got_too_large_is_named_with_its_size() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("data", "small\n");
        repo.commit("base");
        let mut changes = open(&home, &repo, Bases::default(), &[]);

        repo.write("data", "x".repeat(3_000_000));

        let found = now(&mut changes);
        assert_eq!(lines(&found), ["Modified data TooLarge { bytes: 3000000 }"]);
        assert_eq!(found.total, 1);
    }

    #[test]
    fn what_nook_put_in_the_worktree_is_a_change_only_if_the_branch_has_it() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("tracked.env", "one\n");
        repo.commit("base");
        repo.write("copied.env", "secret\n");
        let mut changes = open(
            &home,
            &repo,
            Bases::default(),
            &["copied.env", "tracked.env"],
        );
        assert_eq!(now(&mut changes).total, 0);

        repo.write("copied.env", "more\n")
            .write("tracked.env", "two\n");

        let found = now(&mut changes);
        assert_eq!(found.total, 1);
        assert_eq!(found.files[0].path, "tracked.env");
    }

    #[test]
    fn what_the_setup_made_is_a_change_once_somebody_changes_it() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("code", "x\n").commit("base");
        repo.write("made/edited", "one\n").write("made/same", "x\n");
        let recorded = WorktreePrepared {
            made: Some(made::find(repo.path(), &HashSet::new()).unwrap()),
            ..WorktreePrepared::default()
        };
        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_secs(1),
            copy: Vec::new(),
            shared: Vec::new(),
        };
        let left_out = LeftOut::new(&config, Some(&recorded));
        let mut changes = open_without(&home, &repo, Bases::default(), left_out);
        assert_eq!(now(&mut changes).total, 0);
        assert_eq!(changes.compare("main").unwrap(), Compared::Untouched);

        repo.write("made/edited", "two\n");

        let found = now(&mut changes);
        assert_eq!(
            lines(&found),
            [r#"Added made/edited +1 -0 "@@ -0,0 +1,1 @@\n+two\n""#]
        );
        assert_eq!(changes.compare("main").unwrap(), Compared::Changed);
    }

    #[test]
    fn of_too_many_changes_only_the_number_is_complete() {
        let home = TempHome::new();
        let repo = repo(&home);
        for number in 0..4 {
            repo.write(format!("tracked-{number}"), "");
        }
        repo.commit("base");
        let mut changes = open(&home, &repo, Bases::default(), &[]);

        for number in 0..700 {
            repo.write(format!("new-{number:03}"), "x\n");
        }
        let found = now(&mut changes);
        assert_eq!((found.files.len(), found.total), (500, 700));

        // Each is short enough, but not all of them together.
        for number in 0..4 {
            repo.write(format!("tracked-{number}"), "long line\n".repeat(70_000));
        }
        let found = now(&mut changes);
        assert_eq!((found.files.len(), found.total), (2, 704));
        for file in &found.files {
            let Content::Lines { added, patch, .. } = &file.content else {
                panic!("{:?}", file.path);
            };
            assert_eq!(*added, 70_000);
            assert!(patch.len() < MAX_PATCH);
        }
    }

    #[test]
    fn after_a_merge_of_the_base_branch_the_changes_of_others_do_not_count() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n");
        repo.commit("base");
        repo.git(&["switch", "-q", "-c", "other"]);
        repo.write("theirs", "theirs\n");
        let theirs = repo.commit("by others");
        repo.git(&["switch", "-q", "main"]);
        let mut bases = Bases::default();
        bases.add(Some(theirs));
        let mut changes = open(&home, &repo, bases, &[]);

        repo.write("mine", "mine\n");
        repo.commit("mine");
        repo.git(&["merge", "-q", "--no-edit", "other"]);

        let found = now(&mut changes);
        assert_eq!(found.total, 1);
        assert_eq!(found.files[0].path, "mine");
    }

    #[test]
    fn many_questions_are_one_computation_and_what_is_known_is_left_out() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n");
        repo.commit("base");
        let mut changes = open(&home, &repo, Bases::default(), &[]);

        let (first, found) = changes.since(None).unwrap();
        assert_eq!((first, found), (1, Some(ChangesSoFar::default())));
        repo.write("file", "two\n");
        for _ in 0..50 {
            assert_eq!(changes.since(Some(1)).unwrap(), (1, None));
        }

        changes.rests_until = None;
        let (second, found) = changes.since(Some(1)).unwrap();
        assert_eq!((second, found.unwrap().total), (2, 1));
        changes.rests_until = None;
        assert_eq!(changes.since(Some(2)).unwrap(), (3, None));
        // Another client may know less.
        assert_eq!(changes.since(Some(1)).unwrap().1.unwrap().total, 1);
        assert_eq!(changes.since(None).unwrap().1.unwrap().total, 1);
    }

    /// With these settings, Git takes a file with the size and the time from before for
    /// unchanged.
    #[test]
    fn an_edit_is_found_whatever_the_time_of_the_file_says() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.git(&["config", "core.trustctime", "false"]);
        repo.git(&["config", "core.checkStat", "minimal"]);
        let write = |text| {
            repo.write("file", text);
            let file = fs::File::options()
                .write(true)
                .open(repo.path().join("file"))
                .unwrap();
            file.set_modified(UNIX_EPOCH).unwrap();
        };
        write("one\n");
        repo.commit("base");
        let mut changes = open(&home, &repo, Bases::default(), &[]);
        assert_eq!(now(&mut changes).total, 0);

        // Git compares whole seconds.
        sleep(Duration::from_secs(1));
        write("two\n");

        assert_eq!(now(&mut changes).total, 1);
    }

    #[test]
    fn a_slow_computation_is_followed_by_a_longer_rest() {
        assert_eq!(rest_after(Duration::ZERO), INTERVAL);
        assert_eq!(rest_after(Duration::from_secs(3)), Duration::from_secs(12));
    }

    #[test]
    fn it_is_untouched_until_a_file_or_the_commit_is_another_one() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write(".gitignore", "ignored\n").write("file", "one\n");
        repo.commit("base");
        // What the run before left is there at the start.
        repo.write("file", "two\n").write("left", "left\n");
        repo.write("copied.env", "secret\n");
        let changes = open(&home, &repo, Bases::default(), &["copied.env"]);
        let is_untouched = || match changes.compare("main").unwrap() {
            Compared::Untouched => true,
            Compared::Changed => false,
            Compared::Unknown => panic!("the files were kept"),
        };
        assert!(is_untouched());

        repo.write("ignored", "x\n").write("copied.env", "more\n");
        assert!(is_untouched());
        repo.write("new", "x\n");
        assert!(!is_untouched());
        repo.delete("new");
        assert!(is_untouched());
        for path in ["file", "left"] {
            let before = fs::read(repo.path().join(path)).unwrap();
            repo.write(path, "edited\n");
            assert!(!is_untouched(), "{path}");
            repo.write(path, before);
            assert!(is_untouched(), "{path}");
        }

        repo.git(&["switch", "-q", "-c", "other"]);
        let elsewhere = changes.compare("main");
        assert_eq!(
            elsewhere.unwrap_err().to_string(),
            "the worktree is on refs/heads/other, not on the task's branch \"main\""
        );
        repo.git(&["switch", "-q", "main"]);
        repo.git(&["commit", "-q", "--allow-empty", "-m", "no files"]);
        assert!(!is_untouched());
    }

    #[test]
    fn with_a_submodule_it_is_never_known_to_be_untouched() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n");
        let nested = TestRepo::init(repo.path().join("nested"));
        nested.set_user();
        nested.write("file", "one\n").commit("nested");
        repo.commit("base");

        let changes = open(&home, &repo, Bases::default(), &[]);

        assert_eq!(changes.compare("main").unwrap(), Compared::Unknown);
        repo.write("new", "x\n");
        assert_eq!(changes.compare("main").unwrap(), Compared::Changed);
    }

    #[test]
    fn what_differs_from_the_commit_is_no_change_if_the_files_could_not_be_kept() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n").commit("base");
        // In place of the directory for them.
        fs::write(home.path().join("changes: \"objects\""), "").unwrap();
        let changes = open(&home, &repo, Bases::default(), &[]);
        assert_eq!(changes.compare("main").unwrap(), Compared::Untouched);
        repo.write("file", "two\n");
        assert_eq!(changes.compare("main").unwrap(), Compared::Unknown);
    }

    #[test]
    fn a_failure_is_told_until_it_is_over() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n");
        repo.commit("base");
        let mut changes = open(&home, &repo, Bases::default(), &[]);
        now(&mut changes);

        // Git finds no repository without this file.
        let head = repo.path().join(".git/HEAD");
        let away = head.with_extension("away");
        fs::rename(&head, &away).unwrap();
        changes.rests_until = None;
        for _ in 0..2 {
            let failure = changes.since(Some(1));
            let message = failure.unwrap_err().to_string();
            assert!(
                message.starts_with("could not read the changes: git "),
                "{message}"
            );
        }

        fs::rename(&away, &head).unwrap();
        changes.rests_until = None;
        let (_, found) = changes.since(Some(1)).unwrap();
        assert_eq!(found, Some(ChangesSoFar::default()));
    }

    #[test]
    fn the_files_from_the_start_are_deleted_at_the_end() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("file", "one\n");
        repo.commit("base");
        let count = || fs::read_dir(home.path()).unwrap().count();
        let before = count();

        let mut changes = open(&home, &repo, Bases::default(), &[]);
        now(&mut changes);
        assert_eq!(count(), before + 2);
        drop(changes);

        assert_eq!(count(), before);
    }
}
