//! What Nook knows about the issues with the label of a project, and what it has to ask to
//! know the rest.
//!
//! An issue that a list of GitHub lacks may only be missing in that answer. So it stays as
//! it is, and is asked for by its number.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::time::SystemTime;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::Issue;
use crate::event::unix_millis;

/// How many issues are asked for by their numbers at once. GitHub limits how much one may
/// ask for, and the others have their turn a minute later.
pub(crate) const NAMED: usize = 50;

/// Another issue that an issue names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IssueRef {
    /// `owner/name` of its repository, or `None` if it is in the same one.
    pub repository: Option<String>,
    /// Its number in that repository.
    pub number: u64,
}

impl fmt::Display for IssueRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let repository = self.repository.as_deref().unwrap_or_default();
        write!(f, "{repository}#{}", self.number)
    }
}

/// What became of an issue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownIssueState {
    /// It is open.
    #[default]
    Open,
    /// It is closed, and what it asks for is done.
    Closed,
    /// It is closed as not planned or as a duplicate, so nobody did what it asks for.
    NotPlanned,
    /// GitHub does not have it any more under this number: it was deleted or moved.
    Gone,
}

/// The text of an issue as of its change at `changed_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownIssueText {
    /// The text, which is empty if nobody wrote one.
    pub body: String,
    /// The issues in its lines that begin with `Depends on`.
    pub depends_on: Vec<IssueRef>,
    /// The last change of the issue when the text was read.
    pub changed_at: Timestamp,
}

/// An issue that has the label, or had it when it was read last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownIssue {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// Its title, on one line.
    pub title: String,
    /// Whether it is open.
    pub state: KnownIssueState,
    /// The login of its author.
    pub author: String,
    /// What the author is to the repository, in the words of GitHub, such as `OWNER`,
    /// `MEMBER`, or `NONE`.
    pub author_role: String,
    /// The names of its labels.
    pub labels: Vec<String>,
    /// The issues that GitHub lists under "Blocked by".
    pub blocked_by: Vec<IssueRef>,
    /// Its last change on GitHub.
    pub changed_at: Timestamp,
    /// Its text, or `None` until it is read. While its `changed_at` is not that of the
    /// issue, the text is that of before the last change.
    pub text: Option<KnownIssueText>,
    /// Whether the last list lacked it, and GitHub has not said yet what became of it.
    pub is_missing: bool,
}

impl KnownIssue {
    /// The `issue` of a task, about which nothing else is known. It counts as missing, so
    /// GitHub is asked for it by its number.
    pub(crate) fn unread(issue: &Issue, label: &str) -> Self {
        Self {
            number: issue.number,
            url: issue.url.clone(),
            title: issue.title.clone(),
            state: KnownIssueState::Open,
            author: String::new(),
            author_role: String::new(),
            labels: vec![label.to_owned()],
            blocked_by: Vec::new(),
            changed_at: Timestamp::UNIX_EPOCH,
            text: None,
            is_missing: true,
        }
    }

    /// Whether it is an open issue with `label`, which the list of GitHub has to have.
    pub(crate) fn belongs_to(&self, label: &str) -> bool {
        self.state == KnownIssueState::Open && self.has_label(label)
    }

    /// GitHub does not tell labels apart by their case.
    pub(crate) fn has_label(&self, label: &str) -> bool {
        let label = label.to_lowercase();
        self.labels.iter().any(|name| name.to_lowercase() == label)
    }

    /// The issue as a task gets it, or `None` as long as its last text is not read.
    pub(crate) fn current(&self) -> Option<Issue> {
        let text = self.text.as_ref()?;
        (text.changed_at == self.changed_at).then(|| Issue {
            number: self.number,
            url: self.url.clone(),
            title: self.title.clone(),
            body: text.body.clone(),
        })
    }

    /// Every issue that has to be closed before this one can be worked on.
    pub(crate) fn blockers(&self) -> impl Iterator<Item = &IssueRef> {
        let in_text = self.text.iter().flat_map(|text| &text.depends_on);
        let is_new = |issue: &&IssueRef| !self.blocked_by.contains(issue);
        self.blocked_by.iter().chain(in_text.filter(is_new))
    }
}

/// An issue with the label that has no task, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Its number in the repository.
    pub number: u64,
    /// Its title, on one line.
    pub title: String,
    /// Why it has no task.
    pub reason: String,
    /// Whether it gets one once a person has agreed to its text, with
    /// [`Request::AgreeToIssue`](crate::protocol::Request::AgreeToIssue).
    pub needs_agreement: bool,
}

