//! Taking the base branch in before the gates, so that they judge what will be merged.
//!
//! Once the agent of a run has ended, Nook looks where the base branch is by now. If that has moved,
//! Nook merges it into the branch of the task as an [update](crate::earlier) does it with the changes
//! of earlier tasks, and the gates run on the merge. A conflict is only recorded. The gates run on the
//! commit of the task alone then, and a person has to look at it.
//!
//! An agent can move every ref of the repository, and its changes would not count as those of the task
//! if they were taken for the base branch. So Nook asks GitHub, where an agent cannot push. Nothing is
//! taken in if the repository is from elsewhere.
//!
//! This holds no run up. Until the branch of the task has moved, whatever fails is only logged, and the
//! gates run on its commit. If the daemon ends in between, the next one goes on from where the branch
//! is, see [`recovery`](crate::recovery).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep_until};

use super::move_branch::{Moved, goes_on, is_at};
use super::{Before, TaskRun};
use crate::Error;
use crate::bases::{has_changes_of, is_ancestor};
use crate::commit::ALL_SUBMODULES;
use crate::config::LoadedConfig;
use crate::during::git_step::Worked;
use crate::earlier::event::{BuiltOn, Update};
use crate::earlier::{self, Merged};
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{CommitRecorded, DiffSummary, Event};
use crate::git::git;
use crate::prepared::made::LeftOut;
use crate::refs::pulled;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::{GITLINK, TaskGit};

/// How long a run waits until its branch has the merge, once. GitHub has 60 s of it to answer, see
/// [`pulled::newest`]. The rest is for Git, which can also need the network and has no limit of its
/// own: in a partial clone, it fetches the files that it merges, and a filter can download those that
/// it writes.
pub(crate) const LIMIT: Duration = Duration::from_secs(90);

/// Where the last commit of the base branch is looked for, and what it is merged with.
#[derive(Debug)]
struct Look {
    repo: PathBuf,
    environment: Environment,
    id: TaskId,
    base: String,
    /// The commits of the base branch that GitHub named before.
    named: BTreeSet<String>,
    /// The commit of the task.
    commit: String,
    /// What that is built on.
    recorded: BuiltOn,
}

