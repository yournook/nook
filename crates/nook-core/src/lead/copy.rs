//! The private copy of a repository that a lead reads. The lead of a group has one for each project,
//! beside each other, and each is looked after by itself. What it writes beside them is taken away
//! [too](beside).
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
//! Everything here blocks, and only one caller at a time may work on the copies of a lead.

pub(crate) mod beside;
mod dirs;
mod git;
mod hidden;
mod kept;
mod look;

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{CWD, Mode, openat, renameat};
use rustix::io::Errno;

use self::git::{CopyGit, Source};
pub(crate) use self::kept::Change;
use self::kept::FILES;
use super::key::LeadKey;
use super::record::{Found, Record, State};
use crate::delete::{NO_LINK, make_writable, remove_all};
use crate::environment::Environment;
use crate::error::describe;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::task_git::file_error;
use crate::worktree::is_gone;
use crate::{Error, private};

/// How long a lead waits for a repository to say what it has. One on a network disk that is gone may
/// never answer.
pub(crate) const LOOK_LIMIT: Duration = Duration::from_secs(20);

/// Why a repository is given up that has not answered by then.
pub(crate) const NO_ANSWER: &str = "its repository did not answer in time";

/// The name of the directory of the copy in a change, if it was moved as a whole.
const WHOLE: &CStr = c"copy";

/// What its name gets beside the copies, if it could not be moved into the change.
const ASIDE: &str = "kept";

/// How a person is told that, before the path.
const NOT_THERE: &str = " It could not be moved there, so it is in";

