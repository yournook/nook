//! The comment that says on an issue what became of its task, and the labels that say it in
//! short. The scheduler decides when, see `scheduler/issue_report.rs`.
//!
//! Anyone who can read the repository can read both. So they are made only of texts that are
//! written out here, of numbers, and of the page of the pull request. The reason of a state, a
//! note, the name of a file, or an error can hold what an agent wrote, a path of this machine,
//! or a secret, and none of them is ever copied, see [`Change::of`].
//!
//! A comment begins with a marker that no other task has, also not one with the same number
//! in another database. It is stored before the comment is sent. So Nook finds a comment again
//! whose ID it never got, because it was killed or the answer was lost. Anybody can copy the
//! marker, so it counts only in a comment that the login of `gh` wrote. A comment whose ID is
//! known is the one of Nook also if another login wrote it, as long as this one may change it.
//!
//! The file that a task is from can give it another issue. What was written is kept for each issue
//! on its own, so the new one begins with nothing, and the old one can still be told.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Issue;
use crate::Error;
use crate::event::SignalKind;
use crate::github::{Failure, GitHub, Part, nullable, parse_url, query_value, unreadable};
use crate::pull_request::{CloseRule, Problem, repository_with};
use crate::task::{Need, Task, TaskId, TaskState};

/// A label that Nook sets on the issue of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Label {
    /// The task runs.
    Running,
    /// The task waits for a person.
    NeedsReview,
}

impl Label {
    fn name(self) -> &'static str {
        match self {
            Self::Running => "nook: running",
            Self::NeedsReview => "nook: needs review",
        }
    }
}

/// What the issue of a task is to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    text: String,
    /// The label for the state of the task.
    pub(crate) label: Option<Label>,
    /// The labels that the issue is to have, for this task or for another one.
    pub(crate) labels_of_issue: BTreeSet<Label>,
    /// Whether the task has left the issue. Then only a comment that is there is changed.
    has_left: bool,
}

impl Change {
    /// What an issue is to say that the task `id` was from before.
    pub(crate) fn left(id: TaskId) -> Self {
        Self {
            text: format!(
                "**Nook, task {id}:** has left this issue, and does not work on it anymore"
            ),
            label: None,
            labels_of_issue: BTreeSet::new(),
            has_left: true,
        }
    }

    /// What the issue of `task` is to say if these `signals` were found.
    pub(crate) fn of(task: &Task, signals: &[SignalKind]) -> Self {
        let needs = needs_of(task, signals);
        let label = if task.state.is_active() {
            Some(Label::Running)
        } else {
            (!needs.is_empty()).then_some(Label::NeedsReview)
        };
        let says = if task.is_left_in_the_queue() {
            "does not go on by itself"
        } else {
            says(task.state)
        };
        let mut text = format!("**Nook, task {}:** {says}", task.id);
        if let Some(dropped) = &task.dropped_by {
            text += match dropped.rule {
                CloseRule::Label => {
                    ", because the pull request was closed and has the label `nook: wontfix`"
                }
                CloseRule::IssueNotPlanned { .. } => {
                    ", because the pull request and this issue were closed, the issue as not planned"
                }
                // It drops nothing.
                CloseRule::Retry => "",
            };
        }
        if task.next_start().is_some() {
            text += ", and Nook starts it again by itself";
            if task.awaits_auto_retry() {
                // The issue is not told when they are stopped or allowed.
                text += " unless the automatic retries of the project are stopped";
            }
        }
        if !needs.is_empty() {
            text += "\n\nIt waits for a person:";
            for need in needs {
                text += "\n- ";
                text += need;
            }
        }
        if let Some(open) = &task.pull_request
            && let Some(repository) = repository_with(open)
        {
            let number = open.number;
            let page = format!("https://github.com/{repository}/pull/{number}");
            text += "\n\nPull request: ";
            text += &page;
        }
        Self {
            text,
            label,
            labels_of_issue: BTreeSet::new(),
            has_left: false,
        }
    }

    /// Lets the issue keep every label, because it is not known which of them its tasks need.
    pub(crate) fn keep_labels(&mut self) {
        self.labels_of_issue = [Label::Running, Label::NeedsReview].into();
    }
}

fn says(state: TaskState) -> &'static str {
    match state {
        TaskState::Waiting => "waits for something else to be done first",
        TaskState::Queued => "waits for its turn",
        TaskState::Preparing | TaskState::Running => "an agent works on it",
        TaskState::Verifying => "the changes are being checked",
        TaskState::NeedsReview => "needs review",
        TaskState::Passed => "passed",
        TaskState::Failed => "failed",
        TaskState::Error => "stopped before its end",
        TaskState::Cleaned => "closed",
        TaskState::Dropped => "given up",
        TaskState::Merged => "merged",
    }
}

