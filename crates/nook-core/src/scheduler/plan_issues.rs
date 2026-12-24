//! Reading the issues that a person chose, before a task is made of each. What they are shown
//! is in [`plan`](crate::issue::plan).

use super::Scheduler;
use super::follow::{ask_for, was_given_up};
use super::request::last_task_of;
use crate::Error;
use crate::dependency::{Blocker, BlockerStatus};
use crate::github::{GitHub, is_member, repository_of};
use crate::issue::answer::{named, read_named};
use crate::issue::known::{IssueRef, KnownIssue, KnownIssueState, NAMED};
use crate::issue::plan::PlannedIssue;
use crate::project::{ProjectName, Registry};
use crate::task::TaskId;

impl Scheduler {
    /// Reads the open issues `numbers` of the repository on GitHub that the project pushes
    /// to, in the same order, with what blocks each of them.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if it has no repository on GitHub, if one of the
    /// issues is not open there, and if GitHub cannot be asked. A blocker that cannot be read
    /// is no error, and says so itself.
    pub async fn plan_issues(
        &self,
        project: ProjectName,
        numbers: Vec<u64>,
    ) -> Result<Vec<PlannedIssue>, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let repository = repository_of(&registry.find_by_name(&project)?.git_dir)?;
            let github = GitHub {
                environment: &this.0.environment,
                repository: &repository,
            };
            let mut open = Vec::new();
            for numbers in numbers.chunks(NAMED) {
                let mut answers = github.ask(&[named(numbers)])?;
                for (number, found) in read_named(&mut answers, &repository, numbers)? {
                    let found = found.filter(|issue| issue.state == KnownIssueState::Open);
                    let read = found.and_then(|known| Some((known.current()?, known)));
                    open.push(read.ok_or_else(|| {
                        Error::other(format!(
                            "GitHub shows no open issue #{number} in {repository}"
                        ))
                    })?);
                }
            }
            let tasks = this.open_store(&project)?.tasks()?;
            let task_of = |issue: &IssueRef| -> Option<TaskId> {
                let last = last_task_of(&tasks, issue.number);
                let last = last.filter(|task| issue.repository.is_none() && !was_given_up(task));
                last.map(|task| task.id)
            };
            let blockers = open.iter().flat_map(|(_, known)| known.blockers());
            let asked = ask_for(&github, None, blockers.filter(|it| task_of(it).is_none()));
            let blocker = |issue: &IssueRef| Blocker {
                issue: issue.clone(),
                status: match task_of(issue) {
                    Some(task) => BlockerStatus::Task { task },
                    None => asked[issue].clone(),
                },
            };
            let blocked_by = |known: &KnownIssue| known.blockers().map(blocker).collect();
            let plan = open.iter().map(|(issue, known)| PlannedIssue {
                issue: issue.clone(),
                author: known.author.clone(),
                is_by_member: is_member(&known.author_role),
                blocked_by: blocked_by(known),
            });
            Ok(plan.collect())
        })
        .await
    }
}
