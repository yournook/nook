//! Creating a task, and the name of its branch.

use serde::{Deserialize, Serialize};

use super::Scheduler;
use crate::Error;
use crate::branch::{BranchName, known_names};
use crate::config::load_project;
use crate::dependency::Blocker;
use crate::event::TaskCreated;
use crate::hold::{self, Hold};
use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::project::{ProjectName, Registry};
#[cfg(doc)]
use crate::protocol::Request;
use crate::queue::Priority;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskTitle};
use crate::transition::Trigger;

/// What the agent of a new task is started for. In [`Request::Run`] it is the field
/// `prompt` or the field `conversation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "WorkFields")]
pub enum Work {
    /// To do what the user wrote on its own.
    Prompt(String),
    /// To talk to the user on a terminal, which [`Request::Attach`] gives access to,
    /// perhaps about what the user wrote first.
    Conversation(Option<String>),
}

/// The fields of [`Work`] as a request has them: exactly one of the two.
#[derive(Deserialize)]
struct WorkFields {
    prompt: Option<String>,
    /// There if the field is, also if it is `null`.
    #[serde(default, deserialize_with = "present")]
    conversation: Option<Talk>,
}

/// The field `conversation`: what the user wrote first, if anything.
#[derive(Deserialize)]
#[serde(transparent)]
struct Talk(Option<String>);

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Talk>, D::Error> {
    Talk::deserialize(deserializer).map(Some)
}

impl TryFrom<WorkFields> for Work {
    type Error = &'static str;

    fn try_from(fields: WorkFields) -> Result<Self, Self::Error> {
        match (fields.prompt, fields.conversation) {
            (Some(prompt), None) => Ok(Self::Prompt(prompt)),
            (None, Some(Talk(prompt))) => Ok(Self::Conversation(prompt)),
            (None, None) => Err("a task needs a `prompt` or a `conversation`"),
            (Some(_), Some(_)) => Err("a task has a `prompt` or a `conversation`, not both"),
        }
    }
}

/// What a client asks for when it creates a task, with [`Request::Run`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTask {
    /// The project to run the task in.
    pub project: ProjectName,
    /// The name of the branch to create. If it is missing, the branch is named after
    /// the title of the issue, or after the ID of the task if there is no issue, with a
    /// number after it if that name is taken. After the ID it is `nook/<id>`, or `nook-<id>`
    /// if a branch `nook` is in the way. A given name is refused if it cannot be next to a
    /// branch that is there, as `fix/login` next to `fix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The name of a configured agent, or the first one if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the task is expected to change. A change of another one makes its
    /// risk high, and it waits while a task runs that may change the same ones, see
    /// [`crate::hold`]. Neither is so if it is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    #[serde(flatten)]
    pub work: Work,
    /// The issue that the user started the task from, as they read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title of the pull request and the commits, or the first line of the prompt if
    /// missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    /// The tasks of the project that have to be done, which is Passed or Merged, before
    /// this one starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// How much the user wants it to start before others.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
}

impl NewTask {
    /// A task of `project` for `work`, with nothing else given.
    #[must_use]
    pub fn new(project: ProjectName, work: Work) -> Self {
        Self {
            project,
            branch: None,
            agent: None,
            scope: Vec::new(),
            work,
            issue: None,
            title: None,
            after: Vec::new(),
            priority: Priority::Normal,
        }
    }
}

/// What decided that the label of an issue makes a task.
pub(super) struct ByLabel {
    /// The last task of the issue, if it had one.
    pub(super) last_task: Option<TaskId>,
    /// The issues that block it.
    pub(super) blocked_by: Vec<Blocker>,
}

/// The last of `tasks` that was made from the issue `number`. The page of an issue changes
/// when its repository gets another name, so only the number tells.
pub(super) fn last_task_of(tasks: &[Task], number: u64) -> Option<&Task> {
    let is_of_it = |task: &&Task| task.issue.as_ref().is_some_and(|it| it.number == number);
    tasks.iter().rfind(is_of_it)
}

