use nook_protocol::dependency::Blocker;
use nook_protocol::event::{StartedBy, TaskCreated};

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::hold::{self, Hold};
use crate::records::issue::Issue;
use crate::records::prompt::ensure_fits;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::branch;
use crate::repository::branch::{BranchName, known_names};
use crate::repository::project::{ProjectName, Registry};

pub use nook_protocol::scheduler::request::*;

pub(super) enum Source {
    AskedBy(StartedBy),
    Label(ByLabel),
}

impl Source {
    fn parts(&self) -> (Option<&ByLabel>, Option<StartedBy>) {
        match self {
            Self::AskedBy(who) => (None, Some(*who)),
            Self::Label(by_label) => (Some(by_label), None),
        }
    }
}

pub(super) struct ByLabel {
    pub(super) last_task: Option<TaskId>,
    pub(super) blocked_by: Vec<Blocker>,
}

/// The page of an issue changes when its repository gets another name, so only the number tells.
pub(super) fn last_task_of(tasks: &[Task], number: u64) -> Option<&Task> {
    let is_of_it = |task: &&Task| task.issue.as_ref().is_some_and(|it| it.number == number);
    tasks.iter().rfind(is_of_it)
}

impl Scheduler {
    /// For a person. Returns without waiting for the end of the task.
    pub async fn request(&self, new: NewTask) -> Result<Task, Error> {
        self.request_for(StartedBy::Person, new).await
    }

    /// Returns without waiting for the end of the task.
    pub(crate) async fn request_for(&self, who: StartedBy, new: NewTask) -> Result<Task, Error> {
        self.blocking(move |this| this.request_now(new, &Source::AskedBy(who)))
            .await
    }

    pub(super) fn request_now(&self, new: NewTask, source: &Source) -> Result<Task, Error> {
        let (by_label, started_by) = source.parts();
        let NewTask {
            project,
            branch,
            agent,
            scope,
            work,
            issue,
            title,
            mut after,
            priority,
        } = new;
        after.sort_unstable();
        after.dedup();
        let project = &project;
        if matches!(&work, Work::Prompt(prompt) if prompt.trim().is_empty()) {
            return Err(Error::other("the prompt is empty"));
        }
        if let Work::Prompt(prompt) | Work::Conversation(Some(prompt)) = &work {
            ensure_fits([], prompt)?;
        }
        let read = load_project(&self.0.nook, project)?;
        let (registered, loaded) = &read;
        // For the label, Git was looked at once for all issues.
        if by_label.is_none() {
            self.ensure_git(&loaded.config)?;
        }
        let agent = match by_label {
            Some(_) => loaded.config.agent_for_issues()?,
            None => loaded.config.agent(agent.as_deref())?,
        };
        if let Work::Conversation(prompt) = &work {
            agent.check_interactive(prompt.is_some())?;
        }
        let branch = branch
            .map(|name| branch::parse(&registered.git_dir, &name))
            .transpose()?;
        let mut used = match branch {
            Some(_) => Vec::new(),
            None => known_names(&registered.git_dir)?,
        };
        // Every project waits for `running`, and this one can be on a disk that does not answer.
        let mut store = self.0.stores.create(project)?;
        let short = self.measure(registered, &loaded.config);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // The project may have been removed meanwhile. From here on it cannot be.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // `running` is locked, so no other task takes the name, and the issue gets no second task.
        if let (Some(ByLabel { last_task, .. }), Some(issue)) = (by_label, &issue) {
            let last = last_task_of(&store.tasks()?, issue.number).map(|task| task.id);
            if last != *last_task {
                return Err(Error::other(format!(
                    "issue #{} got another task meanwhile",
                    issue.number
                )));
            }
        }
        if branch.is_none() {
            used.extend(names_of_tasks(&store)?);
        }
        let (talks, prompt) = match work {
            Work::Prompt(prompt) => (false, Some(prompt)),
            Work::Conversation(prompt) => (true, prompt),
        };
        let blocked_by = by_label.map_or(&[][..], |by_label| &by_label.blocked_by);
        let limits = running.limits(&loaded.config, &short);
        let task = store.request_blocked_task(
            &limits,
            talks,
            &after,
            blocked_by,
            &scope,
            |id, trigger, hold| {
                let branch =
                    branch.unwrap_or_else(|| self.free_branch(project, id, issue.as_ref(), &used));
                let reason = match trigger {
                    Trigger::RunWaiting if !blocked_by.is_empty() => {
                        "its issue is blocked".to_owned()
                    }
                    Trigger::RunWaiting => "a task that it needs is not done".to_owned(),
                    Trigger::Run if talks => {
                        hold::although("a conversation needs no slot", short.disk())
                    }
                    Trigger::Run => "a slot was free".to_owned(),
                    _ => format!("waiting {}", hold.unwrap_or(Hold::Others).why(&limits)),
                };
                let worktree = self.0.nook.task_worktree(project, &branch);
                let created = TaskCreated {
                    by_label: by_label.is_some(),
                    started_by,
                    priority,
                    ..TaskCreated::new(trigger, branch.as_str().to_owned(), worktree, reason)?
                };
                let created = created
                    .with_agent(agent.name.clone())
                    .with_issue(issue)
                    .with_title(title);
                Ok(TaskCreated { prompt, ..created })
            },
        )?;
        Ok(self.start_requested(running, &mut store, project, (&read, &short), task))
    }

    /// The name is after its `issue`, or else after the ID, with a number after it if one in `used`
    /// or a directory is in the way.
    fn free_branch(
        &self,
        project: &ProjectName,
        id: TaskId,
        issue: Option<&Issue>,
        used: &[String],
    ) -> BranchName {
        let name = issue.map_or_else(|| BranchName::for_task(id), BranchName::for_issue);
        name.first_free(used, |name| {
            let worktree = self.0.nook.task_worktree(project, name);
            worktree.symlink_metadata().is_ok()
        })
    }
}

/// These are the branches and the directories of the worktrees: `fix/login` has the worktree
/// `fix-login`.
///
/// Those of closed tasks are not used again, because their branches may still be on GitHub, where a
/// new one could not be pushed.
fn names_of_tasks(store: &EventStore) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for task in store.tasks()? {
        let directory = task.worktree.file_name();
        names.extend(directory.map(|name| name.to_string_lossy().into_owned()));
        names.push(task.branch);
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
