//! Moving the branch of a worktree together with the index of the worktree itself.
//!
//! Git moves the branch and the files with an index of Nook. If a daemon ends right after that, or
//! the disk is full, the worktree itself still has the index from before. Git then shows what is
//! new as staged to be taken back, and an ordinary commit does take it back.
//!
//! So a note in the Git directory of the worktree says that its index may be old, from before the
//! branch moves until the index is there too. Whoever opens the worktree brings the index up to
//! date first, or fails. Nothing else has to know that the branch moved.
//!
//! If Git is stopped before the branch moves, files of the new commit can be there already, and the
//! next run would take them for the work of the task. A second note says that until they are [put
//! back](TaskGit::put_back). That can run a filter, so not everybody who opens the worktree does it,
//! but each run does before anything else.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;

use super::sparse::staged::Expected;
use super::{TaskGit, file_error, read_if_exists, remove};
use crate::Error;
use crate::bases::has_commit;
use crate::commit::ALL_SUBMODULES;
use crate::error::describe;
use crate::prepared::made::LeftOut;

/// The note, in the Git directory of the worktree. It has the commit that the index is from, and the
/// one that the branch moves to.
const NOTE: &str = "nook-index-is-from";

/// The note that files of the second commit in it can be there, although the first one is checked
/// out. It is beside the other one.
const HALF: &str = "nook-files-are-from";

/// Lets a diff name only the files that are gone.
const GONE: &str = "--diff-filter=D";

impl TaskGit {
    /// Moves the branch that is checked out, the files, and the index of the worktree itself to
    /// `commit`, which was made on top of the branch. A submodule keeps the commit that is checked
    /// out in it.
    ///
    /// # Errors
    ///
    /// Fails also if only the index could not be moved. The worktree cannot be opened then until
    /// it can.
    pub(crate) fn move_to(&self, commit: &str) -> Result<(), Error> {
        self.move_with(&[], commit)
    }

    /// The same, but fails if an ignored file is where `commit` has one. Git overwrites it
    /// otherwise.
    pub(crate) fn move_beside_ignored(&self, commit: &str) -> Result<(), Error> {
        self.move_with(&["--no-overwrite-ignore"], commit)
    }

    fn move_with(&self, options: &[&str], commit: &str) -> Result<(), Error> {
        self.read_to_replace(&Expected::default())?;
        // Otherwise git takes every file for changed, because it does not know their times.
        self.git(["update-index", "-q", "--refresh"]).succeeds()?;
        // If this fails, the branch must not move.
        self.write_note(NOTE, commit)?;
        self.write_note(HALF, commit)?;
        let merge = ["merge", "--quiet", "--ff-only", "--no-verify-signatures"];
        self.git(merge).args(options).args([commit]).run()?;
        remove(&self.note(HALF))?;
        self.publish_index().map_err(|error| is_old(&error))?;
        remove(&self.note(NOTE))
    }

    /// Whether files can be there of a move that ended in the middle.
    pub(crate) fn is_half_moved(&self) -> Result<bool, Error> {
        read_if_exists(&self.note(HALF)).map(|note| note.is_some())
    }

    /// Puts the files back to the commit that is checked out if a move from it [ended in the
    /// middle](Self::is_half_moved). The Git that moved it must have ended.
    ///
    /// # Errors
    ///
    /// Fails and changes nothing if a file differs from both commits, because that is somebody's
    /// work, or Git had only written a part of it. A file that the move writes and that is gone is
    /// neither: its text is in the commit. The note stays, so this can be tried again.
    pub(crate) fn put_back(&self, left_out: &LeftOut) -> Result<(), Error> {
        let note = self.note(HALF);
        let Some(content) = read_if_exists(&note)? else {
            return Ok(());
        };
        // Git had not begun if the note is not whole. If another commit is checked out, the move came
        // to its end, or somebody has decided which files are right.
        if let Some((commit, merged)) = noted(&content)
            && self.head()? == commit
        {
            self.put_back_from(commit, merged, left_out)?;
        }
        remove(&note)
    }

    fn put_back_from(&self, commit: &str, merged: &str, left_out: &LeftOut) -> Result<(), Error> {
        self.unlock()?;
        self.read(commit)?;
        self.add_changes(left_out)?;
        let differing = |from: &str, which: &[&str]| -> Result<BTreeSet<String>, Error> {
            let differs = [
                "diff-index",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
            ];
            let differs = self.git(differs).args(which);
            let differs = differs.args([ALL_SUBMODULES, from, "--"]);
            Ok(differs.entries()?.into_iter().collect())
        };
        if differing(commit, &[])?.is_empty() {
            return Ok(());
        }
        let not_known = || {
            let differs = self.ensure_matches(commit, left_out).err();
            let differs = differs.map_or_else(String::new, |error| describe(&error));
            Err(Error::other(format!(
                "Git was stopped while it wrote the files of a merge, and Nook cannot tell whether \
                 somebody has changed one of them since: {differs}\nundo or commit that, and then \
                 let the task run again"
            )))
        };
        // Git removes a merge that no branch has, some time after it was made.
        if !has_commit(&self.common_dir, merged)? {
            return not_known();
        }
        // Git writes nothing at all if an ignored file is in the way, so it wrote these too.
        self.add_ignored(commit, merged)?;
        let (from_commit, from_merged) = (differing(commit, &[])?, differing(merged, &[])?);
        // Git deletes a file before it writes the new one, and a filter can take long in between.
        let (gone, moves) = (
            differing(merged, &[GONE])?,
            self.moves(commit, merged, &[])?,
        );
        let mut in_neither = from_commit.intersection(&from_merged);
        if !in_neither.all(|path| gone.contains(path) && moves.contains(path)) {
            return not_known();
        }
        let now = self.git(["write-tree"]).text()?;
        self.git(["read-tree", "-m", "-u", now.trim(), commit])
            .run()
    }

