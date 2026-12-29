//! Asking the agent of a task to solve a conflict before the gates.
//!
//! The agent has just ended, and Nook found the conflict when it [took the base branch
//! in](super::take_in), or [another task](super::take_in_task). So the agent goes on in its
//! conversation, in a run of its own, with what `nook task fix` tells it ([`fix::to_solve`]). The task
//! goes from Verifying back to Running for that and keeps its slot, so it never queues for one again. While the agent works, Nook holds no lock of
//! the project and no turn of an exclusive gate: each step takes the lock for itself
//! ([`with_store`](super::with_store)) and gives it back, and only [`check::run`](crate::check::run)
//! waits for a turn, which begins after this has ended.
//!
//! The agent is asked at most once for each run that something else began. The change to Running is
//! what says that it was asked, together with the conflict in one transaction. So another daemon does
//! not ask again, and neither does a retry that Nook begins by itself after the agent failed
//! ([`History::was_asked_to_solve`](crate::task::history::History::was_asked_to_solve)).
//!
//! What the agent says about the conflict counts for nothing. Whether it is solved is read from the
//! commits when Nook commits what the agent left. If it is not, or if the agent could not be asked,
//! the gates run all the same, and the task needs a person.

use std::sync::Arc;

use super::move_branch::is_at;
use super::{Around, Before, TaskRun};
use crate::Error;
use crate::activity::Watch;
use crate::agent::{self, AgentRun};
use crate::commit::event::{CommitRecorded, DiffSummary};
use crate::config::LoadedConfig;
use crate::earlier::event::UpdateConflict;
use crate::error::describe;
use crate::event::{Event, Retry, StateChanged};
use crate::fix::{self, Fault};
use crate::operation::RefWatch;
use crate::refs;
use crate::resume;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

/// What there is to know before Nook asks the agent of a task.
#[derive(Debug)]
struct Now {
    /// Whether it was asked already, see [`History::was_asked_to_solve`].
    was_asked: bool,
    /// Whether the run ends because the daemon stops. If a person stops the task, the agent that was
    /// asked ends at once.
    ends: bool,
    /// Whether a person talks to it.
    talks: bool,
    /// Whether the branch still has the commit that conflicts.
    is_there: Result<bool, String>,
    /// Why it cannot go on in its conversation, if so.
    cannot_go_on: Option<String>,
}

/// Whether Nook asks the agent.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ask {
    Yes,
    /// It does not, and that says something new to a person if there is a reason.
    No(Option<String>),
}

impl Ask {
    fn of(now: Now) -> Self {
        if now.was_asked || now.ends {
            return Self::No(None);
        }
        if now.talks {
            return Self::No(Some("its run was a conversation with a person".to_owned()));
        }
        match now.is_there {
            Ok(true) => now
                .cannot_go_on
                .map_or(Self::Yes, |why| Self::No(Some(why))),
            Ok(false) => Self::No(Some("its branch has another commit by now".to_owned())),
            Err(why) => Self::No(Some(format!("nobody can tell where its branch is: {why}"))),
        }
    }
}

