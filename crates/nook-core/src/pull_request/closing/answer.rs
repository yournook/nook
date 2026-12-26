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
fn is_issue_read(issue: &Issue, pull_request: &PullRequest) -> bool {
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
                 ... on ClosedEvent {{ stateReason actor {{ __typename login }} }} }} }} }}"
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

/// What GitHub said about one pull request that was closed when Nook asked last.
#[derive(Debug)]
pub(crate) enum Heard {
    /// It is still closed. The rules say this about it, the label first, because it is about this
    /// pull request alone. A rule that does not apply is missing, and an error is about what one
    /// rule needs.
    Closed(Vec<Result<Verdict, Error>>),
    /// It is open again or was merged.
    Changed,
}

/// Reads what GitHub said to [`ask`] about each of `closed`, in the same order. What it could not
/// read about one of them says nothing about the others.
pub(crate) fn read(
    answers: &mut Answers,
    closed: &[Asked],
) -> Result<Vec<Result<Heard, Error>>, Error> {
    let said: Option<Closed> = answers.take(CLOSED)?;
    let said = said.ok_or_else(|| unreadable("it has no repository"))?;
    let heard = closed.iter().map(|&asked| said.about(answers, asked));
    Ok(heard.collect())
}

#[derive(Debug, Deserialize)]
struct Closed {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    #[serde(flatten)]
    entries: HashMap<String, serde_json::Value>,
}

impl Closed {
    fn about(&self, answers: &Answers, asked: Asked) -> Result<Heard, Error> {
        let number = asked.pull_request;
        let pull: ClosedPull = self.entry(answers, &format!("pull{number}"))?;
        if pull.state != State::Closed {
            return Ok(Heard::Changed);
        }
        let label = pull.verdict(number).map(Ok);
        let issue = { asked.issue }.and_then(|issue| {
            let issue = self.issue(answers, issue).transpose()?;
            issue.map(|issue| issue.verdict(number)).transpose()
        });
        Ok(Heard::Closed(label.into_iter().chain(issue).collect()))
    }

    /// The issue `number`, unless it was moved: GitHub answers with the one in the other
    /// repository then.
    fn issue(&self, answers: &Answers, number: u64) -> Result<Option<ClosedIssue>, Error> {
        let issue: ClosedIssue = self.entry(answers, &format!("task{number}"))?;
        let is_it =
            issue.number == number && issue.repository.name_with_owner == self.name_with_owner;
        Ok(is_it.then_some(issue))
    }

    /// The entry `name`, if GitHub could read all of it. It sends `null` for what it could not
    /// read, or leaves it out of a list, which must not look as if there was nothing.
    fn entry<T: for<'de> Deserialize<'de>>(
        &self,
        answers: &Answers,
        name: &str,
    ) -> Result<T, Error> {
        answers.ensure_whole(CLOSED, name)?;
        let entry = self.entries.get(name);
        let entry = entry.ok_or_else(|| unreadable(format!("it has no {name:?}")))?;
        T::deserialize(entry).map_err(unreadable)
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

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum State {
    Open,
    Closed,
    Merged,
}

/// GitHub may send `null` for the labels, and does not say what that means. So it is no answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedPull {
    state: State,
    labels: Nodes<Label>,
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
        { self.labels.nodes.iter() }.find(|label| label.is_wontfix())?;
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

/// The act of closing the issue.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedBy {
    #[serde(deserialize_with = "nullable")]
    state_reason: Option<String>,
    #[serde(deserialize_with = "nullable")]
    actor: Option<Actor>,
}

/// That an issue is not planned, as the reason why it was closed.
const NOT_PLANNED: &str = "NOT_PLANNED";

/// `reason` in the words of a person.
fn in_words(reason: &str) -> String {
    reason.to_ascii_lowercase().replace('_', " ")
}

impl ClosedIssue {
    fn verdict(self, pull_request: u64) -> Option<Verdict> {
        if self.state != "CLOSED" {
            return None;
        }
        let closed = self.timeline_items.nodes.into_iter().next_back();
        let (then, closed_by) = closed.map_or((None, None), |it| (Some(it.state_reason), it.actor));
        // The reason can change afterwards, and GitHub does not say by whom. So it counts for who
        // closed the issue only if that act has it too.
        let (then, now) = (
            then.as_ref().map(Option::as_deref),
            self.state_reason.as_deref(),
        );
        let differs = match (then, now) {
            (Some(Some(NOT_PLANNED)) | None, Some(NOT_PLANNED)) => None,
            (Some(Some(then)), Some(NOT_PLANNED)) => Some(format!(
                "it was closed as {} at first, and GitHub does not say who changed that",
                in_words(then)
            )),
            (Some(None), Some(NOT_PLANNED)) => {
                Some("GitHub does not say whether that was the reason at first".to_owned())
            }
            (Some(Some(NOT_PLANNED)), Some(now)) => Some(format!(
                "GitHub says now that it was closed as {}",
                in_words(now)
            )),
            (Some(Some(NOT_PLANNED)), None) => {
                Some("GitHub does not say whether that is still the reason".to_owned())
            }
            _ => return None,
        };
        // Who closed it for another reason did not close it as not planned.
        let closed_by = closed_by.filter(|_| then == Some(Some(NOT_PLANNED)));
        // GitHub says what somebody is to the repository only about the author of a text. Apart
        // from the author, only who may change the repository can close an issue.
        let why = match &closed_by {
            _ if differs.is_some() => differs,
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
            Some(why) => Verdict::Ask(NotDropped {
                rule,
                why,
                refused: false,
            }),
            None => Verdict::Drop(rule),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{ClosedIssue, Verdict};

    /// What the rule says about an issue that was closed as `events` say, and is as `now` says.
    /// `None` is nothing, and otherwise it is why a person decides, or nothing if the task is
    /// dropped.
    fn verdict(events: &[Value], now: (&str, Option<&str>)) -> Option<String> {
        let (state, reason) = now;
        let issue = json!({
            "number": 52, "state": state, "stateReason": reason,
            "authorAssociation": "MEMBER", "author": { "login": "mika" },
            "repository": { "nameWithOwner": "yournook/app" },
            "timelineItems": { "nodes": events },
        });
        let issue: ClosedIssue = serde_json::from_value(issue).unwrap();
        Some(match issue.verdict(40)? {
            Verdict::Drop(_) => String::new(),
            Verdict::Ask(left) => left.why,
        })
    }

    #[test]
    fn only_the_same_reason_in_the_closing_and_on_the_issue_drops_the_task() {
        let actor = json!({ "__typename": "User", "login": "noor" });
        let closed_as = |reason: Option<&str>| json!({ "stateReason": reason, "actor": actor });
        let not_planned = [closed_as(Some("NOT_PLANNED"))];
        let closed = |reason| ("CLOSED", reason);
        let says = |why: &str| Some(why.to_owned());

        let now = closed(Some("NOT_PLANNED"));
        assert_eq!(verdict(&not_planned, now), says(""));
        assert_eq!(verdict(&[], now), says("GitHub does not say who closed it"));

        let still = "GitHub does not say whether that is still the reason";
        assert_eq!(verdict(&not_planned, closed(None)), says(still));
        // Long ago, no closing had a reason.
        for events in [vec![], vec![closed_as(None)]] {
            assert_eq!(verdict(&events, closed(None)), None);
        }
        // Somebody opened it again.
        assert_eq!(verdict(&not_planned, ("OPEN", Some("REOPENED"))), None);
    }
}
