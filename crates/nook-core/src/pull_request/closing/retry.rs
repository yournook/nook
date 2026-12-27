//! The comment [`RETRY`] on a closed pull request, which has the task done again.
//!
//! Only the command is read, and only in what was said after the pull request was closed last. The
//! words after it are a reason for the agent, and Nook decides nothing from them. Who closed the
//! pull request and who wrote the comment can be two people, and each needs the rights for what
//! they did.
//!
//! A task is done again this way [once](Task::next_rule). [`RuleRetries`] has which comments did
//! that, from the event that also began the run. So a daemon that is killed has either begun it and
//! knows the comment, or neither.

use std::fmt::{self, Formatter};

use serde::{Deserialize, Serialize};

use super::answer::{Actor, Author, Verdict};
use super::{AppliedRule, CloseRule, NotDropped};
use crate::Error;
use crate::event::StateChanged;
use crate::github::{is_member, nullable, unreadable};
use crate::task::{Task, TaskState};
use crate::text::{plain, short_line};

/// What a comment on a closed pull request begins with to have the task done again.
pub const RETRY: &str = "/nook retry";

/// The comment that asks for that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryComment {
    /// What GitHub calls it, which stays the same when somebody edits it.
    pub id: String,
    /// Its page.
    pub url: String,
    /// What it says after the command, as plain text, if it says something.
    pub reason: Option<String>,
}

/// Writes who wrote the comment of `rule`, and the beginning of what they wrote.
pub(super) fn write_comment(f: &mut Formatter<'_>, rule: &AppliedRule) -> fmt::Result {
    let Some(comment) = &rule.comment else {
        return write!(f, "somebody may have written \"{RETRY}\"");
    };
    let by = rule.by.as_deref().unwrap_or("somebody");
    write!(f, "{by} wrote \"{RETRY}")?;
    if let Some(reason) = &comment.reason {
        // It must not look as if it ended before what Nook says.
        write!(f, " {}", short_line(reason).replace('"', "'"))?;
    }
    f.write_str("\"")
}

/// What a comment with the text `body` says after the command, which can be nothing, or `None` if it
/// does not begin with that. Four spaces or a tab before it make it an example.
fn command(body: &str) -> Option<String> {
    let text = body.trim_start();
    let before = &body[..body.len() - text.len()];
    let indent = before.rsplit(['\n', '\r']).next().unwrap_or_default();
    if indent.len() >= 4 || indent.contains('\t') {
        return None;
    }
    let after = text.strip_prefix(RETRY)?;
    if !after.is_empty() && !after.starts_with(|char: char| char == ':' || char.is_whitespace()) {
        return None;
    }
    let reason = plain(after.strip_prefix(':').unwrap_or(after));
    Some(reason.trim().to_owned())
}

/// What to ask about the pull request `number`, in an entry of its own: if GitHub cannot read a
/// comment, the label still counts.
pub(super) fn fields(number: u64) -> String {
    format!(
        " said{number}: pullRequest(number: {number}) {{ \
         authorAssociation author {{ login }} \
         timelineItems(last: 100, itemTypes: [CLOSED_EVENT, ISSUE_COMMENT]) {{ \
         pageInfo {{ hasPreviousPage }} nodes {{ __typename \
         ... on ClosedEvent {{ actor {{ __typename login }} }} \
         ... on IssueComment {{ id url body authorAssociation author {{ __typename login }} \
         lastEditedAt editor {{ login }} }} }} }} }}"
    )
}

/// Who opened a pull request, and what was said about it since.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Said {
    author_association: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<Author>,
    timeline_items: Items,
}

/// The last ones, the oldest first.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Items {
    page_info: PageInfo,
    nodes: Vec<Item>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_previous_page: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "__typename")]
enum Item {
    ClosedEvent {
        #[serde(deserialize_with = "nullable")]
        actor: Option<Actor>,
    },
    IssueComment(Comment),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    id: String,
    url: String,
    body: String,
    author_association: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<Actor>,
    #[serde(deserialize_with = "nullable")]
    last_edited_at: Option<String>,
    #[serde(deserialize_with = "nullable")]
    editor: Option<Author>,
}

impl Said {
    /// What the last command of somebody with rights since the last close says about the pull
    /// request `number`. One of anybody else is as if it was not there.
    pub(super) fn verdict(self, number: u64) -> Result<Option<Verdict>, Error> {
        let mut closed = None;
        let mut asked = None;
        for item in self.timeline_items.nodes {
            match item {
                Item::ClosedEvent { actor } => (closed, asked) = (Some(actor), None),
                Item::IssueComment(comment) if is_member(&comment.author_association) => {
                    asked = command(&comment.body)
                        .map(|reason| (comment, reason))
                        .or(asked);
                }
                Item::IssueComment(_) => {}
            }
        }
        let rule = |by, comment| AppliedRule {
            pull_request: number,
            rule: CloseRule::Retry,
            by,
            comment,
        };
        let ask = |rule, why, about_close| {
            Ok(Some(Verdict::Ask(NotDropped {
                rule,
                why,
                refused: false,
                about_close,
            })))
        };
        let Some(closed_by) = closed else {
            if !self.timeline_items.page_info.has_previous_page {
                return Err(unreadable("it does not say that somebody closed it"));
            }
            let why = "there are more than 100 comments since then, and Nook reads only the last";
            return ask(rule(None, None), why.to_owned(), true);
        };
        let Some((comment, reason)) = asked else {
            return Ok(None);
        };
        let of_a_stranger = !is_member(&self.author_association);
        let stranger = self.author.filter(|_| of_a_stranger);
        // First what another comment does not change.
        let of_close = doubt_about_close(closed_by, stranger).map(|why| (why, true));
        let doubt = of_close.or_else(|| Some((comment.doubt()?, false)));
        let by = comment.author.map(|author| author.login);
        let (id, url) = (comment.id, comment.url);
        let reason = Some(reason).filter(|reason| !reason.is_empty());
        let rule = rule(by, Some(Box::new(RetryComment { id, url, reason })));
        match doubt {
            Some((why, about_close)) => ask(rule, why, about_close),
            None => Ok(Some(Verdict::Again(rule))),
        }
    }
}