    /// The files that a move from `commit` to `merged` writes or deletes, or `which` of them.
    fn moves(&self, commit: &str, merged: &str, which: &[&str]) -> Result<BTreeSet<String>, Error> {
        let files = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        let files = self.git(files).args(which).args([commit, merged]);
        Ok(files.entries()?.into_iter().collect())
    }

    /// Stages the ignored files that `merged` has and `commit` does not.
    fn add_ignored(&self, commit: &str, merged: &str) -> Result<(), Error> {
        let new = self.moves(commit, merged, &["--diff-filter=A"])?;
        let ignored = ["ls-files", "--others", "--ignored", "--exclude-standard"];
        let mut ignored = self.git(ignored).args(["-z"]).entries()?;
        ignored.retain(|path| new.contains(path));
        if ignored.is_empty() {
            return Ok(());
        }
        let add = ["--literal-pathspecs", "add", "--force", "--"];
        self.git(add).args(ignored).run()
    }

    /// Brings the index of the worktree itself up to date if the branch moved without it. What
    /// somebody has staged since stays.
    ///
    /// # Errors
    ///
    /// Fails if that is not possible, also because somebody staged a change of a file that is
    /// different now. The index is as before then.
    pub(crate) fn finish_move(&self) -> Result<(), Error> {
        let note = self.note(NOTE);
        let Some(content) = read_if_exists(&note)? else {
            return Ok(());
        };
        // The branch did not move yet if the note is not whole. It did not either if Git refused to
        // move it, also if somebody has made a commit since.
        if let Some((old, new)) = noted(&content)
            && self.head_contains(new)?
        {
            self.bring_index_from(old).map_err(|error| is_old(&error))?;
        }
        remove(&note)
    }

    /// Whether [`finish_move`](Self::finish_move) would change the index of the worktree itself.
    pub(crate) fn has_old_index(&self) -> Result<bool, Error> {
        let content = read_if_exists(&self.note(NOTE))?;
        content
            .as_deref()
            .and_then(noted)
            .map_or(Ok(false), |(_, new)| self.head_contains(new))
    }

    fn note(&self, name: &str) -> PathBuf {
        self.git_dir.join(name)
    }

    fn head_contains(&self, commit: &str) -> Result<bool, Error> {
        // Git removes a merge that no branch has, some time after it refused the move.
        if !has_commit(&self.common_dir, commit)? {
            return Ok(false);
        }
        self.git(["merge-base", "--is-ancestor", commit, "HEAD"])
            .succeeds()
    }

    /// Writes the note `name` before the branch moves to `new`.
    fn write_note(&self, name: &str, new: &str) -> Result<(), Error> {
        let (note, head) = (self.note(name), self.head()?);
        // Made anew, so that a link in its place is not followed.
        remove(&note)?;
        let file = OpenOptions::new().write(true).create_new(true).open(&note);
        let written = file.and_then(|mut file| {
            file.write_all(format!("{head} {new}\n").as_bytes())?;
            // Otherwise the branch could have moved after a power failure, and no note says so.
            file.sync_all()?;
            File::open(&self.git_dir)?.sync_all()
        });
        written.map_err(|error| file_error(&note, &error))
    }

    /// Changes each file in the index of the worktree itself that is as in the commit `old` to what
    /// `HEAD` has.
    fn bring_index_from(&self, old: &str) -> Result<(), Error> {
        let copy = self.index.with_extension("own");
        let moved = self.copy_own(&copy).and_then(|is_there| {
            if !is_there {
                return Ok(());
            }
            let merge = ["read-tree", "-m", "-i", old, "HEAD"];
            self.git_in(&self.worktree, &copy, merge).run()?;
            self.mark_left_out(&copy)?;
            self.publish(&copy)
        });
        remove(&copy)?;
        moved
    }
}

/// The two commits that the `content` of a note names, if it is whole.
fn noted(content: &[u8]) -> Option<(&str, &str)> {
    let commits = str::from_utf8(content).ok()?.strip_suffix('\n')?;
    // An agent can write one too, and Git must not take it for an option.
    let is_commit = |it: &str| !it.is_empty() && it.chars().all(|it| it.is_ascii_hexdigit());
    let (old, new) = commits.split_once(' ')?;
    (is_commit(old) && is_commit(new)).then_some((old, new))
}

fn is_old(why: &Error) -> Error {
    Error::other(format!(
        "a commit in the worktree would take back what Nook has merged into its branch, because \
         its index is still from before that, and Nook could not bring it up to date: {}; git \
         reset does that, but gives up what is staged",
        describe(why)
    ))
}

#[cfg(test)]
mod tests;
