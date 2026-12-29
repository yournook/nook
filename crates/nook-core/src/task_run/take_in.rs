//! Taking the base branch in before the gates, so that they judge what will be merged.
//!
//! Once the agent of a run has ended, Nook looks where the base branch is by now. If that has moved,
//! Nook merges it into the branch of the task as an [update](crate::earlier) does it with the changes
//! of earlier tasks, and the gates run on the merge. If there is a conflict, the agent is
//! [asked](super::solve) once to solve it. If it does not, the gates run on the commit of the task
//! alone, and a person has to look at it.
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
use super::plain::ensure_plain;
use super::{Before, TaskRun};
use crate::Error;
use crate::bases::{has_changes_of, is_ancestor};
use crate::config::LoadedConfig;
use crate::during::git_step::Worked;
use crate::earlier::event::{BuiltOn, Update, UpdateConflict};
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
use crate::task_git::TaskGit;

/// How long a run waits for the merge, once. GitHub has 60 s of it to answer, see
/// [`pulled::newest`]. The rest is for Git, which can also need the network and has no limit of its
/// own: in a partial clone, it fetches the files that it merges. The [move](super::move_branch) to the
/// merge comes after that.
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

/// What came of taking the base branch in.
#[derive(Debug)]
pub(super) enum TakenIn {
    /// The gates check what is there.
    Nothing,
    /// They check this, which the branch has now.
    Merged(CommitRecorded, DiffSummary),
    /// The branch is where it was, because of this. Nobody has recorded it yet.
    Conflict(Box<UpdateConflict>),
}

impl TaskRun<'_> {
    /// Takes the base branch into the branch of the Verifying `task`, which has the `recorded` commit
    /// with these `changes`.
    ///
    /// # Errors
    ///
    /// Fails only if the branch has moved and its new commit cannot be checked, or if Git ended in the
    /// middle of that.
    pub(super) async fn take_base_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        before: &Before,
        (recorded, changes): (&CommitRecorded, &DiffSummary),
    ) -> Result<TakenIn, Error> {
        let history = store.history(task.id)?;
        let look = self.look(store, task.id, loaded, &history, (recorded, changes));
        let prepared = match look {
            Ok(Some(look)) => self.prepare_update(store, task, look).await,
            Ok(None) => return Ok(TakenIn::Nothing),
            Err(error) => Err(error),
        };
        let update = match prepared {
            Ok(Merged::To(update)) => update,
            Ok(Merged::Conflict(conflict)) => return Ok(TakenIn::Conflict(Box::new(conflict))),
            Ok(Merged::Nothing) => return Ok(TakenIn::Nothing),
            Err(error) => {
                not_taken_in(task.id, &error);
                return Ok(TakenIn::Nothing);
            }
        };
        let config = &loaded.config.worktree;
        let left_out = LeftOut::new(config, history.placed.as_ref());
        let to = (&update, &left_out);
        let moved = self.move_branch(store, task, &before.git, to).await?;
        if let Moved::No(why) = moved {
            // If the task was stopped, the checks see that.
            not_taken_in(task.id, &why);
            return Ok(TakenIn::Nothing);
        }
        let start = history.base_commit.as_deref().unwrap_or_default();
        let merged = self.commit(store, task, start, config, before).await?;
        Ok(TakenIn::Merged(merged.0, merged.1))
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
            // If not, the files are those of the commit of the task. The worktree could not be opened
            // otherwise.
            return is_at(git, update.merged.clone()).await;
        }
        let moved = self.move_branch(store, task, git, (update, left_out));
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
        let comes_first = |open: &UpdateConflict| open.is_merged() || open.taken_in.is_some();
        if task.base_conflict().is_some_and(comes_first) {
            // Its branch has a merge that is not solved, and what came after that is not merged on top.
            // Or it still lacks a task that it comes after, which a merge would hide.
            return Ok(None);
        }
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

    /// Merges what `look` finds, in no more time than [`LIMIT`], and records the update that the branch
    /// moves to, if there is one. No branch moves yet. Whoever gets a conflict records it.
    async fn prepare_update(
        &self,
        store: &mut EventStore,
        task: &Task,
        look: Look,
    ) -> Result<Merged, Error> {
        let end = Instant::now() + LIMIT;
        let (id, recorded) = (look.id, look.recorded.clone());
        let too_long = || Error::other(format!("it took longer than {} s", LIMIT.as_secs()));
        let asked = spawn_blocking(move || look.newest().map(|newest| (look, newest)));
        // What asks GitHub has limits of its own. The checks see that they have to end.
        let asked = tokio::select! {
            asked = asked => asked.expect("asking GitHub does not panic")?,
            () = self.interruption() => return Ok(Merged::Nothing),
            () = self.supervisor.stopping() => return Ok(Merged::Nothing),
            () = sleep_until(end) => return Err(too_long()),
        };
        let (look, Some(newest)) = asked else {
            return Ok(Merged::Nothing);
        };
        let left = end.saturating_duration_since(Instant::now());
        let work = move |dir: &Path| look.merge(newest, dir);
        let merged = self.run_git(store, task, left, self.interruption(), work);
        let merged = match merged.await? {
            Worked::Done(merged) => merged?,
            Worked::TimedOut => return Err(too_long()),
            // It makes objects only, so the gates can run beside it.
            Worked::GoesOn(error) => return Err(goes_on(error)),
        };
        match &merged {
            Some(Merged::To(update)) => {
                store.record(id, Event::UpdatePrepared(Box::new(update.clone())))?;
            }
            // What it conflicted with is not in the base branch anymore.
            Some(Merged::Nothing) if store.task(id)?.base_conflict().is_some() => {
                store.record(id, Event::ChangesTaken(recorded))?;
            }
            Some(Merged::Nothing | Merged::Conflict(_)) | None => {}
        }
        Ok(merged.unwrap_or(Merged::Nothing))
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

    /// Merges `newest`, the last commit of the base branch, into that of the task, with `dir` for
    /// temporary files. `None` if the merge would take something away.
    ///
    /// # Errors
    ///
    /// Fails also if the branch must not move to the merge, see [`ensure_plain`].
    fn merge(&self, newest: String, dir: &Path) -> Result<Option<Merged>, Error> {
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
            ensure_plain(repo, dir, commit, &update.merged)?;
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

fn not_taken_in(id: TaskId, why: &Error) {
    let error = describe(why);
    tracing::warn!(task = %id, error, "could not take the base branch in");
}

#[cfg(test)]
mod tests;