impl Comment {
    /// Why a person has to decide about it, if they have to.
    fn doubt(&self) -> Option<String> {
        let Some(author) = &self.author else {
            return Some("GitHub does not say who wrote the comment".to_owned());
        };
        if author.kind != "User" {
            return Some(format!("{} is not a person", author.login));
        }
        self.last_edited_at.as_ref()?;
        match &self.editor {
            Some(editor) if editor.login == author.login => None,
            Some(editor) => Some(format!("{} changed the comment afterwards", editor.login)),
            None => Some("GitHub does not say who changed the comment afterwards".to_owned()),
        }
    }
}

/// Why it does not count that a pull request was closed by `closed_by`, if that is so. `stranger`
/// is who opened it, if they have no rights: they can close it all the same.
fn doubt_about_close(closed_by: Option<Actor>, stranger: Option<Author>) -> Option<String> {
    let Some(Actor { kind, login }) = closed_by else {
        return Some("GitHub does not say who closed the pull request".to_owned());
    };
    if kind != "User" {
        return Some(format!(
            "{login} closed the pull request and is not a person"
        ));
    }
    stranger
        .filter(|author| author.login == login)
        .map(|_| format!("{login} closed the pull request and has no rights in the repository"))
}

/// What a comment has let the agent do again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleRetries {
    /// The [ID](RetryComment::id) of each comment that did, oldest first.
    comments: Vec<String>,
    /// Whether the last run began that way.
    began_last: bool,
}

impl RuleRetries {
    pub(crate) fn is_empty(&self) -> bool {
        self.comments.is_empty()
    }

    /// Takes in `change`, which can begin another run.
    pub(crate) fn change_state(&mut self, change: &StateChanged) {
        if !change.starts_run() {
            return;
        }
        let comment = { change.rule.as_ref() }.and_then(|rule| rule.comment.as_ref());
        self.began_last = comment.is_some();
        self.comments
            .extend(comment.map(|comment| comment.id.clone()));
    }
}

/// Why a person decides after a task was done again this way.
const ONLY_ONCE: &str = "a comment had the task done again before, and that works only once";

/// Why a person decides if a rule asks for a drop that Nook does not do.
const MAY_BE_DROPPED: &str = "a rule that drops the task applies too";

impl Task {
    /// Whether a comment let the agent do the task again, and it still waits for its start.
    #[must_use]
    pub fn is_queued_by_a_comment(&self) -> bool {
        self.state.is_pending() && self.rule_retries.began_last
    }

    /// Whether Nook does the task again if somebody with rights writes [`RETRY`] now, as far as the
    /// task knows. A drop that was left to a person may still be asked for.
    #[must_use]
    pub fn takes_a_comment(&self) -> bool {
        let another_counts =
            |left: &NotDropped| left.rule.rule == CloseRule::Retry && !left.about_close;
        let closing = self.closing.as_ref().filter(|_| self.waits_for_a_rule());
        closing.is_some_and(|closing| closing.left.iter().all(another_counts))
            && self.rule_retries.is_empty()
            && self.planned_start().is_none()
            && self.why_not_again().is_none()
    }

    /// Why only a person can go on with the task, if that is so. The agent can fix every other one
    /// whose pull request was closed, see [`crate::fix`].
    pub(crate) fn why_not_again(&self) -> Option<String> {
        if self.rejection().is_some() {
            return Some("a person rejected the task".to_owned());
        }
        let has_verdict = [TaskState::Passed, TaskState::Failed].contains(&self.verdict_state());
        (!has_verdict).then(|| {
            let is = self.describe_state();
            format!("only a person can go on with the task now, because it {is}")
        })
    }

    /// What the `verdict` about a comment means for the task, if it means something. The task
    /// `may_be_dropped` if a rule asks for that, and it is not known if not all `is_known`.
    pub(super) fn about_comment(
        &self,
        verdict: &Verdict,
        may_be_dropped: bool,
        is_known: bool,
    ) -> Option<Verdict> {
        let rule = verdict.rule();
        // Whatever it says by now, it did what it can do.
        let is_done = |id: &String| self.rule_retries.comments.contains(id);
        if { rule.comment.as_ref() }.is_some_and(|comment| is_done(&comment.id)) {
            return None;
        }
        let why = if !self.rule_retries.is_empty() {
            ONLY_ONCE
        } else if may_be_dropped {
            MAY_BE_DROPPED
        } else {
            let is_clear = is_known || matches!(verdict, Verdict::Ask(_));
            return is_clear.then(|| verdict.clone());
        };
        Some(Verdict::Ask(NotDropped {
            rule: rule.clone(),
            why: why.to_owned(),
            refused: false,
            about_close: false,
        }))
    }
}

#[cfg(test)]
mod tests;
