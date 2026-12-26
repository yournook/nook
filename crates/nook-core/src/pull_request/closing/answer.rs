//! Asking GitHub for what the rules read, as a part of the request for the pull requests.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Deserialize;

use super::{AppliedRule, CloseRule, NotDropped, WONTFIX};
use crate::Error;
use crate::event::PullRequest;
use crate::github::{Answers, Failure, Part, is_member, nullable, unreadable};
use crate::issue::Issue;
use crate::issue::report::repository_of_issue;
use crate::pull_request::repository_with;
use crate::task::Task;

/// The name of the part.
const CLOSED: &str = "closed";

/// What the rules read about one closed pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) pull_request: u64,
    /// The issue that the task was made from, if it is in the same repository.
    pub(crate) issue: Option<u64>,
}

impl Asked {
    /// That for `task`, if it [waits for a rule](Task::waits_for_a_rule).
    pub(crate) fn of(task: &Task) -> Option<Self> {
        let pull_request = { task.pull_request.as_ref() }.filter(|_| task.waits_for_a_rule())?;
        let issue = { task.issue.as_ref() }.filter(|issue| is_issue_read(issue, pull_request));
        Some(Self {
            pull_request: pull_request.number,
            issue: issue.map(|issue| issue.number),
        })
    }
}

/// Whether a rule reads how `issue` was closed when `pull_request` is. The number says nothing
/// about an issue in another repository, and one that was renamed between the two looks like it.
#[must_use]
pub fn is_issue_read(issue: &Issue, pull_request: &PullRequest) -> bool {
    let same = repository_of_issue(issue).zip(repository_with(pull_request));
    same.is_some_and(|(issue, pull_request)| issue.eq_ignore_ascii_case(&pull_request))
}

/// What a rule says about a closed pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The task is dropped.
    Drop(AppliedRule),
    /// The rule would drop it, but a person has to decide.
    Ask(NotDropped),
}

impl Verdict {
    /// The rule that applies.
    pub(crate) fn rule(&self) -> &AppliedRule {
        match self {
            Self::Drop(rule) => rule,
            Self::Ask(left) => &left.rule,
        }
    }
}

/// Asks for the state, the labels, and the issues of `closed`. A pull request has at most 100
/// labels.
pub(crate) fn ask(closed: &[Asked]) -> Part<'static> {
    let mut fields = "nameWithOwner".to_owned();
    for asked in closed {
        let number = asked.pull_request;
        let _ = write!(
            fields,
            " pull{number}: pullRequest(number: {number}) {{ \
             state labels(first: 100) {{ nodes {{ name }} }} \
             timelineItems(last: 100, itemTypes: LABELED_EVENT) {{ nodes {{ \
             ... on LabeledEvent {{ label {{ name }} actor {{ __typename login }} }} }} }} }}"
        );
        // Two tasks can be from the same issue, and GraphQL takes the same field twice.
        if let Some(number) = asked.issue {
            let _ = write!(
                fields,
                " task{number}: issue(number: {number}) {{ \
                 number state stateReason authorAssociation author {{ login }} \
                 repository {{ nameWithOwner }} \
                 timelineItems(last: 1, itemTypes: CLOSED_EVENT) {{ nodes {{ \
                 ... on ClosedEvent {{ actor {{ __typename login }} }} }} }} }}"
            );
        }
    }
    Part {
        name: CLOSED,
        fields,
        fragments: "",
        // A login that must not read issues can still read the labels.
        may_lack: Failure::is_about_one_entry,
    }
}

/// What the rules say about pull requests, by the number of each. An error is about one rule and
/// one pull request, and says nothing about the others.
pub(crate) type Verdicts = Vec<(u64, Result<Verdict, Error>)>;

/// Reads what GitHub said to [`ask`]: what the rules say about each of `closed`. The label is the
/// first, because it is about this pull request alone. A rule that does not apply is missing.
pub(crate) fn read(answers: &mut Answers, closed: &[Asked]) -> Result<Verdicts, Error> {
    let said: Option<Closed> = answers.take(CLOSED)?;
    let Some(said) = said else {
        return Ok(Vec::new());
    };
    let mut verdicts = Vec::new();
    for asked in closed {
        let number = asked.pull_request;
        let pull = match said.pull(number) {
            // The answer about the state that Nook records can be missing while this one is there.
            Ok(Some(pull)) if pull.state == "CLOSED" => pull,
            Ok(_) => continue,
            Err(error) => {
                verdicts.push((number, Err(error)));
                continue;
            }
        };
        let label = pull.verdict(number).map(Ok);
        let issue = asked.issue.and_then(|issue| {
            let issue = said.issue(issue).transpose()?;
            issue.map(|issue| issue.verdict(number)).transpose()
        });
        verdicts.extend({ label.into_iter().chain(issue) }.map(|verdict| (number, verdict)));
    }
    Ok(verdicts)
}