impl TaskRun<'_> {
    /// Takes the base branch into the branch of the Verifying `task`, which has the `recorded` commit
    /// with these `changes`. Returns what the gates check then, or `None` if that stays the same.
    ///
    /// # Errors
    ///
    /// Fails only if the branch has moved and its new commit cannot be checked.
    pub(super) async fn take_base_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        before: &Before,
        (recorded, changes): (&CommitRecorded, &DiffSummary),
    ) -> Result<Option<(CommitRecorded, DiffSummary)>, Error> {
        let end = Instant::now() + LIMIT;
        let history = store.history(task.id)?;
        let look = self.look(store, task.id, loaded, &history, (recorded, changes));
        let prepared = match look {
            Ok(Some(look)) => self.prepare_update(store, task, look, end).await,
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        };
        let update = match prepared {
            Ok(Some(update)) => update,
            Ok(None) => return Ok(None),
            Err(error) => {
                not_taken_in(task.id, &error);
                return Ok(None);
            }
        };
        let config = &loaded.config.worktree;
        let left_out = LeftOut::new(config, history.placed.as_ref());
        let left = end.saturating_duration_since(Instant::now());
        let to = (&update, &left_out);
        let moved = self.move_branch(store, task, &before.git, to, left).await?;
        if let Moved::No(why) = moved {
            // If the task was stopped, the checks see that.
            not_taken_in(task.id, &why);
            return Ok(None);
        }
        let start = history.base_commit.as_deref().unwrap_or_default();
        let merged = self.commit(store, task, start, config, before).await?;
        Ok(Some(merged))
    }

    /// Brings the recorded `update` in when the checks of `task` begin. Returns whether the branch
    /// has it then. One with the base branch is forgotten if the daemon ended before the branch got
    /// it.
    pub(super) async fn bring_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        (update, left_out): (&Update, &LeftOut),
    ) -> Result<bool, Error> {
        if update.base.is_some() {
            // If not, the files were put back when the run began.
            return is_at(git, update.merged.clone()).await;
        }
        // Somebody asked for it, and can stop it.
        let moved = self.move_branch(store, task, git, (update, left_out), Duration::MAX);
        match moved.await? {
            Moved::ToMerge => Ok(true),
            Moved::No(_) if self.interruption.is_requested() => Err(Error::Interrupted {
                step: "the update".to_owned(),
            }),
            Moved::No(why) => Err(why),
        }
    }

    /// What to look for after a run with these `changes`, if the base branch is to be taken in.
    fn look(
        &self,
        store: &EventStore,
        id: TaskId,
        loaded: &LoadedConfig,
        history: &History,
        (recorded, changes): (&CommitRecorded, &DiffSummary),
    ) -> Result<Option<Look>, Error> {
        let (task, base) = (store.task(id)?, loaded.base_branch());
        let status = task.pull_request_status.as_ref();
        let goes_into = match (&task.pull_request, status) {
            (_, Some(status)) => Target::Branch(status.base.as_git()),
            (Some(_), None) => Target::Unknown,
            (None, None) => Target::NotYet,
        };
        if !is_wanted(loaded.config.take_in_base, changes, goes_into, base) {
            return Ok(None);
        }
        let tasks = store.tasks()?.into_iter();
        let statuses = tasks.filter_map(|task| task.pull_request_status);
        let of_others = statuses
            .filter(|status| status.base.as_git() == base)
            .filter_map(|status| status.base_commit);
        let in_conflict = { task.base_conflict() }.and_then(|it| it.built_on.from_github.clone());
        let named = of_others.chain(in_conflict);
        Ok(Some(Look {
            repo: self.git_dir.clone(),
            environment: self.daemon_environment.clone(),
            id,
            base: base.to_owned(),
            named: named.chain(history.bases.named().to_vec()).collect(),
            commit: recorded.commit.clone(),
            recorded: task.built_on(&changes.base_commit),
        }))
    }

    /// Merges what `look` finds, until `end`, and records what came of it. Returns the update that
    /// the branch moves to, if there is one. No branch moves yet.
    async fn prepare_update(
        &self,
        store: &mut EventStore,
        task: &Task,
        look: Look,
        end: Instant,
    ) -> Result<Option<Update>, Error> {
        let (id, recorded) = (look.id, look.recorded.clone());
        let too_long = || Error::other(format!("it took longer than {} s", LIMIT.as_secs()));
        let asked = spawn_blocking(move || look.newest().map(|newest| (look, newest)));
        // What asks GitHub has limits of its own. The checks see that they have to end.
        let asked = tokio::select! {
            asked = asked => asked.expect("asking GitHub does not panic")?,
            () = self.interruption() => return Ok(None),
            () = self.supervisor.stopping() => return Ok(None),
            () = sleep_until(end) => return Err(too_long()),
        };
        let (look, Some(newest)) = asked else {
            return Ok(None);
        };
        let left = end.saturating_duration_since(Instant::now());
        let work = move || look.merge(newest);
        let merged = { self.git_steps() }.run(store, task, left, self.interruption(), work);
        let merged = match merged.await? {
            Worked::Done(merged) => merged?,
            Worked::TimedOut => return Err(too_long()),
            // It makes objects only, so the gates can run beside it.
            Worked::GoesOn(error) => return Err(goes_on(error)),
        };
        match merged {
            Some(Merged::To(update)) => {
                let update = Box::new(update);
                store.record(id, Event::UpdatePrepared(update.clone()))?;
                Ok(Some(*update))
            }
            Some(Merged::Conflict(conflict)) => {
                store.record(id, Event::UpdateConflicted(Box::new(conflict)))?;
                Ok(None)
            }
            // What it conflicted with is not in the base branch anymore.
            Some(Merged::Nothing) if store.task(id)?.base_conflict().is_some() => {
                store.record(id, Event::ChangesTaken(recorded))?;
                Ok(None)
            }
            Some(Merged::Nothing) | None => Ok(None),
        }
    }
}

impl Look {
    /// The last commit of the base branch, which the repository has then. `None` if it is not known.
    fn newest(&self) -> Result<Option<String>, Error> {
        if pulled::is_from_github(&self.repo, &self.environment)? {
            self.on_github()
        } else {
            Ok(None)
        }
    }

    /// Merges `newest`, the last commit of the base branch, into that of the task. `None` if the
    /// merge would do harm.
    fn merge(&self, newest: String) -> Result<Option<Merged>, Error> {
        let (repo, commit, start) = (&*self.repo, &*self.commit, &*self.recorded.start);
        if is_ancestor(repo, &newest, commit)? {
            return Ok(Some(Merged::Nothing));
        }
        // Otherwise the merge would take away what the start has besides, such as the changes of an
        // earlier task that is not merged yet, or commits that nobody has pushed.
        let has_start = is_ancestor(repo, start, &newest)?
            || has_changes_of(|| git(repo, [""; 0]), &newest, start)?;
        if !has_start {
            return Ok(None);
        }
        let built_on = BuiltOn {
            start: newest.clone(),
            of: self.recorded.of.clone(),
            from_github: Some(newest),
        };
        let base = Some(self.base.as_str().into());
        let merged = earlier::update(repo, self.id, base, built_on, commit, &self.recorded)?;
        if let Merged::To(update) = &merged {
            if changes_submodule(repo, commit, &update.merged)? {
                // The move would leave its files as they are, and no commit matches them then.
                return Ok(None);
            }
            if shows_ignored(repo, commit, &update.merged)? {
                // One of them can hold a password, and Nook commits every file that Git shows.
                return Ok(None);
            }
            get_files(repo, commit, &update.merged)?;
        }
        Ok(Some(merged))
    }