impl TaskRun<'_> {
    /// Records the `conflict` of the Verifying `task` with the base branch, and moves the task to
    /// Running if its agent is to solve that. Returns the task then, and `None` if the gates run now.
    pub(super) async fn ask_to_solve(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        git: &Arc<TaskGit>,
        mut conflict: UpdateConflict,
    ) -> Result<Option<Task>, Error> {
        let history = store.history(task.id)?;
        let may_ask = self.may_ask(&history, loaded, git, &conflict.commit);
        let asked = match may_ask.await {
            Ask::Yes => question(task, &history, loaded, &conflict).map_err(|it| describe(&it)),
            Ask::No(why) => {
                conflict.not_asked = why;
                store.record(task.id, Event::UpdateConflicted(Box::new(conflict)))?;
                return Ok(None);
            }
        };
        let why = match asked {
            Ok(change) => {
                let event = Event::UpdateConflicted(Box::new(conflict.clone()));
                match store.change_state_after(task.id, vec![event], change) {
                    Ok(task) => return Ok(Some(task)),
                    Err(Error::ProjectStopped { .. }) => "the project is stopped".to_owned(),
                    Err(error) => return Err(error),
                }
            }
            Err(why) => why,
        };
        conflict.not_asked = Some(why);
        store.record(task.id, Event::UpdateConflicted(Box::new(conflict)))?;
        Ok(None)
    }

    /// Whether Nook asks the agent of the task with `history` to solve a conflict of `commit`.
    pub(super) async fn may_ask(
        &self,
        history: &History,
        loaded: &LoadedConfig,
        git: &Arc<TaskGit>,
        commit: &str,
    ) -> Ask {
        Ask::of(Now {
            was_asked: history.was_asked_to_solve(),
            ends: self.supervisor.is_stopping(),
            talks: history.talks(),
            is_there: { is_at(git, commit.to_owned()).await }.map_err(|it| describe(&it)),
            cannot_go_on: self.why_not_go_on(history, loaded).await,
        })
    }

    /// Why the agent of the task with `history` cannot go on in its last conversation, if so.
    async fn why_not_go_on(&self, history: &History, loaded: &LoadedConfig) -> Option<String> {
        let agent = match resume::agent_of(history, &loaded.config) {
            Ok(agent) => agent,
            Err(error) => return Some(describe(&error)),
        };
        let Some(conversation) = history.conversation() else {
            return resume::check(None, agent, false).err();
        };
        let (accounts, environment) = (self.accounts, &self.environment);
        let gone = resume::is_gone(conversation, agent, accounts, environment, false).await?;
        Some(resume::without_question(&gone).to_owned())
    }

    /// Lets the agent of the Running `task`, which is asked for that, solve the conflict with the base
    /// branch, and commits what it leaves. `around` is that of the run before. Returns the commit, its
    /// changes, and what the repository was before the agent, or `None` if the task has ended.
    pub(super) async fn solve(
        &self,
        store: &mut EventStore,
        task: &Task,
        mut around: Around<'_>,
        watch: &Watch,
    ) -> Result<Option<Solved>, Error> {
        let history = Arc::new(store.history(task.id)?);
        around.history = &history;
        // The agent of the run before can have merged something newer itself. The commit finds that in
        // any case, but what this agent changes would be shown with it.
        if let Some(start) = &history.base_commit {
            around.base_commit = start;
        }
        let loaded = around.loaded;
        let logs = self.logs(task);
        watch.follow(logs.clone());
        // In time for the next look, also if the agent ends in another way.
        let look = self.conflicts.look_after(self.project, task.id, watch);
        let prompt = history.prompt();
        let run = AgentRun {
            task,
            project: self.project,
            repo: &self.git_dir,
            agent: loaded.config.agent(history.agent())?,
            prompt: prompt.as_deref(),
            conversation: history.goes_on_in(),
            // A new one would not know what the task is about.
            if_gone: None,
            anew_because: None,
            environment: &self.environment.of_task(task.id, self.project),
            accounts: self.accounts,
            logs: &logs,
            hooks: self.hooks,
            refs: &RefWatch::default(),
            during: None,
            watch,
            look: agent::LOOK,
        };
        let ended = Box::pin(self.run_agent(store, run, around, &mut None)).await?;
        let Some((ended, before)) = ended else {
            return Ok(None);
        };
        let refs = self.changed_refs(&ended, &before).await?;
        let task = refs::record(store, ended, refs)?;
        if task.state != TaskState::Verifying {
            return Ok(None);
        }
        let config = &loaded.config.worktree;
        let commit = self
            .commit(store, &task, around.base_commit, config, &before)
            .await?;
        drop(look);
        Ok(Some(Solved {
            task,
            commit,
            before,
            history,
        }))
    }
}

/// What the gates check after the agent was asked, also if it did not solve the conflict.
pub(super) struct Solved {
    pub(super) task: Task,
    pub(super) commit: (CommitRecorded, DiffSummary),
    pub(super) before: Before,
    /// What it was when the agent was asked.
    pub(super) history: Arc<History>,
}

/// The change with which the agent of `task` is asked to solve the `conflict`.
pub(super) fn question(
    task: &Task,
    history: &History,
    loaded: &LoadedConfig,
    conflict: &UpdateConflict,
) -> Result<StateChanged, Error> {
    let prompts = history.undelivered.prompts();
    let prompt = fix::to_solve(task.id, &task.branch, conflict, prompts)?;
    let base = conflict.whose();
    let reason = format!(
        "{}, so its agent is asked once to solve that before the gates",
        conflict.describe()
    );
    let change = StateChanged::new(TaskState::Verifying, Trigger::ConflictToSolve, reason)?;
    Ok(change.resuming(true, false).with_retry(Retry {
        prompt: Some(prompt),
        agent: resume::agent_of(history, &loaded.config)?.name.clone(),
        interactive: false,
        fix: vec![Fault::BaseConflict { base }],
    }))
}

#[cfg(test)]
mod tests;