/// Why the task waits for a person, or nothing if it does not.
/// [`Task::needs_from_person`] decides that, for the board too.
fn needs_of(task: &Task, signals: &[SignalKind]) -> Vec<&'static str> {
    let mut words = Vec::new();
    for need in task.needs_from_person() {
        if need == Need::Review && !signals.is_empty() {
            words.extend(signals.iter().copied().map(needs_look));
            // The signals are ordered by their kind.
            words.dedup();
        } else {
            words.push(needs_care(&need));
        }
    }
    words
}

/// What a need means in words that name nothing of the change.
fn needs_care(need: &Need<'_>) -> &'static str {
    match need {
        Need::StuckBehind => "a task that it needs was given up",
        Need::StartConflict => "the changes that it needs conflict",
        Need::NotPlanned => "an issue that blocks it was closed as not planned",
        Need::Answer => "the agent waits for an answer",
        Need::Review => "somebody has to look at the changes",
        Need::Rejected => "a person rejected the changes",
        Need::ConversationGone => "the conversation with the agent could not go on",
        Need::CheckFailed => "a check did not pass",
        Need::LimitReached => "the agent reached a limit of its plan",
        Need::Error => "something went wrong while it ran",
        Need::EarlierChanged => "an earlier task that it is built on changed",
        Need::UpdateConflict => "it conflicts with an earlier task",
        Need::UpdateFailed => "the changes of an earlier task could not be brought in",
        Need::NotClosed(_) => "the pull request was merged, but the task is still open",
        Need::PullRequest(problem) => match problem {
            Problem::Closed => "the pull request was closed without a merge",
            Problem::Merged => "the pull request was merged, but the task is still open",
            Problem::Conflict(_) => "the pull request has a conflict",
            Problem::ChangesRequested(_) => "a review of the pull request asks for changes",
            Problem::ChecksFailed(_) => "a check of the pull request failed",
            Problem::ChecksCutOff(..) => {
                "a check of the pull request was cut off, without a result"
            }
        },
    }
}

/// What a signal means in words that name nothing of the change.
fn needs_look(signal: SignalKind) -> &'static str {
    match signal {
        SignalKind::NothingChanged => "nothing changed",
        SignalKind::NoGate => "there is no gate",
        SignalKind::GateNotPassed => "a check that asks for a review did not pass",
        SignalKind::ProtectedFileChanged => "a protected file changed",
        SignalKind::HighRisk => "the changes have a high risk",
        SignalKind::ResultChanged => "a check had another result before",
        SignalKind::TestWeakened => "a test was weakened, removed, or moved",
        SignalKind::TestFocused => "a test was focused, so that others do not run",
        SignalKind::TestsNotCompared => "the tests could not be compared",
        SignalKind::RefChanged => "a branch, a tag, or a Git setting changed meanwhile",
        SignalKind::NoteLeft => "the agent left a note",
        SignalKind::AgentUnheard => "the agent did not tell what it did",
        SignalKind::EarlierTaskChanged => "an earlier task that it is built on changed",
        SignalKind::BaseConflict => {
            "it conflicts with the base branch or with a task that comes before it"
        }
        SignalKind::OtherRepositoryChanged => {
            "the repository of another project changed meanwhile, or Nook does not know whether it \
             did"
        }
    }
}

/// The repository that `issue` is in, as `owner/name`.
pub(crate) fn repository_of_issue(issue: &Issue) -> Option<String> {
    let (repository, _) = issue.url.rsplit_once("/issues/")?;
    parse_url(repository)
}

/// An issue, as its address says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IssuePlace {
    /// The repository, as `owner/name`.
    pub(crate) repository: String,
    pub(crate) number: u64,
}

/// What Nook wrote to one issue of a task, and what it needs to find that again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IssueReport {
    /// The first line of the comment, which GitHub does not show.
    marker: String,
    /// The issue. `None` if an earlier version of Nook began this. No task could get another
    /// issue then, and one of that time still cannot, so it is about the one that the task has.
    #[serde(default)]
    pub(crate) issue: Option<IssuePlace>,
    /// The repository that the issue is in, if GitHub said that it is not called any more what
    /// the address of the issue says.
    renamed: Option<String>,
    /// The comment, if Nook knows of one.
    comment: Option<Comment>,
    /// Whether the task has left the issue, and GitHub said that there is no comment to change.
    #[serde(default)]
    left_nothing: bool,
    /// The labels that Nook tried to set and did not remove since. One is `true` if GitHub said
    /// that it is set, and nothing began to remove it since, also not for another task.
    labels: BTreeMap<Label, bool>,
    /// Whether the issue is not there any more, so that nothing is written.
    is_gone: bool,
    /// Why the last try failed, if it did.
    pub(crate) problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Comment {
    id: u64,
    /// Its text after the marker. `None` if it is not known, because Nook sent another one and
    /// GitHub did not say what became of it.
    text: Option<String>,
}

