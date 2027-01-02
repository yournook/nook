use nook_protocol::event::{Event, Origin, PullRequest};

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::pull_request::{Plan, Push, Target};
use crate::records::status::{self, TaskDetails};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;

/// Keeps other requests from pushing a task until it is dropped.
pub(super) struct Pushing<'a> {
    scheduler: &'a Scheduler,
    key: (ProjectName, TaskId),
    /// Whether the tasks to push are looked for again once it is dropped. If something else has to
    /// happen first, the same task would be found again without end.
    pub(super) looks_again: bool,
}

impl<'a> Pushing<'a> {
    pub(super) fn new(
        scheduler: &'a Scheduler,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<Self, Error> {
        let key = (project.clone(), id);
        let mut running = scheduler.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        if !running.pushing.insert(key.clone()) {
            return Err(Error::PushInProgress { id });
        }
        Ok(Self {
            scheduler,
            key,
            looks_again: true,
        })
    }
}

impl Drop for Pushing<'_> {
    fn drop(&mut self) {
        if let Some(running) = self.scheduler.running().as_mut() {
            running.pushing.remove(&self.key);
        }
        if self.looks_again {
            // The task may have passed again meanwhile.
            self.scheduler.0.to_push.notify_one();
        }
    }
}

impl Scheduler {
    /// Asks GitHub and changes nothing there. If a person had the commit merged already, Nook
    /// follows that pull request from then on.
    pub async fn plan_pull_request(&self, project: ProjectName, id: TaskId) -> Result<Plan, Error> {
        self.blocking(move |this| {
            this.follow_if_merged(this.with_push(&project, id, |push, store, details| {
                push.plan(store, details)
            }))
        })
        .await
    }

    /// Pushes the commit that the gates ran on, and opens a pull request unless the branch has an
    /// open one. The user has confirmed `target`.
    ///
    /// After an error it can be asked for again: nothing is pushed or opened twice.
    pub async fn open_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        target: Target,
        title: String,
        draft: bool,
    ) -> Result<(Task, PullRequest), Error> {
        self.blocking(move |this| {
            let opened = {
                let _pushing = Pushing::new(this, &project, id)?;
                if this.is_for_a_lead() {
                    this.hold_for_title(&project, id, &title)?;
                }
                this.follow_if_merged(this.with_push(&project, id, |push, store, details| {
                    push.open(store, details, &target, &title, draft)
                }))?
            };
            this.0.pushed.notify_one();
            Ok(opened)
        })
        .await
    }

    /// The title gets into the message of the merge. This is before GitHub gets it, so that it is
    /// certain. One that is open keeps its title.
    fn hold_for_title(&self, project: &ProjectName, id: TaskId, title: &str) -> Result<(), Error> {
        let hold = |task: &Task| {
            let known = task.pull_request.as_ref().map(|it| it.title.as_str());
            let is_known = title == task.title() || known == Some(title);
            let hold = task.hold_merge_because(Origin::Lead).filter(|_| !is_known);
            Ok(hold.map(Event::MergeHeld))
        };
        self.open_store(project)?.record_checked(id, hold).map(drop)
    }

    pub(super) fn with_push<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        work: impl FnOnce(&Push<'_>, &mut EventStore, &TaskDetails) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let repo = &registered.git_dir;
        let push = Push {
            id,
            repo,
            lock: &self.0.nook.project_lock(project),
            base: loaded.base_branch(),
            environment: &self.0.environment,
        };
        let mut store = self.open_store(project)?;
        let details = status::details(&store, &self.0.nook.task_logs(project, id), id)?;
        work(&push, &mut store, &details)
    }

    /// Whoever hears of the merge closes the task. Until then, a clean by the person would not
    /// count as a merge, so GitHub is asked at once.
    fn follow_if_merged<T>(&self, pushed: Result<T, Error>) -> Result<T, Error> {
        if matches!(pushed, Err(Error::MergedAlready { .. })) {
            self.0.pushed.notify_one();
        }
        pushed
    }
}
