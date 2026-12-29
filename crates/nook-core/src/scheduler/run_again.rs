//! Another run of a task that has ended: a retry, a fix, a conversation, a recheck, or an update.
//! Each says in [`Again`] what it asks for, and [`Scheduler::run_again`] does the rest. A retry and a
//! resume can also take over [a run that waits already](super::retry_stop).

use std::path::{Path, PathBuf};

use super::by_hand::{Look, log};
use super::{Running, Scheduler, Short};
use crate::Error;
use crate::branch::ensure_at;
use crate::by_hand::{self, ByHand};
use crate::commit::Comparison;
use crate::config::{Config, LoadedConfig, load_project};
use crate::event::{Event, LeadActed, Retry, StateChanged, TakenConversation, Update};
use crate::hold::although;
use crate::limit::GateLimit;
use crate::prepared::made::LeftOut;
use crate::project::{Project, ProjectName, Registry};
use crate::pull_request::AppliedRule;
use crate::recheck;
use crate::recovery::ensure_over;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, worktree_gone};
use crate::transition::Trigger;
use crate::worktree::has_worktree;

/// Another run of a task that has ended.
pub(super) struct Again {
    pub(super) reason: String,
    pub(super) runs: Runs,
    /// The rule about a closed pull request that lets the agent run, if no person in Nook does. It
    /// is in the same event as the run.
    pub(super) rule: Option<Box<AppliedRule>>,
    /// What a lead did if it began the run by itself. It is recorded in the transaction of the run,
    /// and refuses that if it is not right anymore.
    pub(super) by_lead: Option<Box<LeadActed>>,
}

impl Again {
    /// Fails if it starts an agent that cannot read what the agents of `task` are to read.
    pub(super) fn ensure_reach(
        &self,
        project: &ProjectName,
        task: &Task,
        config: &Config,
    ) -> Result<(), Error> {
        let Some(retry) = self.runs.agent() else {
            return Ok(());
        };
        task.check_reach(project, config.agent(Some(&retry.agent))?)
    }
}

/// Whether an agent goes on in the conversation that it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoesOn {
    /// It starts a new one.
    No,
    /// It starts a new one, because the one that it had is gone, and gets everything that the
    /// user asked for.
    Anew,
    /// It does. What happens if that is gone by then is not for this run to say.
    Yes,
    /// It does, or it starts a new one if that is gone by then.
    OrAnew,
}

/// What runs again, and what happens if something [holds the task back](crate::hold).
pub(super) enum Runs {
    /// The agent, in the worktree of the task. It starts with the first trigger, and
    /// waits in Queued with the second if it is held back, and from there in Waiting
    /// if a task that it needs is not done.
    Agent(Retry, (Trigger, Trigger), GoesOn),
    /// The agent, in the automatic retry that the stop of those holds in the queue. It becomes the
    /// run of the person, who decided this about its conversation, and starts when it is its turn.
    HeldRetry(Retry, Option<TakenConversation>),
    /// The agent of a conversation, which nothing holds back, because the user is waiting.
    Conversation(Retry),
    /// The checks, on the commit that was checked, with these limits of the gates that
    /// did not finish. Refused if it is held back, because what was verified could
    /// change while the task waited.
    Checks(Vec<GateLimit>),
    /// The checks, on the commit that this makes of the one that was checked. Refused like a
    /// recheck.
    Update(Update),
    /// The checks, on the commit that the branch has instead of the recorded one. Refused like a
    /// recheck.
    TakeOver(ByHand),
}

impl Runs {
    /// What was asked of the agent, or `None` if only gates run.
    fn agent(&self) -> Option<&Retry> {
        match self {
            Self::Agent(retry, ..) | Self::HeldRetry(retry, _) | Self::Conversation(retry) => {
                Some(retry)
            }
            Self::Checks(_) | Self::Update(_) | Self::TakeOver(_) => None,
        }
    }
}

impl Scheduler {
    /// Starts or queues another run of a task that has ended, for which a person asked, as `ask`
    /// says, unless it refuses, names an agent that cannot read what the task is to read, or Git is
    /// too old. `ask` is called again if it had to wait for the earlier run, and if something was
    /// recorded for the task before the run is: a person can add a text until then.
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

    /// Like [`run_again_by_itself`](Self::run_again_by_itself), for a run that nobody asked for.
    /// It fails with [`Error::RunNotOver`] instead of waiting for the earlier run, because others wait
    /// for this, and also if a process of that run [may still run](ensure_over): nobody is there who
    /// would see two agents in one worktree.
    pub(super) fn run_again_if_over(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, (project, id), false, ask)
    }

    /// `read` is the project and its configuration, as they were just read. `waits` is whether this
    /// waits for the earlier run. If not, it looks at what that left.
    ///
    /// `ask` is called while `running` is locked, so it must not wait for the runtime: the only thread
    /// of that can wait for the lock. It must not run Git either, because a disk that hangs would
    /// stop every project. So this [looks](Self::look_at_branch) which commits the branch has before
    /// it is asked first, and `ask` finds them in the task. For the request of a person, that is
    /// recorded only with the run: a request that is refused changes nothing.
    ///
    /// If Git cannot tell which there are, only an agent for which a person asked starts.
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
            again.ensure_reach(project, &task, &loaded.config)?;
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
            // The system cannot be asked here, see above. What it said holds for the same group.
            if !waits && now.process_group != history.process_group {
                return Err(Error::other("another process was started for it meanwhile"));
            }
        }
        // They come with the change of the state, or not at all.
        let recorded = store.task(id)?;
        let mut found = look.map_or_else(Vec::new, |look| look.events(&recorded));
        found.extend(self.step_of_lead(project, again.by_lead.take())?);
        let Again {
            reason, runs, rule, ..
        } = again;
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
                    let mut change = change?.with_retry(retry).resuming(resumes, or_anew);
                    change.rule = rule;
                    Ok(change)
                })?
            }
            Runs::HeldRetry(retry, conversation) => {
                store.take_over_retry(id, retry, conversation)?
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

    /// Records the `events` and the `change` with which the gates of the task `id` begin, unless
    /// there is no slot for them.
    fn take_slot(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        (project, id): (&ProjectName, TaskId),
        read: (&(Project, LoadedConfig), &Short),
        (events, change): (Vec<Event>, StateChanged),
    ) -> Result<Task, Error> {
        // Queued tasks have waited longer, so they take free slots first.
        self.fill(running, store, project, read)?;
        let ((_, loaded), short) = read;
        let limits = running.limits(&loaded.config, short);
        { store.change_state_in_slot(id, events, change, &limits) }
            .inspect_err(|error| self.note_refused(project, error))
    }
}

/// Fails unless the branch and the worktree of `task` have exactly what `runs` checks, or, for a run
/// of the agent, unless the worktree is there.
fn ensure_holds(
    store: &EventStore,
    repo: &Path,
    (task, history): (&Task, &History),
    runs: &Runs,
    config: &Config,
    index: PathBuf,
) -> Result<(), Error> {
    let (id, branch) = (task.id, &task.branch);
    // What the agent may have changed in the worktree is compared here, and again when the run
    // starts.
    let worktree = history.worktree().unwrap_or(&config.worktree);
    let left_out = LeftOut::new(worktree, history.placed.as_ref());
    let done = match runs {
        Runs::Agent(..) | Runs::HeldRetry(..) | Runs::Conversation(_) => {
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
