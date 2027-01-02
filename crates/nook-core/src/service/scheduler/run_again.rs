//! Each kind of run says in [`Again`] what it asks for, and [`Scheduler::run_again`] does the rest.

use std::path::{Path, PathBuf};

use nook_protocol::event::{Event, Origin, Retry, StateChanged, Update};
use nook_protocol::limit::GateLimit;

use super::by_hand::{Look, log};
use super::{Running, Scheduler, Short};
use crate::Error;
use crate::records::config::{Config, LoadedConfig, load_project};
use crate::records::hold::although;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::branch::ensure_at;
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::{Project, ProjectName, Registry};
use crate::repository::task_git::{TaskGit, worktree_gone};
use crate::run::by_hand::{self, ByHand};
use crate::run::commit::Comparison;
use crate::run::recheck;
use crate::run::recovery::ensure_over;
use crate::run::worktree::has_worktree;

pub(super) struct Again {
    pub(super) reason: String,
    pub(super) runs: Runs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoesOn {
    No,
    /// The conversation is gone, so the agent gets everything that the user asked for.
    Anew,
    /// It does. What happens if that is gone by then is not for this run to say.
    Yes,
    OrAnew,
}

pub(super) enum Runs {
    /// The agent starts with the first trigger, or waits in Queued with the second if it is held
    /// back.
    Agent(Retry, (Trigger, Trigger), GoesOn),
    /// Nothing holds back a conversation, because the user is waiting.
    Conversation(Retry),
    /// The gates that did not finish get these limits. Refused if the task is held back, because
    /// what was verified could change while it waited.
    Checks(Vec<GateLimit>),
    /// Refused like a recheck.
    Update(Update),
    /// The checks, on the commit that the branch has instead of the recorded one. Refused like a
    /// recheck.
    TakeOver(ByHand),
}

impl Runs {
    fn agent(&self) -> Option<&Retry> {
        match self {
            Self::Agent(retry, ..) | Self::Conversation(retry) => Some(retry),
            Self::Checks(_) | Self::Update(_) | Self::TakeOver(_) => None,
        }
    }
}

impl Scheduler {
    /// This is for a run that a person asked for, or a lead. `ask` is called again if it had to wait
    /// for the earlier run, and if something was recorded for the task before the run is: a person
    /// can add a text until then.
    pub(super) fn run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.ensure_git(&read.1.config)?;
        self.run_again_as_read(&read, (project, id), true, ask)
    }

