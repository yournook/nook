//! The private copy of the repository in which the lead of a project works.
//!
//! The lead reads the files of one commit there, those that a new task would start with. It is
//! told to change nothing, but nothing keeps it from that for sure. So Nook looks at the copy
//! whenever the lead could have written to it, and [settles](PrivateCopy::settle) it: what the
//! lead changed is kept elsewhere and shown, and the copy is as before.
//!
//! These rules hold in every state, also after a crash:
//!
//! - **Nothing that the lead may have written is deleted.** Before Nook puts files into the copy,
//!   it moves everything that is in there into a [`Change`]. It deletes that only if each file is
//!   as in a commit that Nook itself was checking out.
//! - **Nothing below the copy is moved or deleted by its path**, but only what is directly in it.
//!   A directory further down can be a link to work of the person.
//! - **The [record](Record) says what Nook is about to do before it does it.** Each step can be
//!   done again, so the next daemon goes on with the one that it finds.
//! - **Nook's Git runs no program that the lead can name.** It has a [Git directory of its
//!   own](git), and the one of the lead is only compared. What is kept of a change has no repository
//!   that Git [finds](hidden), so that nobody else starts such a program there either.
//!
//! | The record says | What is in the copy | The next step |
//! |---|---|---|
//! | nothing | nothing, or something of which nobody knows what it is | keep what is there, and make it |
//! | `at` | a commit, and what the lead changed | look, and keep what changed |
//! | `moving` | what is not moved yet | move the rest |
//! | `making` | parts of one or two commits, and what the lead wrote meanwhile | move it all out, and delete it if nothing is from the lead |
//!
//! What a job of the lead writes in the moment between the look and an update is only as safe as
//! Git makes it: Git replaces no file that it does not know, except for ignored ones.
//!
//! Everything here blocks, and only one caller at a time may work on the copy of a project.

mod dirs;
mod git;
mod hidden;
mod kept;
mod look;

use std::path::{Path, PathBuf};

use rustix::fs::{CWD, Mode, openat, renameat};
use rustix::io::Errno;

use self::git::{CopyGit, Source};
pub(crate) use self::kept::Change;
use self::kept::FILES;
use super::record::{Found, Record, State};
use crate::delete::{NO_LINK, remove_all};
use crate::environment::Environment;
use crate::error::describe;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::task_git::file_error;
use crate::worktree::is_gone;
use crate::{Error, private};

/// The private copy of the lead of `project`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PrivateCopy<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) project: &'a ProjectName,
    /// What Git gets to see for the copy.
    pub(crate) environment: &'a Environment,
}

/// What became of the copy.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The commit whose files the copy has now. `None` if there is no copy.
    pub(crate) commit: Option<String>,
    /// What the lead had changed, which is not in the copy anymore.
    pub(crate) caught: Vec<Change>,
    /// What else a person has to know, each a sentence.
    pub(crate) said: Vec<String>,
    /// Why the copy does not have the commit that it was to get, a sentence.
    pub(crate) behind: Option<String>,
    /// Whether somebody had deleted the directory of the copy. The one that is there now is another
    /// one, so a program that worked in it cannot go on.
    pub(crate) was_deleted: bool,
}

/// What [`PrivateCopy::clear`] leaves of the copy.
enum Cleared {
    /// It has the files of this commit and nothing else.
    Clean(String),
    /// It is empty. It had this commit or was about to get it, if one is known.
    Empty(Option<String>),
}

