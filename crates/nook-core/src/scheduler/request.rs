//! Creating a task, and the name of its branch.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::branch::{BranchName, known_names};
#[cfg(doc)]
use crate::config::ConfigError;
use crate::config::load_project;
use crate::event::TaskCreated;
use crate::issue::Issue;
use crate::pattern::PathPattern;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::{Task, TaskError, TaskTitle};
use crate::transition::Trigger;

/// What the agent of a new task is started for.
#[derive(Debug)]
pub(crate) enum Work {
    /// To do this on its own.
    Prompt(String),
    /// To talk to the user, perhaps about this first.
    Conversation(Option<String>),
}

/// What a client asks for when it creates a task.
#[derive(Debug)]
pub(crate) struct NewTask {
    /// The name of the branch to create. If it is missing, the branch is named after
    /// the issue, or after the ID of the task if there is none.
    pub(crate) branch: Option<String>,
    /// The name of a configured agent, or the first one if missing.
    pub(crate) agent: Option<String>,
    /// The files that the task is expected to change. Not judged if empty.
    pub(crate) scope: Vec<PathPattern>,
    pub(crate) work: Work,
    pub(crate) issue: Option<Issue>,
    pub(crate) title: Option<TaskTitle>,
}

impl Scheduler {
    /// Creates a task that asks an agent of `project` to do `prompt`, and
    /// returns it without waiting for it: Preparing if a slot is free, and
    /// Queued otherwise. `branch` is the name of the branch to create and
    /// defaults to [`BranchName::for_task`]. `agent` is the name of a configured
    /// agent and defaults to the first one. `scope` are the files that the task is
    /// expected to change, and empty if that is not to be judged.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::PromptEmpty`] if `prompt` is blank,
    /// [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] if there is no such project, and the errors
    /// of [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), [`BranchName::parse`] and
    /// [`EventStore::request_task`].
    ///
    /// # Panics
    ///
    /// Panics if creating the task panics.
    pub async fn request(
        &self,
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: String,
    ) -> Result<Task, Error> {
        self.request_new(
            project,
            NewTask {
                branch,
                agent,
                scope,
                work: Work::Prompt(prompt),
                issue: None,
                title: None,
            },
        )
        .await
    }

    /// Creates a task like [`Scheduler::request`], but with an agent that the user
    /// talks to on a terminal, which [`Scheduler::attach`] gives access to. The
    /// agent may start without a `prompt`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::request`] but the one about the prompt, [`ConfigError::NoInteractiveArgs`] if
    /// the agent cannot run interactively, and [`ConfigError::PromptNotPassed`] if it
    /// would not get the `prompt`.
    ///
    /// # Panics
    ///
    /// Panics if creating the task panics.
    pub async fn request_interactive(
        &self,
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: Option<String>,
    ) -> Result<Task, Error> {
        self.request_new(
            project,
            NewTask {
                branch,
                agent,
                scope,
                work: Work::Conversation(prompt),
                issue: None,
                title: None,
            },
        )
        .await
    }

    /// Creates the task `new`, as [`Scheduler::request`] and
    /// [`Scheduler::request_interactive`] do.
    pub(crate) async fn request_new(
        &self,
        project: ProjectName,
        new: NewTask,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.request_now(&project, new))
            .await
            .expect("creating a task does not panic")
    }

    fn request_now(&self, project: &ProjectName, new: NewTask) -> Result<Task, Error> {
        let NewTask {
            branch,
            agent,
            scope,
            work,
            issue,
            title,
        } = new;
        if matches!(&work, Work::Prompt(prompt) if prompt.trim().is_empty()) {
            return Err(TaskError::PromptEmpty.into());
        }
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let agent = loaded.config.agent(agent.as_deref())?;
        if let Work::Conversation(prompt) = &work {
            agent.check_interactive(prompt.is_some())?;
        }
        let agent = agent.name.clone();
        let branch = branch
            .map(|name| BranchName::parse(&registered.git_dir, &name))
            .transpose()?;
        let from_issue = match &issue {
            Some(issue) if branch.is_none() => {
                let used = known_names(&registered.git_dir)?;
                Some((BranchName::for_issue(issue), used))
            }
            _ => None,
        };
        let mut store = self.open_store(project)?;
        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read. From
        // here on it cannot be.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // No other task is created while `running` is locked, so none takes the name.
        let branch = match from_issue {
            Some((name, used)) => Some(self.free_name(project, &store, name, used)?),
            None => branch,
        };
        let task = store.request_task(limit, |id, trigger| {
            let branch = branch.unwrap_or_else(|| BranchName::for_task(id));
            let reason = match trigger {
                Trigger::Run => "a slot was free".to_owned(),
                _ => format!("waiting for one of {limit} slots"),
            };
            let worktree = self.0.nook.task_worktree(project, &branch);
            let created = TaskCreated::new(trigger, branch.as_str().to_owned(), worktree, reason)?
                .with_agent(agent)
                .with_scope(scope)
                .with_issue(issue)
                .with_title(title);
            Ok(match work {
                Work::Prompt(prompt) => created.with_prompt(prompt),
                Work::Conversation(Some(prompt)) => created.with_prompt(prompt).interactive(),
                Work::Conversation(None) => created.interactive(),
            })
        })?;
        Ok(self.start_requested(running, &mut store, project, limit, task))
    }

    /// `name`, with a number after it if a branch in `used`, a task of `project`, or a
    /// worktree has it.
    ///
    /// The names of closed tasks are not used again, because their branches may still
    /// be on GitHub, where a new one could not be pushed.
    fn free_name(
        &self,
        project: &ProjectName,
        store: &EventStore,
        name: BranchName,
        mut used: Vec<String>,
    ) -> Result<BranchName, Error> {
        for task in store.tasks()? {
            // The branch `fix/login` has the worktree `fix-login`.
            let directory = task.worktree.file_name();
            used.extend(directory.map(|name| name.to_string_lossy().into_owned()));
            used.push(task.branch);
        }
        Ok(name.first_free(&used, |name| {
            let worktree = self.0.nook.task_worktree(project, name);
            worktree.symlink_metadata().is_ok()
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use nook_test_support::{TempHome, TestRepo};

    use super::{NewTask, Work};
    use crate::Error;
    use crate::branch::BranchError;
    use crate::issue::Issue;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::supervisor::Supervisor;
    use crate::task::{Task, TaskState};
    use crate::worktree::WorktreeError;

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
                agent: None,
                scope: Vec::new(),
                work: Work::Prompt(title.to_owned()),
                issue: Some(Issue {
                    number: 52,
                    url: "https://github.com/yournook/app/issues/52".to_owned(),
                    title: title.to_owned(),
                    body: String::new(),
                }),
                title: None,
            };
            let project = self.project.clone();
            let task = self.scheduler.request_new(project, new).await?;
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
        assert!(
            matches!(
                again,
                Err(Error::Worktree(WorktreeError::BranchInUse { .. }))
            ),
            "{again:?}"
        );
        let wrong = fixture.start(Some("a..b"), "Fix the crash").await;
        assert!(
            matches!(
                wrong,
                Err(Error::Branch(BranchError::InvalidBranchName { .. }))
            ),
            "{wrong:?}"
        );
    }
}