impl IssueReport {
    /// For the task `id`, about which nothing was written to `issue` yet.
    pub(crate) fn new(id: TaskId, issue: IssuePlace) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default().as_nanos();
        Self {
            marker: format!("<!-- nook task {id} {now} -->"),
            issue: Some(issue),
            renamed: None,
            comment: None,
            left_nothing: false,
            labels: BTreeMap::new(),
            is_gone: false,
            problem: None,
        }
    }

    /// Whether this is about the issue with this `number`.
    pub(crate) fn is_about(&self, number: Option<u64>) -> bool {
        let issue = self.issue.as_ref();
        issue.is_none_or(|issue| Some(issue.number) == number)
    }

    /// Whether `other` is about the same issue of the same task.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let number = |report: &Self| report.issue.as_ref().map(|issue| issue.number);
        number(self) == number(other)
    }

    /// Why the last try failed, if it did, for a person who looks at the task. The issue of that
    /// has the number `now`.
    pub(crate) fn describe_problem(&self, now: Option<u64>) -> Option<String> {
        let problem = self.problem.clone()?;
        Some(match &self.issue {
            Some(issue) if !self.is_about(now) => {
                let number = issue.number;
                format!("issue #{number}, which the task has left: {problem}")
            }
            _ => problem,
        })
    }

    /// Whether there is nothing to write for `change`.
    pub(crate) fn has(&self, change: &Change) -> bool {
        self.is_gone
            || self.says(change)
                && self.missing(change).is_none()
                && self.left_over(change).is_empty()
    }

    /// Whether it is known that the comment has the text of `change`, or that it needs none.
    fn says(&self, change: &Change) -> bool {
        let comment = self.comment.as_ref();
        let text = comment.and_then(|comment| comment.text.as_ref());
        text == Some(&change.text) || (change.has_left && self.left_nothing)
    }

    /// The repository that the issue is in now, if its address says that it is in `given`.
    pub(crate) fn repository<'a>(&'a self, given: &'a str) -> &'a str {
        self.renamed.as_deref().unwrap_or(given)
    }

    /// Counts `label` as one that may not be set, because it is removed from the issue. Returns
    /// whether that is new.
    pub(crate) fn doubt(&mut self, label: Label) -> bool {
        self.labels.get_mut(&label).is_some_and(std::mem::take)
    }

    /// The label that is still to be set.
    fn missing(&self, change: &Change) -> Option<Label> {
        let is_set = |label: &Label| self.labels.get(label) == Some(&true);
        change.label.filter(|label| !is_set(label))
    }

    /// The labels that Nook set and that no task needs any more.
    fn left_over(&self, change: &Change) -> Vec<Label> {
        let labels = self.labels.keys().copied();
        labels
            .filter(|label| !change.labels_of_issue.contains(label))
            .collect()
    }

    /// Lets the issue `number` say what `change` has. `save` stores this before each step that
    /// Nook could not find out about later. `doubt` lets the reports of the other tasks of the
    /// issue [doubt](Self::doubt) a label before it is removed.
    ///
    /// `github` is the repository in the address of the issue.
    pub(crate) fn write(
        &mut self,
        github: &GitHub<'_>,
        number: u64,
        change: &Change,
        mut save: impl FnMut(&Self) -> Result<(), Error>,
        mut doubt: impl FnMut(Label) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut change = change.clone();
        let before = self.renamed.clone();
        self.write_comment(github, number, &change, &mut save)?;
        if self.is_gone {
            return Ok(());
        }
        // The comment says more than the labels, so it is kept whatever becomes of them.
        save(self)?;
        if self.renamed == before && !self.left_over(&change).is_empty() {
            // GitHub removes a label by an older name of the repository without a word.
            self.look(github, number)?;
            if self.is_gone {
                return Ok(());
            }
        }
        if self.renamed != before {
            // Tasks that know the issue by this name may need its labels, which the next round
            // finds out.
            change.keep_labels();
        }
        let before = self.renamed.clone();
        let Err(error) = self.write_labels(github, number, &change, &mut save, &mut doubt) else {
            return Ok(());
        };
        // Nothing may have asked yet where the issue is.
        self.look(github, number)?;
        if self.is_gone {
            Ok(())
        } else if self.renamed == before {
            Err(error)
        } else {
            self.write_labels(github, number, &change, &mut save, &mut doubt)
        }
    }

    fn write_labels(
        &mut self,
        github: &GitHub<'_>,
        number: u64,
        change: &Change,
        save: &mut impl FnMut(&Self) -> Result<(), Error>,
        doubt: &mut impl FnMut(Label) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some(label) = self.missing(change) {
            self.labels.insert(label, false);
            save(self)?;
            self.now_at(github).add_label(number, label)?;
            self.labels.insert(label, true);
        }
        for label in self.left_over(change) {
            // Whoever needs it again sets it again, also if Nook is killed before it knows that
            // the label is gone.
            self.doubt(label);
            save(self)?;
            doubt(label)?;
            self.now_at(github).remove_label(number, label)?;
            self.labels.remove(&label);
        }
        Ok(())
    }

    fn write_comment(
        &mut self,
        github: &GitHub<'_>,
        number: u64,
        change: &Change,
        save: &mut impl FnMut(&Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.says(change) {
            return Ok(());
        }
        let text = &change.text;
        let body = format!("{}\n{text}", self.marker);
        let before = self.renamed.clone();
        let mut refused = None;
        self.left_nothing = false;
        if let Some(comment) = &mut self.comment {
            comment.text = None;
        }
        save(self)?;
        if let Some(id) = self.comment.as_ref().map(|comment| comment.id) {
            match self.now_at(github).edit_comment(id, &body) {
                Ok(()) => {
                    let text = Some(text.to_owned());
                    self.comment = Some(Comment { id, text });
                    return Ok(());
                }
                // GitHub says in many ways that the comment, the issue, or the repository is
                // not there any more, or that this login must not change the comment. It says
                // some of them for other reasons too, so only what it has now tells.
                Err(error) => refused = Some((id, error)),
            }
        }
        let found = self.look(github, number)?;
        let here = self.now_at(github);
        let id = match (found, refused) {
            (Found::NoIssue, _) => return Ok(()),
            // GitHub would refuse it again, unless only its answer was lost.
            (Found::Comment(comment), Some((tried, error)))
                if comment.id == tried && self.renamed == before =>
            {
                self.comment = Some(comment);
                return if self.says(change) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            (Found::Comment(Comment { id, .. }), _) => {
                here.edit_comment(id, &body)?;
                id
            }
            (Found::Nothing, _) if change.has_left => {
                self.comment = None;
                self.left_nothing = true;
                return Ok(());
            }
            (Found::Nothing | Found::Foreign, _) => here.add_comment(number, &body)?,
        };
        let text = Some(text.to_owned());
        self.comment = Some(Comment { id, text });
        Ok(())
    }

    /// Looks for the comment, and keeps where the issue is now.
    fn look(&mut self, github: &GitHub<'_>, number: u64) -> Result<Found, Error> {
        let known = self.comment.as_ref().map(|comment| comment.id);
        let here = self.now_at(github);
        let (repository, found) = here.find_comment(number, &self.marker, known)?;
        let is_renamed = !repository.eq_ignore_ascii_case(github.repository);
        let renamed = is_renamed.then_some(repository);
        if renamed != self.renamed {
            // A task that knows only the new name may have removed them meanwhile.
            for is_set in self.labels.values_mut() {
                *is_set = false;
            }
        }
        self.renamed = renamed;
        self.is_gone = matches!(found, Found::NoIssue);
        Ok(found)
    }

    fn now_at<'a>(&'a self, github: &GitHub<'a>) -> GitHub<'a> {
        github.at(self.repository(github.repository))
    }
}

/// What GitHub has of the comment with a marker.
enum Found {
    /// The issue was deleted, or moved to another repository.
    NoIssue,
    /// The issue has no such comment.
    Nothing,
    /// The issue has only one that this login must not change.
    Foreign,
    /// This comment, with the text that it has now.
    Comment(Comment),
}

/// The name of the part that asks for the comments.
const COMMENTS: &str = "report";

impl GitHub<'_> {
    /// Looks for the comment `known` on the issue `number`. If it is not there or the login must
    /// not change it, looks for one that begins with `marker` and that the login wrote. Also
    /// returns what the repository is called now: GitHub finds one by an older name in this
    /// request, but does not write to it.
    fn find_comment(
        &self,
        number: u64,
        marker: &str,
        known: Option<u64>,
    ) -> Result<(String, Found), Error> {
        let mut after = None;
        let mut found = Found::Nothing;
        loop {
            let part = Part {
                name: COMMENTS,
                fields: format!(
                    "nameWithOwner issue(number: {number}) {{ number \
                     repository {{ nameWithOwner }} comments(first: 100, after: {}) {{ \
                     pageInfo {{ hasNextPage endCursor }} \
                     nodes {{ url viewerDidAuthor viewerCanUpdate body }} }} }}",
                    json!(after)
                ),
                fragments: "",
                may_lack: Failure::is_a_missing_entry,
            };
            let answer: Option<Commented> = self.ask(&[part])?.take(COMMENTS)?;
            let answer = answer.ok_or_else(|| Error::NoAccessToRepository {
                repository: self.repository.to_owned(),
            })?;
            // GitHub answers for an issue that was moved with the one in the other repository.
            let here = &answer.repository;
            let issue = { answer.issue }
                .filter(|issue| issue.number == number && issue.repository == *here);
            let Some(CommentedIssue { comments, .. }) = issue else {
                return Ok((answer.repository.name_with_owner, Found::NoIssue));
            };
            for node in &comments.nodes {
                let id = id_in(&node.url)?;
                let rest = node.body.strip_prefix(marker);
                let text = rest.and_then(|rest| rest.strip_prefix('\n'));
                let text = text.map(str::to_owned);
                let is_known = known == Some(id);
                if is_known && node.viewer_can_update {
                    let known = Found::Comment(Comment { id, text });
                    return Ok((answer.repository.name_with_owner, known));
                }
                // The first one that the login wrote counts.
                if matches!(found, Found::Comment(_)) {
                    continue;
                }
                if node.viewer_did_author && rest.is_some() {
                    found = Found::Comment(Comment { id, text });
                } else if is_known || rest.is_some() {
                    found = Found::Foreign;
                }
            }
            if !comments.page_info.has_next_page {
                return Ok((answer.repository.name_with_owner, found));
            }
            let next = comments.page_info.end_cursor;
            after = Some(next.ok_or_else(|| unreadable("a page without an end"))?);
        }
    }

    /// Writes a comment on the issue `number`, and returns its ID.
    fn add_comment(&self, number: u64, body: &str) -> Result<u64, Error> {
        let path = format!("issues/{number}/comments");
        let added: Added = self.send("POST", &path, &json!({ "body": body }))?;
        Ok(added.id)
    }

    fn edit_comment(&self, id: u64, body: &str) -> Result<(), Error> {
        let path = format!("issues/comments/{id}");
        self.send("PATCH", &path, &json!({ "body": body }))
            .map(|IgnoredAny| ())
    }

    fn add_label(&self, number: u64, label: Label) -> Result<(), Error> {
        let path = format!("issues/{number}/labels");
        self.send("POST", &path, &json!({ "labels": [label.name()] }))
            .map(|IgnoredAny| ())
    }

    /// Removes `label` from the issue `number`, unless it is not there. It looks first,
    /// because GitHub refuses that as it refuses a login that does not see the repository.
    fn remove_label(&self, number: u64, label: Label) -> Result<(), Error> {
        let path = format!("issues/{number}/labels");
        // An issue has at most 100.
        let labels: Vec<Named> = self.get(&format!("{path}?per_page=100"))?;
        // The repository can have it in capitals, and GitHub takes both for the same.
        let is_it = |there: &&Named| there.name.eq_ignore_ascii_case(label.name());
        if let Some(there) = labels.iter().find(is_it) {
            self.delete(&format!("{path}/{}", query_value(&there.name)))?;
        }
        Ok(())
    }
}

/// The ID in the address of a comment, which the other requests need. The field `databaseId`
/// is too small for it.
fn id_in(url: &str) -> Result<u64, Error> {
    let id = url.rsplit_once("#issuecomment-");
    id.and_then(|(_, id)| id.parse().ok())
        .ok_or_else(|| unreadable(format!("{url:?} is not the address of a comment")))
}

#[derive(Deserialize)]
struct Added {
    id: u64,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Commented {
    #[serde(flatten)]
    repository: Repository,
    #[serde(deserialize_with = "nullable")]
    issue: Option<CommentedIssue>,
}

#[derive(PartialEq, Eq, Deserialize)]
struct Repository {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct CommentedIssue {
    number: u64,
    repository: Repository,
    comments: Comments,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comments {
    page_info: PageInfo,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    #[serde(deserialize_with = "nullable")]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    url: String,
    viewer_did_author: bool,
    viewer_can_update: bool,
    body: String,
}

#[cfg(test)]
mod tests;
