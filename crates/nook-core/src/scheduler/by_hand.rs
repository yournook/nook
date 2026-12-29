//! Finding the commits that a person adds to the branch of a task that has ended, see
//! [`crate::by_hand`].
//!
//! A round reads the branches of a project with one `git for-each-ref`, however many tasks it has,
//! and only if one of them has ended and is not closed. Only a branch that is not where the round
//! before saw it costs more. The worktree is read when somebody looks at the details of its
//! task, and by a run that takes the commits over.
//!
//! A round starts the gates of a task whose new commits a person has pushed, see [`push`]. Besides
//! that, the only task whose state it changes is one that Nook has begun to run again by itself and
//! that still waits: with new commits, it does not wait anymore.

mod opened;
mod push;
mod refs;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{sleep, timeout};

pub(super) use opened::Asked;
pub(super) use push::Waits;
use refs::refs;

use super::Scheduler;
use crate::Error;
use crate::by_hand::{self, WorktreeNow, left, start};
use crate::config::load_project;
use crate::error::describe;
use crate::event::{BranchLeft, CommitsFound, Event};
use crate::prepared::made::LeftOut;
use crate::project::{Project, ProjectName, Registry};
use crate::pull_request::{MergeTarget, merge_target};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use crate::text::one_line;

/// How long a person waits for what is in a worktree. Its disk can be away.
const PATIENCE: Duration = Duration::from_secs(5);

/// For each task, held while its worktree is read for a person. So a disk that does not answer keeps
/// one thread for ever, and not one for each time that somebody looks, and no other task waits.
pub(super) type Looks = HashMap<(ProjectName, TaskId), Arc<tokio::sync::Mutex<()>>>;

/// The last round in each project, which may still look.
pub(super) type Rounds = HashMap<ProjectName, JoinHandle<Round>>;

/// What a round found out, for the next one.
#[derive(Debug, Default)]
pub(super) struct Round {
    /// Where the branch of each task was that was looked at, or `None` without one, and the event
    /// with which the task had ended.
    pub(super) seen: HashMap<TaskId, (u64, Option<String>)>,
    /// Why something could not be read, by what that is.
    failures: HashMap<String, String>,
}

impl Round {
    /// Logs why `what` could not be read, unless the round `before` had the same.
    fn note(&mut self, before: &Self, what: String, looked: Result<(), Error>) {
        let Err(error) = looked else {
            return;
        };
        let error = describe(&error);
        if before.failures.get(&what) != Some(&error) {
            tracing::warn!(error, "could not look for new commits of {what}");
        }
        self.failures.insert(what, error);
    }
}

/// What a look at the branch of a task came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Noted {
    /// All that there is to say, until the branch moves.
    Yes,
    /// There are commits, and nobody knew the base branch. Later, there can be more to say.
    WithoutBase,
    /// Nobody can tell yet, because the run is not over and has not recorded where it left the
    /// branch.
    NotOver,
}

impl Noted {
    /// Whether every commit that the branch has is known now.
    fn tells(self) -> bool {
        self != Self::NotOver
    }
}

/// What a look at the branch of a task found. Nothing of it is recorded yet.
#[derive(Debug)]
pub(super) struct Look {
    /// The task right before.
    task: Task,
    noted: Noted,
    /// Where the branch is, if no run recorded where it left it.
    left: Option<BranchLeft>,
    /// What the branch has, if that is not known yet.
    found: Option<CommitsFound>,
}

impl Look {
    /// Whether nothing else was recorded about the branch of the task, which is `now`, since the look.
    fn holds_for(&self, now: &Task) -> bool {
        now.state_event == self.task.state_event && now.by_hand == self.task.by_hand
    }

    fn all_events(&self) -> Vec<Event> {
        let left = self.left.clone().map(Event::BranchLeft);
        let found = self.found.clone().map(Event::CommitsFound);
        left.into_iter().chain(found).collect()
    }

    /// What has to be recorded for the task, which is `now`, before its next run.
    pub(super) fn events(&self, now: &Task) -> Vec<Event> {
        if self.holds_for(now) {
            self.all_events()
        } else {
            Vec::new()
        }
    }

    /// The task, which is `now`, as it would be if this was recorded.
    pub(super) fn show_in(&self, mut now: Task) -> Task {
        if let Some(found) = self.found.as_ref().filter(|_| self.holds_for(&now)) {
            now.by_hand.clone_from(&found.by_hand);
        }
        now
    }

    /// Records it, unless something else was recorded meanwhile.
    fn record(&self, store: &mut EventStore) -> Result<(), Error> {
        store.record_if(self.task.id, self.all_events(), |now| self.holds_for(now))
    }
}