#[derive(Debug, Deserialize)]
struct Closed {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    #[serde(flatten)]
    entries: HashMap<String, serde_json::Value>,
}

impl Closed {
    fn pull(&self, number: u64) -> Result<Option<ClosedPull>, Error> {
        self.entry(&format!("pull{number}"))
    }

    /// The issue `number`, unless it was moved: GitHub answers with the one in the other
    /// repository then.
    fn issue(&self, number: u64) -> Result<Option<ClosedIssue>, Error> {
        let issue: Option<ClosedIssue> = self.entry(&format!("task{number}"))?;
        Ok(issue.filter(|issue| {
            issue.number == number && issue.repository.name_with_owner == self.name_with_owner
        }))
    }

    /// The entry `name`, or `None` if GitHub does not have it any more.
    fn entry<T: for<'de> Deserialize<'de>>(&self, name: &str) -> Result<Option<T>, Error> {
        let entry = self.entries.get(name);
        let entry = entry.ok_or_else(|| unreadable(format!("it has no {name:?}")))?;
        Option::deserialize(entry).map_err(unreadable)
    }
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct Label {
    name: String,
}

impl Label {
    /// Whether it is [`WONTFIX`]. GitHub ignores the case.
    fn is_wontfix(&self) -> bool {
        self.name.eq_ignore_ascii_case(WONTFIX)
    }
}

/// Who did something. The account can be deleted.
#[derive(Debug, Deserialize)]
struct Actor {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedPull {
    state: String,
    #[serde(deserialize_with = "nullable")]
    labels: Option<Nodes<Label>>,
    timeline_items: Nodes<Labeled>,
}

#[derive(Debug, Deserialize)]
struct Labeled {
    label: Label,
    #[serde(deserialize_with = "nullable")]
    actor: Option<Actor>,
}

impl ClosedPull {
    /// Only who may change the repository can set a label, so everybody who did has the rights.
    fn verdict(self, pull_request: u64) -> Option<Verdict> {
        let labels = self.labels?.nodes;
        labels.iter().find(|label| label.is_wontfix())?;
        let mut set = self.timeline_items.nodes.into_iter().rev();
        let set = set.find(|set| set.label.is_wontfix());
        Some(Verdict::Drop(AppliedRule {
            pull_request,
            rule: CloseRule::Label,
            by: set.and_then(|set| set.actor).map(|actor| actor.login),
        }))
    }
}

#[derive(Debug, Deserialize)]
struct Repository {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedIssue {
    number: u64,
    state: String,
    /// Missing for an open issue, and for one that was closed before GitHub had reasons.
    #[serde(deserialize_with = "nullable")]
    state_reason: Option<String>,
    author_association: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<Author>,
    repository: Repository,
    timeline_items: Nodes<ClosedBy>,
}

#[derive(Debug, Deserialize)]
struct ClosedBy {
    #[serde(deserialize_with = "nullable")]
    actor: Option<Actor>,
}

impl ClosedIssue {
    fn verdict(self, pull_request: u64) -> Option<Verdict> {
        if self.state != "CLOSED" || self.state_reason.as_deref() != Some("NOT_PLANNED") {
            return None;
        }
        let closed_by =
            { self.timeline_items.nodes.into_iter().next_back() }.and_then(|closed| closed.actor);
        // GitHub says what somebody is to the repository only about the author of a text. Apart
        // from the author, only who may change the repository can close an issue.
        let why = match &closed_by {
            None => Some("GitHub does not say who closed it".to_owned()),
            Some(actor) if actor.kind != "User" => Some(format!("{} is not a person", actor.login)),
            Some(actor) => {
                let author = self.author.as_ref().map(|author| author.login.as_str());
                let is_author = author == Some(actor.login.as_str());
                (is_author && !is_member(&self.author_association)).then(|| {
                    let login = &actor.login;
                    format!("{login} wrote the issue and has no rights in the repository")
                })
            }
        };
        let rule = AppliedRule {
            pull_request,
            rule: CloseRule::IssueNotPlanned { issue: self.number },
            by: closed_by.map(|actor| actor.login),
        };
        Some(match why {
            Some(why) => Verdict::Ask(NotDropped { rule, why }),
            None => Verdict::Drop(rule),
        })
    }
}
