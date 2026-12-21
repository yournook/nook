//! Opening an issue from the note of a task.

use std::path::Path;
use std::sync::PoisonError;

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::event::IssueOpened;
#[cfg(doc)]
use crate::note_issue::NoteIssueError;
use crate::note_issue::{self, IssueDraft};
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
use crate::status::{self, TaskDetails};
use crate::store::EventStore;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

impl Scheduler {
    /// Drafts an issue from the note of `run` of a task, or from its last note without an
    /// issue. Asks nobody and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`NoteIssueError::NoNote`] if there is no such note,
    /// [`NoteIssueError::IssueOpenedAlready`] if it has an issue, [`Error::NoRemote`],
    /// [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if the project has no
    /// repository on GitHub, and the errors of the event store.
    ///
    /// # Panics
    ///
    /// Panics if drafting panics.
    pub async fn draft_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        run: Option<u32>,
    ) -> Result<IssueDraft, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.with_note(&project, id, |repo, _, details| {
                note_issue::draft(repo, details, run)
            })
        })
        .await
        .expect("drafting an issue does not panic")
    }

    /// Opens the issue that the user confirmed on GitHub, and records it with the task.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::draft_issue`] for the run of `confirmed`,
    /// [`NoteIssueError::MissingIssueTitle`] if its title is blank,
    /// [`NoteIssueError::IssueRepositoryChanged`] if the project pushes to another repository
    /// by now, and [`NoteIssueError::IssueNotOpened`] if GitHub did not open it.
    ///
    /// # Panics
    ///
    /// Panics if opening the issue panics.
    pub async fn open_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        confirmed: IssueDraft,
    ) -> Result<IssueOpened, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            // Two clients that confirm at once get one issue: the second sees the first.
            let _alone = note_issue::OPENING
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            this.with_note(&project, id, |repo, store, details| {
                note_issue::open(store, repo, &this.0.environment, details, &confirmed)
            })
        })
        .await
        .expect("opening an issue does not panic")
    }

    fn with_note<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        work: impl FnOnce(&Path, &mut EventStore, &TaskDetails) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let registry = Registry::load(&self.0.nook)?;
        let repo = registry.find_by_name(project)?.git_dir.clone();
        let mut store = self.open_store(project)?;
        let details = status::details(&store, &self.0.nook.task_logs(project, id), id)?;
        work(&repo, &mut store, &details)
    }
}