/// How far Nook has read the issues of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSync {
    /// `owner/name` of the repository that they are from, once it is known.
    pub repository: Option<String>,
    /// The label that they have.
    pub label: String,
    /// When all of them were read last.
    #[serde(rename = "last_read_ms", with = "unix_millis::optional")]
    pub last_read: Option<SystemTime>,
    /// Why something could not be read the last time, or `None` if everything was.
    pub problem: Option<String>,
    /// Why no issue gets a task at all, such as because of an old Git, although the issues were
    /// read. `None` if nothing is in the way, or if no issue is ready for one.
    // An earlier version of Nook has stored it without this.
    #[serde(default)]
    pub no_tasks: Option<String>,
    /// The issues that would have a task if nothing kept them from it.
    pub left_out: Vec<LeftOut>,
    /// The circles in which issues or tasks would wait for each other, such as `#1 needs #2
    /// needs #1`. What their tasks wait for stays as it was.
    pub circles: Vec<String>,
}

impl IssueSync {
    pub(crate) fn new(label: String) -> Self {
        Self {
            repository: None,
            label,
            last_read: None,
            problem: None,
            no_tasks: None,
            left_out: Vec::new(),
            circles: Vec::new(),
        }
    }
}

/// The issues of a project by their numbers.
#[derive(Debug, Default)]
pub(crate) struct KnownIssues {
    issues: BTreeMap<u64, KnownIssue>,
    /// Those that are not as they were at first.
    changed: BTreeSet<u64>,
}

impl KnownIssues {
    pub(crate) fn new(issues: Vec<KnownIssue>) -> Self {
        Self {
            issues: { issues.into_iter() }
                .map(|issue| (issue.number, issue))
                .collect(),
            changed: BTreeSet::new(),
        }
    }

    /// The issues with `label` that GitHub has to be asked for by their numbers: those whose
    /// text is not known, and those that the last list lacked.
    pub(crate) fn to_ask(&self, label: &str) -> Vec<u64> {
        { self.issues.values() }
            .filter(|issue| issue.belongs_to(label))
            .filter(|issue| issue.is_missing || issue.current().is_none())
            .map(|issue| issue.number)
            .take(NAMED)
            .collect()
    }

    /// Takes in an issue from a list, which has no text. What is known of the text stays.
    pub(crate) fn take_listed(&mut self, mut issue: KnownIssue) {
        let known = self.issues.get(&issue.number);
        issue.text = known.and_then(|known| known.text.clone());
        self.put(issue);
    }

    /// Takes in what GitHub said about the issue `number`, which is `None` if it does not
    /// have it.
    pub(crate) fn take_named(&mut self, number: u64, issue: Option<KnownIssue>) {
        let known = self.issues.get(&number);
        let gone = || {
            known.cloned().map(|known| KnownIssue {
                state: KnownIssueState::Gone,
                is_missing: false,
                ..known
            })
        };
        if let Some(issue) = issue.or_else(gone) {
            self.put(issue);
        }
    }

    /// Notes which issues with `label` are not in `listed`, the numbers of a whole list.
    pub(crate) fn note_missing(&mut self, label: &str, listed: &HashSet<u64>) {
        let missing: Vec<_> = { self.issues.values() }
            .filter(|issue| issue.belongs_to(label) && !listed.contains(&issue.number))
            .cloned()
            .collect();
        for issue in missing {
            self.put(KnownIssue {
                is_missing: true,
                ..issue
            });
        }
    }

    /// Takes in the issue of a task, unless it is known.
    pub(crate) fn take_unread(&mut self, issue: &Issue, label: &str) {
        if !self.issues.contains_key(&issue.number) {
            self.put(KnownIssue::unread(issue, label));
        }
    }

    /// The issues of which GitHub has said what became of them.
    pub(crate) fn settled(&self) -> impl Iterator<Item = &KnownIssue> {
        self.issues.values().filter(|issue| !issue.is_missing)
    }

    /// Whether `issue` is open, as the last list with `label` said. The others may have
    /// changed since they were read.
    pub(crate) fn is_open(&self, issue: &IssueRef, label: &str) -> bool {
        let known = self.issues.get(&issue.number);
        issue.repository.is_none()
            && known.is_some_and(|known| known.belongs_to(label) && !known.is_missing)
    }

    /// The issues that have changed since [`KnownIssues::new`].
    pub(crate) fn changed(&self) -> impl Iterator<Item = &KnownIssue> {
        self.changed.iter().map(|number| &self.issues[number])
    }

    fn put(&mut self, issue: KnownIssue) {
        if self.issues.get(&issue.number) != Some(&issue) {
            self.changed.insert(issue.number);
            self.issues.insert(issue.number, issue);
        }
    }
}
