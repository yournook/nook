//! What a client sends to read the issues of a repository.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;

/// Asks GitHub for the open issues of the repository. It answers
/// [`Response::OpenIssues`], or with what is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListIssues {
    /// The project of the repository.
    pub project: ProjectName,
}

impl ListIssues {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .open_issues(self.project)
            .await
            .map(Response::OpenIssues)
    }
}

/// Asks GitHub for one issue of the repository, open or closed, also if it is too old
/// for [`Request::ListIssues`]. It answers [`Response::Issue`], or with why there is
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadIssue {
    /// The project of the repository.
    pub project: ProjectName,
    /// The number of the issue.
    pub number: u64,
}

impl ReadIssue {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .named_issue(self.project, self.number)
            .await
            .map(Response::Issue)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{ListIssues, ReadIssue};
    use crate::issue::{Issue, NamedIssue, OpenIssue, OpenIssues};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};

    pub(crate) fn sample_issue() -> Issue {
        Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Fix it".to_owned(),
            body: "Now.".to_owned(),
        }
    }

    fn sample_open_issues() -> OpenIssues {
        OpenIssues {
            issues: vec![OpenIssue {
                issue: sample_issue(),
                labels: vec!["bug".to_owned()],
            }],
            has_more: true,
        }
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::ListIssues(ListIssues {
                    project: "app".parse().unwrap(),
                }),
                Request::ReadIssue(ReadIssue {
                    project: "app".parse().unwrap(),
                    number: 52,
                }),
            ],
            responses: vec![
                Response::OpenIssues(sample_open_issues()),
                Response::Issue(NamedIssue {
                    issue: sample_issue(),
                    is_closed: true,
                }),
            ],
            ..Samples::default()
        }
    }
}
