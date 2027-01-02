//! The agent goes on in its conversation, in a run of its own. The task goes from Verifying back to
//! Running for that and keeps its slot. While the agent works, nook holds no lock of the project
//! and no turn of an exclusive gate.
//!
//! The agent is asked at most once for each run that something else began. The change to Running
//! says that it was asked, together with the conflict in one transaction. So another daemon does
//! not ask again, and neither does an automatic retry
//! ([`History::was_asked_to_solve`](crate::records::task::history::History::was_asked_to_solve)).
//!
//! What the agent says about the conflict counts for nothing, only the commits do.

use std::sync::Arc;

use nook_protocol::event::{Event, Retry, StateChanged};

use super::move_branch::is_at;
use super::{Around, Before, TaskRun};
use crate::Error;
use crate::records::activity::Watch;
use crate::records::config::LoadedConfig;
use crate::records::store::EventStore;
use crate::records::task::conversations::without_question;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::transition::Trigger;
use crate::repository::task_git::TaskGit;
use crate::run::agent::{self, AgentRun};
use crate::run::commit::event::{CommitRecorded, DiffSummary};
use crate::run::earlier::event::UpdateConflict;
use crate::run::fix::{self, Fault};
use crate::run::operation::RefWatch;
use crate::run::refs;
use crate::run::resume;
use crate::system::error::describe;

#[derive(Debug)]
struct Now {
    /// See [`History::was_asked_to_solve`].
    was_asked: bool,
    /// Whether the daemon stops. If a person stops the task, the agent that was asked ends at once.
    ends: bool,
    talks: bool,
    /// The branch still has the commit that conflicts.
    is_there: Result<bool, String>,
    cannot_go_on: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Ask {
    Yes,
    /// The agent is not asked, with the reason if that is news to a person.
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
    /// Returns the task if its agent is to solve the `conflict`, and `None` if the gates run now.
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

    async fn may_ask(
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
        Some(without_question(&gone).to_owned())
    }

    /// `around` is that of the run before. Returns also what the repository was before the agent,
    /// or `None` if the task has ended.
    pub(super) async fn solve(
        &self,
        store: &mut EventStore,
        task: &Task,
        mut around: Around<'_>,
        watch: &Watch,
    ) -> Result<Option<Solved>, Error> {
        let history = Arc::new(store.history(task.id)?);
        around.history = &history;
        // The agent of the run before can have merged something newer itself, which would be shown
        // with what this one changes.
        if let Some(start) = &history.base_commit {
            around.base_commit = start;
        }
        let loaded = around.loaded;
        let logs = self.logs(task);
        watch.follow(logs.clone());
        let prompt = history.prompt();
        let run = AgentRun {
            task,
            project: self.project,
            repo: &self.git_dir,
            place: Some(self.place()),
            agent: loaded.config.agent(history.agent())?,
            prompt: prompt.as_deref(),
            conversation: history.goes_on_in(),
            // A new conversation would not know the task.
            if_gone: None,
            anew_because: None,
            environment: &self.environment.of_task(task.id, self.project),
            accounts: self.accounts,
            logs: &logs,
            hooks: self.hooks,
            refs: &RefWatch::default(),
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
        Ok(Some(Solved {
            task,
            commit,
            before,
            history,
        }))
    }
}

/// What the gates check, also if the agent did not solve the conflict.
pub(super) struct Solved {
    pub(super) task: Task,
    pub(super) commit: (CommitRecorded, DiffSummary),
    pub(super) before: Before,
    /// What it was when the agent was asked.
    pub(super) history: Arc<History>,
}

fn question(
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
