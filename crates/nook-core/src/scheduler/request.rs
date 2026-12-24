//! Creating a task, and the name of its branch.

use serde::{Deserialize, Serialize};

use super::Scheduler;
use crate::Error;
use crate::branch::{BranchName, known_names};
use crate::config::load_project;
use crate::dependency::Blocker;
use crate::event::TaskCreated;
use crate::hold::Hold;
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
    /// number after it if that name is taken.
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
    /// Fails if the prompt is blank and the agent works alone, once the scheduler is
    /// closed, if there is no such project, if the agent of a conversation cannot run
    /// interactively or would not get the prompt, and as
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
        let mut used = match branch {
            Some(_) => Vec::new(),
            None => known_names(&registered.git_dir)?,
        };
        let mut store = self.open_store(project)?;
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
        if branch.is_none() {
            used.extend(names_of_tasks(&store)?);
        }
        let (talks, prompt) = match work {
            Work::Prompt(prompt) => (false, Some(prompt)),
            Work::Conversation(prompt) => (true, prompt),
        };
        let blocked_by = by_label.map_or(&[][..], |by_label| &by_label.blocked_by);
        let limits = running.limits(&loaded.config);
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
                    Trigger::Run if talks => "a conversation needs no slot".to_owned(),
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
        Ok(self.start_requested(running, &mut store, project, &read, task))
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
mod tests {
    use std::fs;
    use std::sync::Arc;

    use nook_test_support::{TempHome, TestRepo};

    use super::{NewTask, Work};
    use crate::Error;
    use crate::issue::Issue;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::supervisor::Supervisor;
    use crate::task::{Task, TaskState};

    /// The project `app`, whose agent and gate do nothing.
    struct Fixture {
        repo: TestRepo,
        project: ProjectName,
        nook: NookDir,
        scheduler: Scheduler,
        _home: TempHome,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write_nook_toml(
                "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            );
            repo.commit("initial commit");
            home.register_project("app", repo.path());
            let nook = NookDir::new(home.nook_dir());
            let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
            Self {
                repo,
                project: "app".parse().unwrap(),
                scheduler: Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment),
                nook,
                _home: home,
            }
        }

        /// Starts a task from an issue with `title`, and waits for its end.
        async fn start(&self, branch: Option<&str>, title: &str) -> Result<Task, Error> {
            let new = NewTask {
                branch: branch.map(str::to_owned),
                issue: Some(Issue {
                    number: 52,
                    url: "https://github.com/yournook/app/issues/52".to_owned(),
                    title: title.to_owned(),
                    body: String::new(),
                }),
                ..NewTask::new(self.project.clone(), Work::Prompt(title.to_owned()))
            };
            let task = self.scheduler.request(new).await?;
            self.scheduler.wait(&self.project, task.id).await
        }

        /// The branch of a task whose name the user did not touch. It has started.
        #[track_caller]
        fn branch_of(&self, task: Result<Task, Error>) -> String {
            let task = task.unwrap();
            assert_eq!(task.state, TaskState::NeedsReview, "{task:?}");
            let worktrees = self.nook.worktrees(&self.project);
            assert_eq!(task.worktree, worktrees.join(&task.branch));
            assert!(task.worktree.join("nook.toml").exists(), "{task:?}");
            self.repo.git(&[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}", task.branch),
            ]);
            task.branch
        }
    }

    #[tokio::test]
    async fn a_task_from_an_issue_gets_a_free_name_whatever_has_the_one_from_the_title() {
        let fixture = Fixture::new();
        fixture.repo.git(&["branch", "Fix-Local"]);
        fixture.repo.git(&["branch", "fix/login"]);
        let on_origin = "refs/remotes/origin/fix-remote";
        fixture.repo.git(&["update-ref", on_origin, "HEAD"]);
        let left_over = fixture
            .nook
            .worktrees(&fixture.project)
            .join("fix-left-over");
        fs::create_dir_all(left_over).unwrap();
        for (title, branch) in [
            ("Fix the crash", "fix-the-crash"),
            ("Fix the crash!", "fix-the-crash-2"),
            ("Fix the crash?", "fix-the-crash-3"),
            ("Fix local", "fix-local-2"),
            ("Fix", "fix-2"),
            ("Fix remote", "fix-remote-2"),
            ("Fix left over", "fix-left-over-2"),
            ("直す", "issue-52"),
            ("直して", "issue-52-2"),
        ] {
            let task = fixture.start(None, title).await;
            assert_eq!(fixture.branch_of(task), branch, "{title:?}");
        }

        // The worktree of this one is `a-b`.
        fixture.start(Some("a/b"), "Other").await.unwrap();
        let task = fixture.start(None, "A b").await;
        assert_eq!(fixture.branch_of(task), "a-b-2");

        // Only the record of this one is left, but its branch may be on GitHub.
        let task = fixture.start(None, "Fix it").await.unwrap();
        let worktree = task.worktree.to_str().unwrap();
        fixture
            .repo
            .git(&["worktree", "remove", "--force", worktree]);
        fixture.repo.git(&["branch", "-D", "fix-it"]);
        let task = fixture.start(None, "Fix it").await;
        assert_eq!(fixture.branch_of(task), "fix-it-2");
    }

    #[tokio::test]
    async fn a_name_that_the_user_typed_is_taken_as_it_is_or_refused() {
        let fixture = Fixture::new();
        let task = fixture.start(Some("mine"), "Fix the crash").await.unwrap();
        assert_eq!(task.branch, "mine");
        let again = fixture.start(Some("mine"), "Fix the crash").await;
        assert_eq!(
            again.unwrap_err().to_string(),
            "the branch \"mine\" is already used by task 1"
        );
        let wrong = fixture.start(Some("a..b"), "Fix the crash").await;
        assert_eq!(
            wrong.unwrap_err().to_string(),
            "\"a..b\" is not a valid branch name"
        );
    }
}
