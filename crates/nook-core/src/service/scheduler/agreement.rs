//! Agreeing to the text of an issue that somebody else wrote, see
//! [`agreement`](crate::records::issue::agreement). What follows from it is in `follow/label.rs`.

use super::Scheduler;
use crate::Error;
use crate::records::issue::Issue;
use crate::records::issue::agreement;
use crate::records::issue::agreement::{Agreement, AgreementPlan};
use crate::records::issue::answer::{named, read_named};
use crate::records::issue::known::KnownIssueState;
use crate::repository::github::{GitHub, repository_of};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Reads the open issue `number` of the repository on GitHub that the project pushes to,
    /// with whether a person has to agree to its text.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if it has no repository on GitHub, if that has no
    /// such open issue, and if GitHub cannot be asked.
    pub async fn plan_agreement(
        &self,
        project: ProjectName,
        number: u64,
    ) -> Result<AgreementPlan, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let repository = repository_of(&registry.find_by_name(&project)?.git_dir)?;
            let github = GitHub {
                environment: &this.0.environment,
                repository: &repository,
            };
            // It is read as the label is followed, so the two texts can be compared.
            let mut answers = github.ask(&[named(&[number])])?;
            let found = read_named(&mut answers, &repository, &[number])?;
            let open = { found.into_iter() }
                .filter_map(|(_, issue)| issue)
                .find(|issue| issue.state == KnownIssueState::Open);
            let read = open.and_then(|known| Some((known.current()?, known)));
            let (issue, known) = read.ok_or_else(|| {
                Error::other(format!(
                    "GitHub shows no open issue #{number} in {repository}"
                ))
            })?;
            let mut agreed = this.open_store(&project)?.agreed_issues()?;
            let agreed = agreed.remove(&number);
            let agreement = agreement::of(&known.author_role, &issue, agreed.as_ref());
            Ok(AgreementPlan {
                issue,
                author: known.author,
                agreement,
                agreed_before: agreed.filter(|_| agreement == Agreement::Outdated),
            })
        })
        .await
    }

    /// Records that a person has read `issue` and agrees that an agent gets its text. This
    /// takes the place of what they agreed to before about the issue. If the project follows
    /// the label, GitHub is asked at once.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if the event store fails.
    pub async fn agree_to_issue(&self, project: ProjectName, issue: Issue) -> Result<(), Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            // The issue comes before the task that is made from it.
            { this.0.stores.create(&project)? }.agree_to_issue(&issue)?;
            this.0.pushed.notify_one();
            Ok(())
        })
        .await
    }
}
