//! The base branch is taken in before the gates, so that they judge what will be merged.
//!
//! An agent can move every ref of the repository, and its changes would not count as those of the
//! task if they were taken for the base branch. So nook asks GitHub, where an agent cannot push.
//! Nothing is taken in if the repository is from elsewhere.
//!
//! This holds no run up. Until the branch of the task has moved, whatever fails is only logged, and
//! the gates run on its commit. If the daemon ends in between, the next one goes on from where the
//! branch is, see [`recovery`](crate::run::recovery).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_protocol::event::{CommitRecorded, DiffSummary, Event};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep_until};

use super::move_branch::{Moved, goes_on, is_at};
use super::plain::ensure_plain;
use super::{Before, TaskRun};
use crate::Error;
use crate::records::config::LoadedConfig;
use crate::records::github_base;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::bases::{Bases, has_changes_of, is_ancestor};
use crate::repository::git::git;
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::remote::Remote;
use crate::repository::task_git::TaskGit;
use crate::run::by_hand::files;
use crate::run::commit::compare_with;
use crate::run::earlier::event::{BuiltOn, Update, UpdateConflict};
use crate::run::earlier::{self, Merged};
use crate::run::git_step::Worked;
use crate::run::refs::pulled;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::paths::NookDir;

/// GitHub has 60 s of it to answer, see [`pulled::newest`]. The rest is for Git, which can also
/// need the network and has no limit of its own: in a partial clone, it fetches the files that it
/// merges. The [move](super::move_branch) comes after that.
pub(crate) const LIMIT: Duration = Duration::from_secs(90);

#[derive(Debug)]
struct Look {
    nook: NookDir,
    project: ProjectName,
    repo: PathBuf,
    environment: Environment,
    id: TaskId,
    base: String,
    /// The commits that GitHub named before.
    named: BTreeSet<String>,
    commit: String,
    recorded: BuiltOn,
    /// Otherwise it is only looked for what the agent merged by itself.
    takes_in: bool,
}

#[derive(Debug)]
struct Newest {
    commit: String,
    /// Otherwise it is from before, and GitHub can have a newer one.
    is_from_now: bool,
}

#[derive(Debug)]
pub(super) enum TakenIn {
    /// The gates check what is there.
    Nothing,
    /// The branch has this commit now.
    Merged(CommitRecorded, DiffSummary),
    /// The branch is where it was. Nobody has recorded the conflict yet.
    Conflict(Box<UpdateConflict>),
}