impl Scheduler {
    /// Looks for commits in the branches of every project, with `interval` between two rounds.
    /// Never returns.
    pub(crate) async fn look_for_commits(self, interval: Duration) {
        let (mut listed, mut rounds) = (Round::default(), Rounds::new());
        loop {
            let nook = self.0.nook.clone();
            let list = move || Ok(Registry::load(&nook)?.projects().collect());
            // A panic is already reported by the panic hook.
            let projects = spawn_blocking(list).await;
            let mut listing = Round::default();
            match projects.unwrap_or_else(|_| Ok(Vec::new())) {
                Ok(projects) => rounds = self.look_in_each(projects, rounds).await,
                Err(error) => listing.note(&listed, "every project".to_owned(), Err(error)),
            }
            listed = listing;
            sleep(interval).await;
        }
    }

    /// Begins a round in each of the `projects` whose last one of `before` is over. The disk of a
    /// project can be away, and then only that project waits.
    pub(super) async fn look_in_each(&self, projects: Vec<Project>, mut before: Rounds) -> Rounds {
        let mut rounds = Rounds::new();
        for project in projects {
            let name = project.name.clone();
            let round = match before.remove(&name) {
                Some(last) if !last.is_finished() => last,
                last => {
                    let before = match last {
                        Some(last) => last.await.unwrap_or_default(),
                        None => Round::default(),
                    };
                    let this = self.clone();
                    spawn_blocking(move || this.look_after(&project, &before))
                }
            };
            rounds.insert(name, round);
        }
        rounds
    }

    /// One round in `project` after the round `before`.
    pub(super) fn look_after(&self, project: &Project, before: &Round) -> Round {
        let mut round = Round::default();
        if self.look_for_database(&project.name) == Some(true) {
            let looked = self.look_in_project(project, before, &mut round);
            round.note(before, format!("project {}", project.name), looked);
        }
        round
    }

    fn look_in_project(
        &self,
        project: &Project,
        before: &Round,
        round: &mut Round,
    ) -> Result<(), Error> {
        let store = self.open_store(&project.name)?;
        let mut tasks = store.tasks()?;
        tasks.retain(|task| task.takes_commits() || waits_by_itself(task));
        if tasks.is_empty() {
            return Ok(());
        }
        let refs = refs(&project.git_dir)?;
        let mut read = None;
        for task in tasks {
            let now = (task.state_event, refs.heads.get(&task.branch).cloned());
            let is_noted = before.seen.get(&task.id) == Some(&now);
            let looked = if is_noted {
                Ok(true)
            } else {
                let base = read.get_or_insert_with(|| {
                    let (base, looked) = match self.base_of(&project.name) {
                        Ok(base) => (Some(base), Ok(())),
                        // What does not depend on it is looked at all the same.
                        Err(error) => (None, Err(error)),
                    };
                    let what = format!("the base branch of project {}", project.name);
                    round.note(before, what, looked);
                    base
                });
                if waits_by_itself(&task) {
                    self.give_back_with_commits(project, base.as_deref(), &task)
                } else {
                    let noted = self.note_commits(project, base.as_deref(), task.id);
                    noted.map(|noted| noted == Noted::Yes)
                }
            };
            // Otherwise the next round looks again, also if the branch does not move.
            if let Ok(true) = looked {
                round.seen.insert(task.id, now);
            }
            let what = format!("task {} of project {}", task.id, project.name);
            round.note(before, what, looked.map(drop));
            // As it is after the look.
            let followed = store
                .task(task.id)
                .and_then(|now| self.follow_push(project, &now, refs.on_remote_of(&now)));
            let what = format!("task {} of project {} on GitHub", task.id, project.name);
            round.note(before, what, followed);
        }
        Ok(())
    }

    /// The base branch of `project`, which its settings say.
    fn base_of(&self, project: &ProjectName) -> Result<String, Error> {
        let (_, loaded) = load_project(&self.0.nook, project)?;
        Ok(loaded.base_branch().to_owned())
    }

