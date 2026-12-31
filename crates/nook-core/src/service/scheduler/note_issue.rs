//! Opening an issue from the note of a task.

use std::path::Path;
use std::sync::PoisonError;

use nook_protocol::event::IssueOpened;

use super::Scheduler;
use crate::Error;
use crate::records::note_issue::{self, IssueDraft};
use crate::records::status::{self, TaskDetails};
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Drafts an issue from the note of `run` of a task, or from its last note without an
    /// issue. Asks nobody and changes nothing.
    pub async fn draft_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        run: Option<u32>,
    ) -> Result<IssueDraft, Error> {
        self.blocking(move |this| {
            this.with_note(&project, id, |repo, _, details| {
                note_issue::draft(repo, details, run)
            })
        })
        .await
    }

    pub async fn open_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        confirmed: IssueDraft,
    ) -> Result<IssueOpened, Error> {
        self.blocking(move |this| {
            // Two clients that confirm at once get one issue: the second sees the first.
            let _alone = note_issue::OPENING
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            this.with_note(&project, id, |repo, store, details| {
                note_issue::open(store, repo, &this.0.environment, details, &confirmed)
            })
        })
        .await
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
