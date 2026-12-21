//! Reading the issues that a task can start from.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
#[cfg(doc)]
use crate::issue::IssueError;
use crate::issue::{self, NamedIssue, OpenIssues};
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};

impl Scheduler {
    /// Lists the open issues of the repository on GitHub that the project pushes to.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project,
    /// [`Error::NoRemote`], [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if it
    /// has no repository on GitHub, and [`Error::GitHubCliMissing`],
    /// [`Error::GitHubLoginMissing`], [`Error::NoAccessToRepository`], and
    /// [`Error::GitHub`] if GitHub cannot be asked.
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
    /// Returns [`IssueError::IssueNotFound`], [`IssueError::NotAnIssue`] if `number` is one of a
    /// pull request, [`IssueError::IssueMoved`], and the errors of [`Scheduler::open_issues`].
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
