//! Reading the issues that a task can start from.

use super::Scheduler;
use crate::Error;
use crate::records::issue::{self, NamedIssue, OpenIssues};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    pub async fn open_issues(&self, project: ProjectName) -> Result<OpenIssues, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::open_issues(repo, &this.0.environment)
        })
        .await
    }

    /// Reads the issue `number` of the repository on GitHub that the project pushes to,
    /// whether it is open or closed.
    pub(crate) async fn named_issue(
        &self,
        project: ProjectName,
        number: u64,
    ) -> Result<NamedIssue, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::named_issue(repo, &this.0.environment, number)
        })
        .await
    }
}