impl PrivateCopy<'_> {
    /// Finishes what an earlier call began, takes what the lead has changed out of the copy, and
    /// brings the copy to the commit `to` of the repository with the path `repo`. Without `to`, the
    /// copy keeps its commit, and if there is none yet, nothing happens. `conversation` gets the
    /// changes.
    ///
    /// If the copy cannot get the commit `to` but can keep the one that it had, this succeeds and
    /// says so.
    ///
    /// # Errors
    ///
    /// Fails if the lead must not go on in the copy: a change could not be kept, the copy could not
    /// be made again, or a link is in the place of a directory of Nook. Then what is there stays,
    /// and the next call goes on with it. If only the commit is gone from the repository, a call
    /// with another one can succeed. What was kept by then is in [`changes`](Self::changes).
    pub(crate) fn settle(
        &self,
        record: &mut Record,
        conversation: u32,
        repo: &Path,
        to: Option<&str>,
    ) -> Result<Settled, Error> {
        let mut settled = Settled::default();
        if record.copy.is_none() && to.is_none() {
            return Ok(settled);
        }
        let git = self.git()?;
        let cleared = self.clear(&git, record, conversation, &mut settled)?;
        if let (Cleared::Clean(commit), None) = (&cleared, to) {
            settled.commit = Some(commit.clone());
            return Ok(settled);
        }
        // Not before the changes are kept, which has to work without the repository.
        let source = Source::of(repo)?;
        let was = match cleared {
            Cleared::Clean(commit) => {
                let connected = if git.is_for(&source)? {
                    Ok(())
                } else {
                    self.reconnect(&git, record, &source, &commit)
                };
                let Some(to) = to.filter(|to| *to != commit) else {
                    connected?;
                    settled.commit = Some(commit);
                    return Ok(settled);
                };
                let tree = match git.tree_of(to) {
                    Ok(tree) => tree,
                    Err(error) => {
                        // The repository can have forgotten the old commit, if it has the new one.
                        connected?;
                        settled.behind = Some(stays(&commit, to, &error));
                        settled.commit = Some(commit);
                        return Ok(settled);
                    }
                };
                let Err(error) = self.update(&git, record, &source, (&commit, to), &tree) else {
                    settled.commit = Some(to.to_owned());
                    return Ok(settled);
                };
                let error = describe(&error);
                tracing::info!(project = %self.project, error, "making the copy of the lead again");
                self.clear(&git, record, conversation, &mut settled)?;
                Some(commit)
            }
            Cleared::Empty(was) => was,
        };
        let was = was.filter(|was| Some(&**was) != to);
        let mut failed: Option<(String, Error)> = None;
        for commit in to.map(str::to_owned).into_iter().chain(was) {
            match self.make(&git, record, &source, &commit) {
                Ok(()) => {
                    settled.behind = failed.map(|(to, error)| stays(&commit, &to, &error));
                    settled.commit = Some(commit);
                    return Ok(settled);
                }
                Err(error) => {
                    self.clear(&git, record, conversation, &mut settled)?;
                    failed.get_or_insert((commit, error));
                }
            }
        }
        match failed {
            Some((_, error)) => Err(error),
            None => Ok(settled),
        }
    }

    /// Takes what the lead has changed out of the copy, once no program of it runs. Unless there is
    /// nothing, the copy is empty then, and the next [`settle`](Self::settle) makes it again. This
    /// needs no repository, because that can be gone.
    ///
    /// # Errors
    ///
    /// Fails if a change could not be kept. The next call goes on with it.
    pub(crate) fn take_out(&self, record: &mut Record, conversation: u32) -> Result<(), Error> {
        if record.copy.is_some() {
            let git = self.git()?;
            // If the copy is gone, whoever makes it again says so.
            self.clear(&git, record, conversation, &mut Settled::default())?;
        }
        Ok(())
    }

    /// Deletes the copy, after it has taken out what the lead has changed, and returns that. The
    /// conversations stay. No program of the lead may run. It needs no repository, because that can
    /// be gone.
    ///
    /// # Errors
    ///
    /// Fails if a change could not be kept, or if something could not be deleted. The next call
    /// goes on with it.
    pub(crate) fn remove(
        &self,
        record: &mut Record,
        conversation: u32,
    ) -> Result<Vec<Change>, Error> {
        if is_gone(&self.nook.lead(self.project)).map_err(Error::other)? {
            return Ok(Vec::new());
        }
        let git = self.git()?;
        let mut settled = Settled::default();
        if let Cleared::Clean(to) = self.clear(&git, record, conversation, &mut settled)? {
            // Else the next look would take what is deleted by then for a change.
            self.note(record, Some(State::Making { to, from: None }))?;
        }
        // The Git directory comes last, because it tells what is Nook's in the rest.
        for dir in [&self.copy(), &git.scratch, &git.dir] {
            remove_all(dir).map_err(|error| file_error(dir, &error))?;
        }
        self.note(record, None)?;
        Ok(settled.caught)
    }

    /// What the lead has changed in this conversation, the first change first.
    ///
    /// # Errors
    ///
    /// Fails if nobody can tell.
    pub(crate) fn changes(&self, conversation: u32) -> Result<Vec<Change>, Error> {
        kept::all(&self.nook.lead_changes(self.project, conversation))
    }

    /// The numbers of the conversations of which something is kept, sorted.
    ///
    /// # Errors
    ///
    /// Fails if nobody can tell.
    pub(crate) fn conversations(&self) -> Result<Vec<u32>, Error> {
        kept::numbers(&self.nook.lead_conversations(self.project))
    }

    /// The number after that of the last conversation of which something is kept.
    pub(crate) fn next_conversation(&self) -> Result<u32, Error> {
        kept::next_number(&self.nook.lead_conversations(self.project))
    }

    fn copy(&self) -> PathBuf {
        self.nook.lead_copy(self.project)
    }

    /// Git for the copy. Fails if its directory is a link, because it would then change the
    /// repository at the other end.
    fn git(&self) -> Result<CopyGit<'_>, Error> {
        let git = CopyGit {
            dir: self.nook.lead_git(self.project),
            scratch: self.nook.lead_scratch(self.project),
            environment: self.environment,
        };
        dirs::open(&git.dir)?;
        git.renew_scratch()?;
        Ok(git)
    }

    fn note(&self, record: &mut Record, copy: Option<State>) -> Result<(), Error> {
        record.note(&self.nook.lead_record(self.project), copy)
    }

    /// Finishes what an earlier call began, and moves everything out of the copy unless it is as in
    /// the commit that it has.
    fn clear(
        &self,
        git: &CopyGit<'_>,
        record: &mut Record,
        conversation: u32,
        settled: &mut Settled,
    ) -> Result<Cleared, Error> {
        let path = self.copy();
        let copy = dirs::open(&path)?;
        let is_empty = match &copy {
            Some(copy) => dirs::is_empty(copy).map_err(|error| file_error(&path, &error.into()))?,
            None => true,
        };
        let (found, to) = match record.copy.clone() {
            Some(State::Moving { .. }) => return self.move_out(git, record, settled),
            None if is_empty => return Ok(Cleared::Empty(None)),
            Some(State::Making { to, .. }) if is_empty => return Ok(Cleared::Empty(Some(to))),
            Some(State::At { commit, .. }) if is_empty => {
                let said = "The copy that the lead reads was gone, so Nook made it again.";
                settled.said.push(said.to_owned());
                settled.was_deleted = copy.is_none();
                return Ok(Cleared::Empty(Some(commit)));
            }
            None => {
                let why = "Nook has no record of what it put there";
                (Found::NotCompared(why.to_owned()), None)
            }
            Some(State::Making { to, from }) => {
                let commits = [to.clone()].into_iter().chain(from).collect();
                (Found::Unfinished { commits }, Some(to))
            }
            Some(State::At { commit, same_file }) => {
                let found = match look::changed(git, &path, &commit, &same_file) {
                    Ok(paths) if paths.is_empty() => return Ok(Cleared::Clean(commit)),
                    Ok(paths) => Found::Paths(paths),
                    Err(error) => Found::NotCompared(describe(&error)),
                };
                (found, Some(commit))
            }
        };
        let changes = self.nook.lead_changes(self.project, conversation);
        let change = kept::next_number(&changes)?;
        let moving = State::Moving {
            conversation,
            change,
            found,
            to,
        };
        self.note(record, Some(moving))?;
        self.move_out(git, record, settled)
    }

    /// Moves everything out of the copy, as the record says.
    fn move_out(
        &self,
        git: &CopyGit<'_>,
        record: &mut Record,
        settled: &mut Settled,
    ) -> Result<Cleared, Error> {
        let Some(State::Moving {
            conversation,
            change: number,
            found,
            to,
        }) = record.copy.clone()
        else {
            unreachable!("the caller has seen or written it");
        };
        let changes = self.nook.lead_changes(self.project, conversation);
        let dir = changes.join(number.to_string());
        let files = dir.join(FILES);
        let opened = dirs::open_below(&self.nook.lead(self.project), &files)?;
        let copy = self.copy();
        if let Some(from) = dirs::open(&copy)? {
            dirs::move_all(&from, &opened).map_err(|(name, error)| {
                let what = format!(
                    "what the lead changed could not be kept: could not move {} to {}",
                    copy.join(name.to_string_lossy().as_ref()).display(),
                    files.display()
                );
                Error::failed(what, error)
            })?;
        }
        let found = match found {
            Found::Unfinished { commits } => {
                let found = match look::foreign(git, &files, &commits) {
                    Ok(paths) => Found::Paths(paths),
                    Err(error) => Found::NotCompared(describe(&error)),
                };
                // Nobody can compare the files anymore once a repository in them has another name.
                // If there is only what is Nook's, the next call compares again, because a job of
                // the lead can write until then.
                if found != Found::Paths(Vec::new()) {
                    let moving = State::Moving {
                        conversation,
                        change: number,
                        found: found.clone(),
                        to: to.clone(),
                    };
                    self.note(record, Some(moving))?;
                }
                found
            }
            found => found,
        };
        let (paths, not_compared) = match found {
            Found::Paths(paths) => (paths, None),
            Found::NotCompared(why) => (Vec::new(), Some(why)),
            Found::Unfinished { .. } => unreachable!("it was compared"),
        };
        if paths.is_empty() && not_compared.is_none() {
            remove_all(&dir).map_err(|error| file_error(&dir, &error))?;
        } else {
            let change = Change {
                number,
                paths,
                not_compared,
                repositories: hidden::hide(&files)?,
                files,
            };
            change.write(&dir)?;
            settled.caught.push(change);
        }
        let next = to.clone().map(|to| State::Making { to, from: None });
        self.note(record, next)?;
        Ok(Cleared::Empty(to))
    }

    /// Makes the copy, which is empty, with the files of `commit`.
    fn make(
        &self,
        git: &CopyGit<'_>,
        record: &mut Record,
        source: &Source,
        commit: &str,
    ) -> Result<(), Error> {
        let making = State::Making {
            to: commit.to_owned(),
            from: None,
        };
        self.note(record, Some(making))?;
        let path = self.copy();
        private::create_dir(&path).map_err(|error| file_error(&path, &error))?;
        // An attempt that failed can have left a Git directory there, with the index of its commit.
        git.renew_scratch()?;
        git.renew(source, commit)?;
        git.check_out(&path, &git.tree_of(commit)?)?;
        let of_lead = git.make_dir(source, commit)?;
        git.make_index_for_lead(&of_lead.join("index"), commit)?;
        let copy = dirs::existing(&path)?;
        renameat(CWD, &of_lead, &copy, look::GIT_OF_LEAD)
            .map_err(|error| file_error(&path.join(look::GIT_OF_LEAD), &error.into()))?;
        self.arrive(git, record, commit)
    }

    /// Brings the copy, which is clean, from one commit to the other one, whose
    /// [tree](CopyGit::tree_of) is `tree`. Only what differs between them is written.
    fn update(
        &self,
        git: &CopyGit<'_>,
        record: &mut Record,
        source: &Source,
        (from, to): (&str, &str),
        tree: &str,
    ) -> Result<(), Error> {
        let making = State::Making {
            to: to.to_owned(),
            from: Some(from.to_owned()),
        };
        self.note(record, Some(making))?;
        git.check_out(&self.copy(), tree)?;
        self.point(git, source, to)?;
        self.arrive(git, record, to)
    }

    /// Lets the copy, which is clean and has `commit`, borrow from `source` as it is now. The
    /// repository can have moved, or can know more of its history.
    fn reconnect(
        &self,
        git: &CopyGit<'_>,
        record: &mut Record,
        source: &Source,
        commit: &str,
    ) -> Result<(), Error> {
        let making = State::Making {
            to: commit.to_owned(),
            from: None,
        };
        self.note(record, Some(making))?;
        self.point(git, source, commit)?;
        self.arrive(git, record, commit)
    }

    /// Lets both Git directories have `commit`, which is that of the index of Nook. Nothing else of
    /// the lead's is replaced.
    fn point(&self, git: &CopyGit<'_>, source: &Source, commit: &str) -> Result<(), Error> {
        git.point(&dirs::existing(&git.dir)?, source, commit)?;
        let index = git.scratch.join("index-of-lead");
        git.make_index_for_lead(&index, commit)?;
        let failed = |error: Errno| file_error(&self.copy().join(look::GIT_OF_LEAD), &error.into());
        let copy = dirs::existing(&self.copy())?;
        let of_lead = openat(&copy, look::GIT_OF_LEAD, NO_LINK, Mode::empty()).map_err(failed)?;
        git.point(&of_lead, source, commit)?;
        renameat(CWD, &index, &of_lead, "index").map_err(failed)
    }

    /// Notes that the copy has the files of `commit` now.
    fn arrive(&self, git: &CopyGit<'_>, record: &mut Record, commit: &str) -> Result<(), Error> {
        let at = State::At {
            commit: commit.to_owned(),
            same_file: look::same_files(git, &self.copy())?,
        };
        self.note(record, Some(at))
    }
}

/// Says that the copy still has the commit `at`, because it could not get `to`.
fn stays(at: &str, to: &str, error: &Error) -> String {
    let error = describe(error);
    format!(
        "The lead still reads the commit {at}, because Nook could not bring its copy to {to}: {error}"
    )
}

#[cfg(test)]
mod tests;