/// The private copy of `project` that a lead has.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PrivateCopy<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) lead: &'a LeadKey,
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
    /// Why the directory of the copy is another one now, if it is. A program that worked in the one
    /// before cannot go on.
    pub(crate) replaced: Option<&'static str>,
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
    /// with another one can succeed. What was kept by then is in [`changes`].
    pub(crate) fn settle(
        &self,
        record: &mut Record,
        conversation: u32,
        repo: &Path,
        to: Option<&str>,
    ) -> Result<Settled, Error> {
        let mut settled = Settled::default();
        if record.state(self.project).is_none() && to.is_none() {
            return Ok(settled);
        }
        let git = self.git()?;
        let cleared = self.clear(&git, record, conversation, &mut settled)?;
        if let (Cleared::Clean(commit), None) = (&cleared, to) {
            settled.commit = Some(commit.clone());
            return Ok(settled);
        }
        // Not before the changes are kept, which has to work without the repository.
        let source = Source::in_time(repo, LOOK_LIMIT)?;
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
                let (lead, project) = (self.lead, self.project);
                tracing::info!(%lead, %project, error, "making a copy of the lead again");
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

    /// Takes what the lead has changed out of the copy, once no program of it runs, and returns that.
    /// Unless there is nothing, the copy is empty then, and the next [`settle`](Self::settle) makes it
    /// again. This needs no repository, because that can be gone.
    ///
    /// # Errors
    ///
    /// Fails if a change could not be kept. The next call goes on with it.
    pub(crate) fn take_out(
        &self,
        record: &mut Record,
        conversation: u32,
    ) -> Result<Vec<Change>, Error> {
        let mut settled = Settled::default();
        // Without a record of it, it is there if somebody has moved the record away.
        if record.state(self.project).is_some() || is_gone(&self.copy()) != Ok(true) {
            let git = self.git()?;
            // If the copy is gone, whoever makes it again says so.
            self.clear(&git, record, conversation, &mut settled)?;
        }
        Ok(settled.caught)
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
        if is_gone(&self.nook.lead(self.lead)).map_err(Error::other)? {
            return Ok(Vec::new());
        }
        let git = self.git()?;
        let mut settled = Settled::default();
        if let Cleared::Clean(to) = self.clear(&git, record, conversation, &mut settled)? {
            // Else the next look would take what is deleted by then for a change.
            self.note(record, Some(State::Making { to, from: None }))?;
        }
        if remove_all(&self.copy()).is_err() {
            // Something in it can be of another user, and is kept then.
            self.clear(&git, record, conversation, &mut settled)?;
        }
        // The Git directory comes last, because it tells what is Nook's in the rest.
        for dir in [&self.copy(), &git.scratch, &git.dir] {
            remove_all(dir).map_err(|error| file_error(dir, &error))?;
        }
        self.note(record, None)?;
        Ok(settled.caught)
    }

    fn copy(&self) -> PathBuf {
        self.nook.lead_copy(self.lead, self.project)
    }

    /// Git for the copy. Fails if its directory is a link, because it would then change the
    /// repository at the other end.
    fn git(&self) -> Result<CopyGit<'_>, Error> {
        let git = CopyGit {
            dir: self.nook.lead_git(self.lead, self.project),
            scratch: self.nook.lead_scratch(self.lead, self.project),
            environment: self.environment,
        };
        let above = self.nook.lead_gits(self.lead);
        private::create_dir(&above).map_err(|error| file_error(&above, &error))?;
        let copies = self.nook.lead_copies(self.lead);
        let scratches = self.nook.lead_scratches(self.lead);
        for dir in [&copies, &scratches, &above, &git.dir] {
            dirs::open(dir)?;
        }
        git.renew_scratch()?;
        Ok(git)
    }

    fn note(&self, record: &mut Record, state: Option<State>) -> Result<(), Error> {
        record.note(&self.nook.lead_record(self.lead), self.project, state)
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
        // The lead can have closed it, so that nothing in it can be moved. This does nothing to a link,
        // and whoever needs it finds out if it does not work.
        let _ = make_writable(CWD, &path);
        let copy = dirs::open(&path)?;
        let is_empty = match &copy {
            Some(copy) => dirs::is_empty(copy).map_err(|error| file_error(&path, &error.into()))?,
            None => true,
        };
        let (found, to) = match record.state(self.project).cloned() {
            Some(State::Moving { .. }) => return self.move_out(git, record, settled),
            None if is_empty => return Ok(Cleared::Empty(None)),
            Some(State::Making { to, .. }) if is_empty => return Ok(Cleared::Empty(Some(to))),
            Some(State::At { commit, .. }) if is_empty => {
                let said = "The copy that the lead reads was gone, so Nook made it again.";
                settled.said.push(said.to_owned());
                if copy.is_none() {
                    settled.replaced = Some("somebody deleted the copy in which it worked");
                }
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
        let change = next_change(self.nook, self.lead, record, conversation)?;
        let moving = State::Moving {
            conversation,
            change,
            found,
            to,
            stuck: None,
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
            stuck: _,
        }) = record.state(self.project).cloned()
        else {
            unreachable!("the caller has seen or written it");
        };
        let changes = self.nook.lead_changes(self.lead, conversation);
        let dir = changes.join(number.to_string());
        let files = dir.join(FILES);
        let stuck = self.move_files(record, &files, settled)?;
        let found = match found {
            Found::Unfinished { commits } => {
                let found = match look::foreign(git, &files, &commits) {
                    // Nothing has the path that it had.
                    _ if stuck.is_some() => Found::NotCompared(
                        "Nook was making or updating the copy, and could not move all of it by \
                         itself"
                            .to_owned(),
                    ),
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
                        stuck: stuck.clone(),
                    };
                    self.note(record, Some(moving))?;
                }
                found
            }
            found => found,
        };
        // Nook's own files can be in a directory that somebody else has made theirs since.
        let found = match found {
            Found::Paths(paths) if paths.is_empty() => match remove_all(&dir) {
                Ok(()) => Found::Paths(paths),
                Err(error) => Found::NotCompared(describe(&file_error(&dir, &error))),
            },
            found => found,
        };
        let (paths, not_compared) = match found {
            Found::Paths(paths) => (paths, None),
            Found::NotCompared(why) => (Vec::new(), Some(why)),
            Found::Unfinished { .. } => unreachable!("it was compared"),
        };
        if !paths.is_empty() || not_compared.is_some() {
            let hidden = hidden::hide(&files)?;
            let change = Change {
                number,
                project: Some(self.project.clone()),
                paths,
                not_compared,
                repositories: hidden.repositories,
                problems: stuck.into_iter().chain(hidden.problems).collect(),
                files,
            };
            change.write(&dir)?;
            settled.caught.push(change);
        }
        let next = to.clone().map(|to| State::Making { to, from: None });
        self.note(record, next)?;
        Ok(Cleared::Empty(to))
    }

    /// Moves what is in the copy into the directory `files` of the change that the record names. If
    /// something cannot be moved by itself, the directory of the copy is moved with all that is left
    /// in it. Returns why, also if an earlier call has done that.
    fn move_files(
        &self,
        record: &mut Record,
        files: &Path,
        settled: &mut Settled,
    ) -> Result<Option<String>, Error> {
        let mut stuck = match record.state(self.project) {
            Some(State::Moving { stuck, .. }) => stuck.clone(),
            _ => None,
        };
        let opened = dirs::open_below(&self.nook.lead(self.lead), files)?;
        let copy = self.copy();
        let Some(from) = dirs::open(&copy)? else {
            return Ok(stuck);
        };
        let failed = |error: Errno| {
            let what = format!(
                "what the lead changed could not be kept: could not move {} to {}",
                copy.display(),
                files.display()
            );
            Error::failed(what, error)
        };
        if stuck.is_none()
            && let Err((name, error)) = dirs::move_all(&from, &opened)
        {
            // Such as a directory of another user. The one that has it is Nook's.
            let whole = dirs::free_name(&opened, WHOLE).map_err(failed)?;
            let why = format!(
                "Nook could not move {} by itself, so all that was left in the copy is in {}: \
                 {error}.",
                copy.join(name.to_string_lossy().as_ref()).display(),
                files.join(whole.to_string_lossy().as_ref()).display(),
            );
            self.note_stuck(record, &why)?;
            stuck = Some(why);
        }
        let Some(why) = &mut stuck else {
            return Ok(None);
        };
        // An earlier call can have tried this too.
        why.truncate(why.find(NOT_THERE).unwrap_or(why.len()));
        let moved =
            dirs::free_name(&opened, WHOLE).and_then(|free| renameat(CWD, &copy, &opened, &*free));
        match moved {
            Ok(()) => {}
            // Such as if the copy itself is of another user now. Then it can only get another name in
            // the directory that it is in.
            Err(Errno::ACCESS | Errno::PERM) => {
                let above = dirs::existing(&self.nook.lead_copies(self.lead))?;
                let name = CString::new(format!("{}.{ASIDE}", self.project));
                let name = name.expect("the name of a project has no zero byte");
                let free = dirs::free_name(&above, &name).map_err(failed)?;
                let name = free.to_string_lossy();
                *why = format!(
                    "{why}{NOT_THERE} {}, and Git can find a repository there.",
                    copy.with_file_name(name.as_ref()).display()
                );
                // Else it would be taken for something that the lead has written beside the copies.
                if !record.aside.iter().any(|it| *it == name) {
                    record.aside.push(name.into_owned());
                }
                self.note_stuck(record, why)?;
                renameat(CWD, &copy, &above, &*free).map_err(failed)?;
            }
            Err(error) => return Err(failed(error)),
        }
        settled.replaced = Some("Nook had to take its whole copy away to keep what it changed");
        Ok(stuck)
    }

    /// Notes `why` the copy is about to be moved as a whole. Else a daemon that is killed after that
    /// leaves nobody who knows it.
    fn note_stuck(&self, record: &mut Record, why: &str) -> Result<(), Error> {
        let mut state = record.state(self.project).cloned();
        if let Some(State::Moving { stuck, .. }) = &mut state {
            *stuck = Some(why.to_owned());
        }
        self.note(record, state)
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

/// What the lead has changed in this conversation, the first change first.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(crate) fn changes(
    nook: &NookDir,
    lead: &LeadKey,
    conversation: u32,
) -> Result<Vec<Change>, Error> {
    kept::all(&nook.lead_changes(lead, conversation))
}

/// The numbers of the conversations of which something is kept, sorted.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(crate) fn conversations(nook: &NookDir, lead: &LeadKey) -> Result<Vec<u32>, Error> {
    kept::numbers(&nook.lead_conversations(lead))
}

/// The number after that of the last conversation of which something is kept.
pub(crate) fn next_conversation(nook: &NookDir, lead: &LeadKey) -> Result<u32, Error> {
    kept::next_number(&nook.lead_conversations(lead))
}

/// The number of the next change in `conversation`. The one that another copy is to be moved into can
/// have no directory yet, such as after the disk was full.
fn next_change(
    nook: &NookDir,
    lead: &LeadKey,
    record: &Record,
    conversation: u32,
) -> Result<u32, Error> {
    let free = kept::next_number(&nook.lead_changes(lead, conversation))?;
    let taken = record.moving(conversation).map(|number| number + 1);
    Ok(taken.fold(free, u32::max))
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