    /// Looks at what the branch of the task `id` has besides the recorded commit, and records
    /// nothing. `base` is the base branch of the `project`, if that is known.
    ///
    /// The caller must not hold `running`: Git can wait for a disk.
    pub(super) fn look_at_branch(
        &self,
        project: &Project,
        base: Option<&str>,
        id: TaskId,
    ) -> Result<Look, Error> {
        // First, because what is recorded at the end of a run says whose the commits are.
        let is_over = self.is_over(&project.name, id)?;
        let repo = &project.git_dir;
        let store = self.open_store(&project.name)?;
        let task = store.task(id)?;
        let nothing = |task, noted| Look {
            task,
            noted,
            left: None,
            found: None,
        };
        if !task.takes_commits() {
            let noted = if is_over { Noted::Yes } else { Noted::NotOver };
            return Ok(nothing(task, noted));
        }
        let mut history = store.history(id)?;
        let mut left = None;
        if history.left.is_none() {
            if !is_over {
                return Ok(nothing(task, Noted::NotOver));
            }
            // The daemon was killed before it could record it, or was one that did not. What
            // comes from now on is not from the run, but nobody knows who made what is there.
            left = left::now(repo, &task, false)?;
            if let Some(left) = &left {
                history.leave_branch(left.clone());
            }
        }
        let found = by_hand::find(repo, base, &task.branch, &history)?;
        let noted = if found.without_base {
            Noted::WithoutBase
        } else {
            Noted::Yes
        };
        Ok(Look {
            task,
            noted,
            left,
            found: Some(found).filter(|found| !found.is_known(&history)),
        })
    }

    /// Records what a [look](Self::look_at_branch) at the branch of the task `id`, which has ended,
    /// finds, if that is something else than what was found last. Looks until both are the same,
    /// because somebody else can look at the same time and record what is older.
    pub(super) fn note_commits(
        &self,
        project: &Project,
        base: Option<&str>,
        id: TaskId,
    ) -> Result<Noted, Error> {
        let mut store = self.open_store(&project.name)?;
        loop {
            let look = self.look_at_branch(project, base, id)?;
            if look.left.is_none() && look.found.is_none() {
                return Ok(look.noted);
            }
            look.record(&mut store)?;
        }
    }

