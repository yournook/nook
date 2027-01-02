//! How the runs of GitHub Actions ended that a commit has, with or without a job.

use serde::Deserialize;

use super::{App, List, Nodes, in_words, is_of_actions};
use crate::records::pull_request::NotPassed;
use crate::repository::github::{name, nullable};

#[derive(Debug, Deserialize)]
pub(super) struct SuitesNode {
    commit: SuitesCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuitesCommit {
    oid: String,
    #[serde(deserialize_with = "nullable")]
    check_suites: Option<List<Suite>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    status: String,
    #[serde(deserialize_with = "nullable")]
    conclusion: Option<String>,
    #[serde(deserialize_with = "nullable")]
    app: Option<App>,
    #[serde(deserialize_with = "nullable")]
    workflow_run: Option<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    workflow: Workflow,
}

#[derive(Debug, Deserialize)]
struct Workflow {
    #[serde(deserialize_with = "name")]
    name: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Ended {
    pub(super) has_open: bool,
    pub(super) not_passed: Option<NotPassed>,
}

/// `head` is the last commit. What cannot be seen counts as open: a list that is cut, or one that
/// is behind the branch.
pub(super) fn ended(suites: Nodes<SuitesNode>, head: &str) -> Ended {
    let commit = suites.nodes.into_iter().next().map(|node| node.commit);
    let suites = { commit.filter(|commit| commit.oid == head) }.and_then(|it| it.check_suites);
    let Some(suites) = suites else {
        return Ended {
            has_open: true,
            not_passed: None,
        };
    };
    let mut is_cut = false;
    let mut suites = suites.entries(&mut is_cut);
    suites.retain(|suite| is_of_actions(suite.app.as_ref()));
    let has_open = is_cut || suites.iter().any(|suite| suite.status != "COMPLETED");

    // A later run of the same workflow is no proof, because it can have left out what this one was
    // to do. If a person runs this one again, it gets another end.
    let not_passed = suites.iter().find(|suite| !suite.has_passed());
    Ended {
        has_open,
        not_passed: not_passed.map(Suite::not_passed),
    }
}

impl Suite {
    /// Also if it has not ended.
    fn has_passed(&self) -> bool {
        self.status != "COMPLETED"
            || matches!(
                self.conclusion.as_deref(),
                Some("SUCCESS" | "NEUTRAL" | "SKIPPED")
            )
    }

    fn not_passed(&self) -> NotPassed {
        NotPassed {
            workflow: { self.workflow_run.as_ref() }.map(|run| run.workflow.name.clone()),
            ended: self.conclusion.as_deref().map(in_words),
        }
    }
}

#[cfg(test)]
mod tests;