impl TaskRun<'_> {
    /// If the agent merged the base branch by itself, the changes in `own` are only those of the
    /// task afterwards.
    pub(super) async fn take_base_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        before: &Before,
        own: &mut (CommitRecorded, DiffSummary),
    ) -> Result<TakenIn, Error> {
        let history = store.history(task.id)?;
        let look = self.look(store, task.id, loaded, &history, own);
        let prepared = match look {
            Ok(Some(look)) => {
                let changes = &mut own.1;
                self.prepare_update(store, task, &before.git, look, changes)
                    .await
            }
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

    /// Returns whether the branch has the update then. An update with the base branch is forgotten
    /// if the daemon ended before the branch got it.
    pub(super) async fn bring_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        (update, left_out): (&Update, &LeftOut),
    ) -> Result<bool, Error> {
        if update.base.is_some() {
            // If it does not move, the files are those of the commit of the task.
            return is_at(git, update.merged.clone()).await;
        }
        let moved = self.move_branch(store, task, git, (update, left_out));
        match moved.await? {
            Moved::ToMerge => {
                let place = Some(self.place());
                files::follow(store, task.id, place.as_ref(), &update.merged).await?;
                Ok(true)
            }
            Moved::No(_) if self.interruption.is_requested() => Err(Error::Interrupted {
                step: "the update".to_owned(),
            }),
            Moved::No(why) => Err(why),
        }
    }

    fn look(
        &self,
        store: &EventStore,
        id: TaskId,
        loaded: &LoadedConfig,
        history: &History,
        (recorded, changes): &(CommitRecorded, DiffSummary),
    ) -> Result<Option<Look>, Error> {
        let (task, base) = (store.task(id)?, loaded.base_branch());
        if { task.base_conflict() }.is_some_and(UpdateConflict::is_merged) {
            // Nothing is merged on top of a merge that is not solved.
            return Ok(None);
        }
        let status = task.pull_request_status.as_ref();
        let goes_into = match (&task.pull_request, status) {
            (_, Some(status)) => Target::Branch(status.base.as_git()),
            (Some(_), None) => Target::Unknown,
            (None, None) => Target::NotYet,
        };
        if changes.files.is_empty() || !goes_into.is(base) {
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
            nook: self.nook.clone(),
            project: self.project.clone(),
            repo: self.git_dir.clone(),
            environment: self.daemon_environment.clone(),
            id,
            base: base.to_owned(),
            named: named.chain(history.bases.named().to_vec()).collect(),
            commit: recorded.commit.clone(),
            recorded: task.built_on(&changes.base_commit),
            takes_in: loaded.config.take_in_base,
        }))
    }

    /// Takes no more time than [`LIMIT`]. No branch moves yet. Whoever gets a conflict records it.
    async fn prepare_update(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        look: Look,
        changes: &mut DiffSummary,
    ) -> Result<Merged, Error> {
        let end = Instant::now() + LIMIT;
        let id = look.id;
        let too_long = || Error::other(format!("it took longer than {} s", LIMIT.as_secs()));
        let asked = spawn_blocking(move || look.newest().map(|newest| (look, newest)));
        // The question to GitHub has limits of its own.
        let asked = tokio::select! {
            asked = asked => asked.expect("asking GitHub does not panic")?,
            () = self.interruption() => return Ok(Merged::Nothing),
            () = self.supervisor.stopping() => return Ok(Merged::Nothing),
            () = sleep_until(end) => return Err(too_long()),
        };
        let (look, Some(newest)) = asked else {
            return Ok(Merged::Nothing);
        };
        let same = git.clone();
        let left = end.saturating_duration_since(Instant::now());
        let work = move |dir: &Path| look.take_in(&same, newest, dir);
        let merged = self.run_git(store, task, left, self.interruption(), work);
        let (look, found, merged) = match merged.await? {
            Worked::Done(merged) => merged?,
            Worked::TimedOut => return Err(too_long()),
            // This Git makes objects only.
            Worked::GoesOn(error) => return Err(goes_on(error)),
        };
        if let Some(built_on) = found {
            let found = (built_on, &*look.commit);
            *changes = compare_with(store, id, git, found, &self.diff(task)).await?;
        }
        let merged = merged?;
        match &merged {
            Some(Merged::To(update)) => {
                store.record(id, Event::UpdatePrepared(Box::new(update.clone())))?;
            }
            // The base branch does not have the conflict anymore.
            Some(Merged::Nothing) if store.task(id)?.base_conflict().is_some() => {
                store.record(id, Event::ChangesTaken(look.recorded))?;
            }
            Some(Merged::Nothing | Merged::Conflict(_)) | None => {}
        }
        Ok(merged.unwrap_or(Merged::Nothing))
    }
}

impl Look {
    /// The repository has that commit then. `None` if it is not known.
    fn newest(&self) -> Result<Option<Newest>, Error> {
        if !self.takes_in && !self.may_have_a_merge()? {
            return Ok(None);
        }
        let remote =
            github_base::whom_to_ask(&self.nook, &self.project, &self.repo, &self.environment)?;
        let remote = remote.ok_or_else(|| {
            Error::other("whom nook asks for it changed while an agent or a lead worked")
        })?;
        if remote.is_github() {
            self.on_github(&remote)
        } else {
            Ok(None)
        }
    }