impl Scheduler {
    /// Creates the task `new`, and returns it without waiting for it: Waiting if a task
    /// that it needs is not done, Preparing if nothing else holds it back, and Queued
    /// otherwise.
    ///
    /// # Errors
    ///
    /// Fails if the prompt is blank and the agent works alone, if Git is too old, once the
    /// scheduler is closed, if there is no such project, if the agent of a conversation cannot run
    /// interactively or would not get the prompt, if the given branch cannot be next to another
    /// one of the repository, of `origin`, or of an open task, and as
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), [`BranchName::parse`], and
    /// [`EventStore::request_task`] do.
    pub async fn request(&self, new: NewTask) -> Result<Task, Error> {
        self.blocking(move |this| this.request_now(new, None)).await
    }

    /// Creates the task `new`. If the label of its issue makes it, `by_label` is what was
    /// known when that was decided.
    pub(super) fn request_now(
        &self,
        new: NewTask,
        by_label: Option<&ByLabel>,
    ) -> Result<Task, Error> {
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
        let agent = agent.name.clone();
        let branch = branch
            .map(|name| BranchName::parse(&registered.git_dir, &name))
            .transpose()?;
        let mut used = known_names(&registered.git_dir)?;
        // Every project waits for `running`, and this one can be on a disk that does not answer.
        let mut store = self.0.stores.create(project)?;
        let short = self.measure(registered, &loaded.config);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // The project may have been removed while the configuration was read. From
        // here on it cannot be.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // No other task is created while `running` is locked, so none takes the name, and
        // the issue gets no second task.
        if let (Some(ByLabel { last_task, .. }), Some(issue)) = (by_label, &issue) {
            let last = last_task_of(&store.tasks()?, issue.number).map(|task| task.id);
            if last != *last_task {
                return Err(Error::other(format!(
                    "issue #{} got another task meanwhile",
                    issue.number
                )));
            }
        }
        if let Some(branch) = &branch {
            // A branch of just this name can be gone when the task starts, or runs again.
            used.retain(|name| name != branch.as_str());
            if let Some(message) = clash(branch, &open_branches(&store.tasks()?), &used) {
                return Err(Error::other(message));
            }
        } else {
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
                let created =
                    TaskCreated::new(trigger, branch.as_str().to_owned(), worktree, reason)?;
                let created = TaskCreated {
                    by_label: by_label.is_some(),
                    priority,
                    ..created
                };
                let created = created
                    .with_agent(agent)
                    .with_issue(issue)
                    .with_title(title);
                Ok(TaskCreated { prompt, ..created })
            },
        )?;
        Ok(self.start_requested(running, &mut store, project, (&read, &short), task))
    }

    /// The name for the branch of the new task `id` if the user gave none: after its `issue`,
    /// or else after the ID, with a number after it if one in `used` or a directory is in the
    /// way.
    pub(super) fn free_branch(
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

/// The branches of those of `tasks` that are not closed, each with who uses it.
pub(super) fn open_branches<'a>(
    tasks: impl IntoIterator<Item = &'a Task>,
) -> Vec<(String, String)> {
    let open = tasks.into_iter().filter(|task| !task.state.is_closed());
    open.map(|task| (task.branch.clone(), format!("used by task {}", task.id)))
        .collect()
}

/// Why `branch`, which the user named, cannot be created next to the others, if it cannot: those
/// `of_tasks`, each with who uses it, and the `known` ones of the repository.
pub(super) fn clash(
    branch: &BranchName,
    of_tasks: &[(String, String)],
    known: &[String],
) -> Option<String> {
    let name = branch.as_str();
    let directory = branch.dir_name();
    // The worktrees of `fix/login` and `fix-login` would be the same directory.
    let of_task = of_tasks.iter().find(|(other, _)| {
        branch.excludes(other) || directory.eq_ignore_ascii_case(&other.replace('/', "-"))
    });
    let (other, taken) = of_task
        .map(|(other, by)| (other, by.as_str()))
        .or_else(|| {
            let other = known.iter().find(|other| branch.excludes(other));
            other.map(|other| (other, "in the repository"))
        })?;
    Some(if name == other {
        format!("the branch {name:?} is already {taken}")
    } else {
        format!("the branch {name:?} cannot be next to {other:?}, which is already {taken}")
    })
}

/// The names that the tasks of a project have taken: their branches and the directories of
/// their worktrees. The branch `fix/login` has the worktree `fix-login`.
///
/// Those of closed tasks are not used again, because their branches may still be on GitHub,
/// where a new one could not be pushed.
pub(super) fn names_of_tasks(store: &EventStore) -> Result<Vec<String>, Error> {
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