    /// Like [`run_again`](Self::run_again), if nobody asked for the run or Git was looked at.
    pub(super) fn run_again_by_itself(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, (project, id), true, ask)
    }

    /// Fails with [`Error::RunNotOver`] instead of waiting for the earlier run, because others wait
    /// for this, and also if a process of that run [may still run](ensure_over): nobody is there
    /// who would see two agents in one worktree.
    pub(super) fn run_again_if_over(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, (project, id), false, ask)
    }

    /// `read` is as it was just read. `waits` is whether this waits for the earlier run. If not, it
    /// looks at what that left.
    ///
    /// `ask` is called while `running` is locked, so it must not wait for the runtime: the only
    /// thread of that can wait for the lock. It must not run Git either, because a disk that hangs
    /// would stop every project. So this [looks](Self::look_at_branch) which commits the branch has
    /// first, and `ask` finds them in the task. For the request of a person, that is recorded only
    /// with the run: a request that is refused changes nothing.
    ///
    /// If Git cannot tell which there are, only an agent for which a person asked starts.
    ///
    /// If a lead asks for a run of the agent, the run records that too: nobody has read what it asks
    /// for, and it can have written something in the worktree that counts as the work of the agent.
    fn run_again_as_read(
        &self,
        read: &(Project, LoadedConfig),
        (project, id): (&ProjectName, TaskId),
        waits: bool,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = read;
        let mut store = self.open_store(project)?;
        let ask_now = |store: &EventStore, look: Option<&Look>| {
            // Read first, so that whatever is newer than it is noticed below.
            let history = store.history(id)?;
            let mut task = store.task(id)?;
            if let Some(look) = look {
                task = look.show_in(task);
            }
            let again = ask(&task, &history, store, &loaded.config)?;
            Ok((task, history, again))
        };
        let look_and_ask = || {
            let base = Some(loaded.base_branch());
            let looked = if waits {
                self.look_at_branch(registered, base, id).map(Some)
            } else {
                // Otherwise what Nook had planned stays, and it would try that again and again.
                self.note_commits(registered, base, id).map(|_| None)
            };
            let asked = ask_now(&store, looked.as_ref().ok().and_then(Option::as_ref));
            let has_agent = { asked.as_ref() }.is_ok_and(|(.., it)| it.runs.agent().is_some());
            let look = match looked {
                Err(error) if waits && has_agent => {
                    log(id, Err::<(), _>(error));
                    None
                }
                looked => looked?,
            };
            Ok((asked?, look))
        };
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, ((mut task, history, mut again), look)) =
            self.lock_when_over(project, id, waits, look_and_ask)?;
        if !waits {
            ensure_over(&task, history.process_group.clone())?;
        }
        let index = self.0.nook.task_index(project, id);
        let (repo, of) = (&registered.git_dir, (&task, &history));
        // Found again when the run starts.
        ensure_holds(&store, repo, of, &again.runs, &loaded.config, index)?;

        let short = self.measure(registered, &loaded.config);
        let read = (read, &short);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Texts are taken only under `running` too, so none can come between this and the run.
        if store.history(id)?.as_of != history.as_of {
            let now;
            (task, now, again) = ask_now(&store, look.as_ref())?;
            if !waits && now.process_group != history.process_group {
                return Err(Error::other("another process was started for it meanwhile"));
            }
        }
        // They come with the change of the state, or not at all.
        let recorded = store.task(id)?;
        let mut found = look.map_or_else(Vec::new, |look| look.events(&recorded));
        if self.is_for_a_lead() && again.runs.agent().is_some() {
            found.extend(
                recorded
                    .hold_merge_because(Origin::Lead)
                    .map(Event::MergeHeld),
            );
        }
        let Again { reason, runs } = again;
        let change = |trigger, reason| StateChanged::new(task.state, trigger, reason);
        let task = match runs {
            Runs::Agent(retry, (starts, waits), goes_on) => {
                let talks = retry.interactive;
                let limits = running.limits(&loaded.config, &short);
                store.request_retry(id, found, &limits, talks, |hold| {
                    let change = match hold {
                        None => change(starts, although(&reason, short.disk())),
                        Some(hold) => {
                            let why = hold.why(&limits);
                            change(waits, format!("{reason}, which waits {why}"))
                        }
                    };
                    let resumes = matches!(goes_on, GoesOn::Yes | GoesOn::OrAnew);
                    let or_anew = matches!(goes_on, GoesOn::Anew | GoesOn::OrAnew);
                    Ok(change?.with_retry(retry).resuming(resumes, or_anew))
                })?
            }
            Runs::Conversation(retry) => {
                let reason = although(&reason, short.disk());
                let change = change(Trigger::Talk, reason)?.with_retry(retry);
                store.change_state_after(id, found, change)?
            }
            Runs::Checks(more_time) => {
                let change = change(Trigger::Recheck, reason)?.with_more_time(more_time);
                self.take_slot(running, &mut store, (project, id), read, (found, change))?
            }
            Runs::Update(update) => {
                found.push(Event::UpdatePrepared(Box::new(update)));
                let change = change(Trigger::Update, reason)?;
                self.take_slot(running, &mut store, (project, id), read, (found, change))?
            }
            Runs::TakeOver(taken) => {
                found.push(Event::CommitsTaken(Box::new(taken)));
                let change = change(Trigger::Recheck, reason)?;
                self.take_slot(running, &mut store, (project, id), read, (found, change))?
            }
        };
        Ok(self.start_requested(running, &mut store, project, read, task))
    }

    /// Whether the branch and the worktree are as the gates left them, before something is made for a
    /// run that nobody asked for. What a person committed is noted, as
    /// [`run_again_if_over`](Self::run_again_if_over) does.
    pub(super) fn ensure_unchanged(
        &self,
        (project, loaded): (&Project, &LoadedConfig),
        store: &EventStore,
        id: TaskId,
    ) -> Result<(), Error> {
        let look = || {
            self.note_commits(project, Some(loaded.base_branch()), id)?;
            Ok((store.task(id)?, store.history(id)?))
        };
        let (_lock, (task, history)) = self.lock_when_over(&project.name, id, false, look)?;
        let index = self.0.nook.task_index(&project.name, id);
        let (repo, of) = (&project.git_dir, (&task, &history));
        ensure_holds(
            store,
            repo,
            of,
            &Runs::Checks(Vec::new()),
            &loaded.config,
            index,
        )
    }

    fn take_slot(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        (project, id): (&ProjectName, TaskId),
        read: (&(Project, LoadedConfig), &Short),
        (events, change): (Vec<Event>, StateChanged),
    ) -> Result<Task, Error> {
        // Queued tasks have waited longer.
        self.fill(running, store, project, read)?;
        let ((_, loaded), short) = read;
        let limits = running.limits(&loaded.config, short);
        { store.change_state_in_slot(id, events, change, &limits) }
            .inspect_err(|error| self.note_refused(project, error))
    }
}

/// The branch and the worktree must have exactly what `runs` checks. For a run of the agent, the
/// worktree must be there.
fn ensure_holds(
    store: &EventStore,
    repo: &Path,
    (task, history): (&Task, &History),
    runs: &Runs,
    config: &Config,
    index: PathBuf,
) -> Result<(), Error> {
    let (id, branch) = (task.id, &task.branch);
    let worktree = history.worktree().unwrap_or(&config.worktree);
    let left_out = LeftOut::new(worktree, history.placed.as_ref());
    let done = match runs {
        Runs::Agent(..) | Runs::Conversation(_) => {
            return history.find_worktree(repo, task, index).map(drop);
        }
        Runs::TakeOver(found) => {
            let git = TaskGit::reopen(id, repo, &task.worktree, index)?;
            by_hand::ensure_all_committed(&git, branch, &found.commit, &left_out)?;
            // The run refuses it too, but the task would have lost its state by then.
            let start = history.base_commit.as_deref().unwrap_or_default();
            let (_, start) = Comparison::read(store, id, start, worktree)?.start(&git)?;
            return git.refuse_new_repositories(&start);
        }
        Runs::Checks(_) => "rechecked",
        Runs::Update(_) => "updated",
    };
    let (commit, _) = recheck::verified(id, history)?;
    ensure_at(repo, id, branch, commit, done)?;
    if !has_worktree(repo, task)? {
        return Err(worktree_gone(id, &task.worktree));
    }
    TaskGit::reopen(id, repo, &task.worktree, index)?.ensure_matches(commit, &left_out)
}
