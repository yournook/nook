//! Reading the issues that a task can start from.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::issue::{self, NamedIssue, OpenIssues};
use crate::project::{ProjectName, Registry};

impl Scheduler {
    /// Lists the open issues of the repository on GitHub that the project pushes to.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if it has no repository on GitHub, and if
    /// GitHub cannot be asked.
    ///
    /// # Panics
    ///
    /// Panics if listing the issues panics.
    pub async fn open_issues(&self, project: ProjectName) -> Result<OpenIssues, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::open_issues(repo, &this.0.environment)
        })
        .await
        .expect("listing the issues does not panic")
    }

    /// Reads the issue `number` of the repository on GitHub that the project pushes to,
    /// whether it is open or closed.
    ///
    /// # Errors
    ///
    /// Fails if there is no such issue, if `number` is one of a pull request, if the
    /// issue was moved to another repository, and as [`Scheduler::open_issues`] does.
    ///
    /// # Panics
    ///
    /// Panics if reading the issue panics.
    pub async fn named_issue(
        &self,
        project: ProjectName,
        number: u64,
    ) -> Result<NamedIssue, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::named_issue(repo, &this.0.environment, number)
        })
        .await
        .expect("reading an issue does not panic")
    }
}
