//! What Nook knows about the issues with the label of a project, and what it has to ask to
//! know the rest.
//!
//! An issue that a list of GitHub lacks may only be missing in that answer. So it stays as
//! it is, and is asked for by its number.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::SystemTime;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::event::unix_millis;

/// How many issues are asked for by their numbers at once. GitHub limits how much one may
/// ask for, and the others have their turn a minute later.
const NAMED: usize = 50;

/// Another issue that an issue names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRef {
    /// `owner/name` of its repository, or `None` if it is in the same one.
    pub repository: Option<String>,
    /// Its number in that repository.
    pub number: u64,
}

/// What became of an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownIssueState {
    /// It is open.
    Open,
    /// It is closed.
    Closed,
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
    /// Whether it is an open issue with `label`, which the list of GitHub has to have.
    /// GitHub does not tell labels apart by their case.
    fn belongs_to(&self, label: &str) -> bool {
        let label = label.to_lowercase();
        self.state == KnownIssueState::Open
            && self.labels.iter().any(|name| name.to_lowercase() == label)
    }

    fn has_current_text(&self) -> bool {
        let text = self.text.as_ref();
        text.is_some_and(|text| text.changed_at == self.changed_at)
    }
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
}

impl IssueSync {
    pub(crate) fn new(label: String) -> Self {
        Self {
            repository: None,
            label,
            last_read: None,
            problem: None,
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
            .filter(|issue| issue.is_missing || !issue.has_current_text())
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