    /// [Notes](Self::note_commits) the commits of the task `id` for somebody who has not read the
    /// settings. Returns the project too.
    fn note_now(&self, project: &ProjectName, id: TaskId) -> Result<(Project, Noted), Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        let base = self.base_of(project).inspect_err(|error| {
            let error = describe(error);
            tracing::debug!(task = %id, error, "looks for new commits without the base branch");
        });
        let noted = self.note_commits(&registered, base.ok().as_deref(), id)?;
        Ok((registered, noted))
    }

    /// Lets `task`, which Nook has begun to run again by itself and which still waits, not wait
    /// anymore if its branch has commits from after its last agent. It is where it was then, and
    /// they are [noted](Self::note_commits). If Git cannot tell, it goes on waiting, because that is
    /// looked at again before its agent starts.
    ///
    /// Returns whether it still waits.
    fn give_back_with_commits(
        &self,
        project: &Project,
        base: Option<&str>,
        task: &Task,
    ) -> Result<bool, Error> {
        let mut store = self.open_store(&project.name)?;
        let history = store.history(task.id)?;
        let found = by_hand::find(&project.git_dir, base, &task.branch, &history)?;
        let why = start::why_not(Ok(found.by_hand.as_deref()));
        let (Some(why), Some(stop)) = (why, history.stopped) else {
            return Ok(true);
        };
        {
            // Nobody takes the run over or starts it meanwhile.
            let running = self.running();
            running.as_ref().ok_or_else(Error::daemon_stopping)?;
            let now = store.task(task.id)?;
            if is_same_wait(&now, task) {
                start::give_back(&mut store, &now, stop.change, &why)?;
            }
        }
        // No run of it ends, so nothing else tells those who wait for the task.
        self.0.ended.send_replace(());
        self.note_commits(project, base, task.id)?;
        Ok(false)
    }

    /// [Notes](Self::note_commits) the commits of the task `id` now and not only in the next round,
    /// which tries again if this fails.
    pub(super) fn note_new_commits(&self, project: &ProjectName, id: TaskId) {
        log(id, self.note_now(project, id));
    }

    /// What a merge of the pull request of the task `id` would be now, after a look at its branch. The
    /// merge closes the task, and nobody could take its new commits over then.
    ///
    /// # Errors
    ///
    /// Fails if it cannot be merged now, also because of such commits, and if Git cannot tell
    /// whether there are any.
    pub(super) fn merge_target_now(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<MergeTarget, Error> {
        let looked = self.note_now(project, id);
        // Whatever else keeps it from being merged is said first.
        let target = merge_target(&self.open_store(project)?.task(id)?)?;
        let (_, noted) = looked.map_err(|error| {
            let number = target.number;
            let unknown = format!(
                "pull request #{number} is not merged, because Nook cannot tell whether the branch \
                 has commits that are not in it"
            );
            Error::failed(unknown, error)
        })?;
        match noted {
            Noted::Yes | Noted::WithoutBase => Ok(target),
            Noted::NotOver => Err(Error::RunNotOver { id }),
        }
    }

    /// Records where the branch of the task `id` is, whose run in the repository `repo` is over,
    /// unless its last step did that.
    pub(super) async fn note_where_it_left(&self, project: &ProjectName, repo: &Path, id: TaskId) {
        match self.open_store(project) {
            Ok(mut store) => {
                if store.task(id).is_ok_and(|task| task.takes_commits()) {
                    left::note(&mut store, repo, id).await;
                }
            }
            Err(error) => log(id, Err::<(), _>(error)),
        }
    }

    /// What is in the worktree of the task `id` besides its commits, for a person who looks at the
    /// task, or `None` if there is nothing to say. New commits are recorded too.
    pub(super) async fn look_at_worktree(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Option<WorktreeNow> {
        let read = move |this: &Self, project: &ProjectName| this.worktree_now(project, id);
        let looked = self.look_for_a_person(project, id, read).await;
        let now = looked.unwrap_or_else(|error| WorktreeNow {
            not_known: Some(one_line(&describe(&error))),
            ..WorktreeNow::default()
        });
        Some(now).filter(|now| !now.is_empty())
    }

    /// [Notes](Self::note_commits) the commits of the task `id` for a person who decides about it.
    /// Returns whether everything that the branch has is known. If not, that is only logged.
    pub(super) async fn reads_new_commits(&self, project: &ProjectName, id: TaskId) -> bool {
        let note = move |this: &Self, project: &ProjectName| this.note_now(project, id);
        let noted = self.look_for_a_person(project, id, note).await;
        let is_known = { noted.as_ref() }.is_ok_and(|(_, noted)| noted.tells());
        log(id, noted);
        is_known
    }

    /// What `look` finds in the branch or the worktree of the task `id`, for which a person waits, but
    /// not for longer than [`PATIENCE`].
    async fn look_for_a_person<T: Send + 'static>(
        &self,
        project: &ProjectName,
        id: TaskId,
        look: impl FnOnce(&Self, &ProjectName) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let one_at_a_time = {
            let looks = self.0.looks.lock();
            let mut looks = looks.unwrap_or_else(PoisonError::into_inner);
            Arc::clone(looks.entry((project.clone(), id)).or_default())
        };
        let (this, project) = (self.clone(), project.clone());
        let read = async {
            let turn = one_at_a_time.lock_owned().await;
            let read = move || {
                let _turn = turn;
                look(&this, &project)
            };
            spawn_blocking(read)
                .await
                .expect("reading the worktree does not panic")
        };
        let too_long = || Err(Error::other("reading the worktree takes too long"));
        timeout(PATIENCE, read).await.unwrap_or_else(|_| too_long())
    }

    fn worktree_now(&self, project: &ProjectName, id: TaskId) -> Result<WorktreeNow, Error> {
        let (registered, _) = self.note_now(project, id)?;
        let store = self.open_store(project)?;
        let task = store.task(id)?;
        if !task.takes_commits() {
            return Ok(WorktreeNow::default());
        }
        let push_waits = self.why_push_waits(project, &task);
        let history = store.history(id)?;
        if !history.has_recorded_worktree() {
            return Ok(WorktreeNow {
                push_waits,
                ..WorktreeNow::default()
            });
        }
        // Not that of a run, which can begin meanwhile, nor one that is made from its name.
        let index = self.0.nook.task_index(project, id);
        let index = index.with_file_name(format!("look-{id}"));
        let git = TaskGit::reopen_as_it_is(id, &registered.git_dir, &task.worktree, index)?;
        let left_out = history.worktree();
        let left_out = left_out.map(|config| LeftOut::new(config, history.placed.as_ref()));
        let now = by_hand::worktree_now(&git, &task.branch, &left_out.unwrap_or_default())?;
        Ok(WorktreeNow { push_waits, ..now })
    }
}

/// Whether Nook has begun to run `task` again by itself, and it still waits for its start.
fn waits_by_itself(task: &Task) -> bool {
    task.state.is_pending() && task.is_begun_by_nook()
}

/// Whether the task that is so `now` still waits for the start of the run for which it waited in
/// `before`, and nobody has begun another one.
fn is_same_wait(now: &Task, before: &Task) -> bool {
    now.run_event == before.run_event && waits_by_itself(now)
}

pub(super) fn log<T>(id: TaskId, noted: Result<T, Error>) {
    if let Err(error) = noted {
        let error = describe(&error);
        tracing::warn!(task = %id, error, "could not look for new commits");
    }
}

#[cfg(test)]
mod tests;