    /// A single commit can be one of the base branch, but then it is all there as a change of the
    /// task.
    fn may_have_a_merge(&self) -> Result<bool, Error> {
        let since = format!("{}..{}", self.recorded.start, self.commit);
        let commits = git(&self.repo, ["rev-list", "--max-count=2", &since]).text()?;
        Ok(commits.lines().count() > 1)
    }

    /// Returns also what the agent had [merged](Self::merged_by_the_agent), which counts whether
    /// the rest can be merged or not.
    #[expect(clippy::type_complexity)]
    fn take_in(
        mut self,
        git: &TaskGit,
        newest: Newest,
        dir: &Path,
    ) -> Result<(Self, Option<BuiltOn>, Result<Option<Merged>, Error>), Error> {
        let found = self.merged_by_the_agent(git, &newest)?;
        if let Some(built_on) = &found {
            self.recorded = built_on.clone();
        }
        let merged = if self.takes_in {
            self.merge(newest, dir)
        } else {
            Ok(None)
        };
        Ok((self, found, merged))
    }

    /// What the task is built on since its agent merged the base branch, also if GitHub has
    /// something newer by now. `None` if it did not.
    fn merged_by_the_agent(
        &self,
        git: &TaskGit,
        newest: &Newest,
    ) -> Result<Option<BuiltOn>, Error> {
        let mut bases = Bases::default();
        bases.add(Some(newest.commit.clone()));
        let start = bases.merged_in(git, &self.recorded.start, &[&self.commit])?;
        Ok((start != self.recorded.start).then(|| BuiltOn {
            from_github: Some(start.clone()),
            start,
            of: self.recorded.of.clone(),
        }))
    }

    /// `dir` is for temporary files. `None` if the merge would take something away, or if nobody
    /// knows whether the base branch has something newer than the task.
    fn merge(&self, newest: Newest, dir: &Path) -> Result<Option<Merged>, Error> {
        let (repo, commit, start) = (&*self.repo, &*self.commit, &*self.recorded.start);
        let Newest {
            commit: newest,
            is_from_now,
        } = newest;
        if is_ancestor(repo, &newest, commit)? {
            return Ok(is_from_now.then_some(Merged::Nothing));
        }
        // Otherwise the merge would take away what else the start has, such as changes of an
        // earlier task or commits that nobody has pushed.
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

    /// The last one that is known if GitHub does not answer.
    fn on_github(&self, remote: &Remote<'_>) -> Result<Option<Newest>, Error> {
        let at = SystemTime::now();
        match pulled::newest(remote, &self.base) {
            Ok(commit) => {
                let named = BTreeMap::from([(self.base.clone(), commit.clone())]);
                let heard =
                    github_base::heard(&self.nook, &self.project, &remote.origin, &named, at);
                if let Err(error) = heard {
                    not_kept(&error);
                }
                Ok(Some(Newest {
                    commit,
                    is_from_now: true,
                }))
            }
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %self.id, error, "could not ask GitHub about the base branch");
                let known = newest_known(&self.repo, &self.commit, &self.named)?;
                Ok(known.map(|commit| Newest {
                    commit,
                    is_from_now: false,
                }))
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Target<'a> {
    /// There is none, and nook opens it for the base branch.
    NotYet,
    /// GitHub has not said it yet.
    Unknown,
    Branch(&'a str),
}

impl Target<'_> {
    /// A pull request that goes into another branch would show what is new in `base`.
    fn is(self, base: &str) -> bool {
        match self {
            Target::NotYet => true,
            Target::Unknown => false,
            Target::Branch(into) => into == base,
        }
    }
}

/// The commit that has all the others which `repo` has. `None` if there is no such one.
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

fn not_kept(error: &Error) {
    let error = describe(error);
    tracing::warn!(error, "could not keep what GitHub has in the base branch");
}

fn not_taken_in(id: TaskId, why: &Error) {
    let error = describe(why);
    tracing::warn!(task = %id, error, "could not take the base branch in");
}

#[cfg(test)]
mod tests;