    /// The last commit of the base branch on GitHub, or the last one that is known if GitHub does
    /// not answer.
    fn on_github(&self) -> Result<Option<String>, Error> {
        match pulled::newest(&self.repo, &self.environment, &self.base) {
            Ok(newest) => Ok(Some(newest)),
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %self.id, error, "could not ask GitHub about the base branch");
                let Some(known) = newest_known(&self.repo, &self.commit, &self.named)? else {
                    return Ok(None);
                };
                // That the task has it does not say that the base branch has nothing newer.
                let has_it = is_ancestor(&self.repo, &known, &self.commit)?;
                Ok((!has_it).then_some(known))
            }
        }
    }
}

/// Where the pull request of a task goes.
#[derive(Debug, Clone, Copy)]
enum Target<'a> {
    /// There is none, and Nook opens it for the base branch.
    NotYet,
    /// GitHub has not said it since the pull request was opened.
    Unknown,
    Branch(&'a str),
}

/// Whether a run with these `changes` takes the branch `base` in, if the settings have that
/// `is_on`. A pull request that `goes_into` another branch would show what is new there.
fn is_wanted(is_on: bool, changes: &DiffSummary, goes_into: Target<'_>, base: &str) -> bool {
    let goes_there = match goes_into {
        Target::NotYet => true,
        Target::Unknown => false,
        Target::Branch(into) => into == base,
    };
    is_on && !changes.files.is_empty() && goes_there
}

/// The one of the `named` commits that has all the others which the repository `repo` has. `None`
/// if there is no such one. It has the `commit` of the task.
fn newest_known(
    repo: &Path,
    commit: &str,
    named: &BTreeSet<String>,
) -> Result<Option<String>, Error> {
    let list = ["rev-list", "--no-walk", "--ignore-missing", commit];
    let there = git(repo, list).args(named).text()?;
    let there: Vec<&str> = there.lines().filter(|it| named.contains(*it)).collect();
    if there.is_empty() {
        return Ok(None);
    }
    let newest = git(repo, ["merge-base", "--independent"]).args(there);
    let newest = newest.text()?;
    let is_only = newest.lines().count() == 1;
    Ok(is_only.then(|| newest.trim().to_owned()))
}

/// Whether `commit` and `merged` have a submodule at different commits.
fn changes_submodule(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let changed = ["diff-tree", "-r", "--raw", "--no-renames", ALL_SUBMODULES];
    let changed = git(repo, changed).args([commit, merged]).text()?;
    // Both modes come first in each line.
    let mut modes = { changed.lines() }.flat_map(|line| line.split([':', ' ']).skip(1).take(2));
    Ok(modes.any(|mode| mode == GITLINK))
}

/// Whether Git may ignore fewer files with the `.gitignore` files of `merged` than with those of
/// `commit`. A line that is only added cannot do that, unless it says what not to ignore.
fn shows_ignored(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let patch = ["diff-tree", "-r", "-p", "--unified=0", "--text"];
    let patch = git(repo, patch).args(["--no-ext-diff", "--no-textconv", "--no-renames"]);
    let patch = patch.args([commit, merged, "--", ":(glob)**/.gitignore"]);
    let patch = patch.text()?;
    let mut is_content = false;
    Ok(patch.lines().any(|line| {
        // The names of the files begin with the same characters as the lines in them.
        is_content = line.starts_with("@@") || is_content && !line.starts_with("diff ");
        is_content && (line.starts_with('-') || line.starts_with("+!"))
    }))
}

/// Reads the files that differ between `commit` and `merged`. A partial clone fetches those that it
/// lacks. Otherwise the move would fetch them, and end in the middle if the network does.
fn get_files(repo: &Path, commit: &str, merged: &str) -> Result<(), Error> {
    let read = ["diff-tree", "-r", "--numstat", "--no-ext-diff"];
    let read = git(repo, read).args(["--no-textconv", "--no-renames"]);
    read.args([commit, merged]).run()
}

fn not_taken_in(id: TaskId, why: &Error) {
    let error = describe(why);
    tracing::warn!(task = %id, error, "could not take the base branch in");
}

#[cfg(test)]
mod tests;
