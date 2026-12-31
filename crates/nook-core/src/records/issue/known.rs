//! An issue that a list of GitHub lacks may only be missing in that answer. So it stays as it is,
//! and is asked for by its number.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::mem;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::Issue;

pub use nook_protocol::issue::known::*;

/// GitHub limits how much one may ask for at once. The other issues have their turn in the next
/// request.
pub(crate) const NAMED: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownIssueText {
    /// The text is empty if nobody wrote one.
    pub body: String,
    pub depends_on: Vec<IssueRef>,
    /// The last change of the issue when the text was read.
    pub changed_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownIssue {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: KnownIssueState,
    pub author: String,
    /// The role is in the words of GitHub, such as `OWNER`, `MEMBER`, or `NONE`.
    pub author_role: String,
    pub labels: Vec<String>,
    pub blocked_by: Vec<IssueRef>,
    pub changed_at: Timestamp,
    /// `None` until the text is read. It is old while its `changed_at` is not that of the issue.
    pub text: Option<KnownIssueText>,
    pub is_missing: bool,
}

impl KnownIssue {
    /// The issue counts as missing, so GitHub is asked for it by its number.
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

    /// Whether the list of GitHub has to have it: it is open and has `label`.
    pub(crate) fn belongs_to(&self, label: &str) -> bool {
        self.state == KnownIssueState::Open && self.has_label(label)
    }

    /// GitHub does not tell labels apart by their case.
    pub(crate) fn has_label(&self, label: &str) -> bool {
        let label = label.to_lowercase();
        self.labels.iter().any(|name| name.to_lowercase() == label)
    }

    /// `None` as long as its last text is not read.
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

#[derive(Debug, Default)]
pub(crate) struct KnownIssues {
    issues: BTreeMap<u64, KnownIssue>,
    /// The issues that changed since they were taken last to be saved.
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

    /// These are the issues whose text is not known, and those that the last list lacked.
    pub(crate) fn to_ask(&self, label: &str) -> Vec<u64> {
        { self.issues.values() }
            .filter(|issue| issue.belongs_to(label))
            .filter(|issue| issue.is_missing || issue.current().is_none())
            .map(|issue| issue.number)
            .take(NAMED)
            .collect()
    }

    /// An issue from a list has no text, so the known one stays.
    pub(crate) fn take_listed(&mut self, mut issue: KnownIssue) {
        let known = self.issues.get(&issue.number);
        issue.text = known.and_then(|known| known.text.clone());
        self.put(issue);
    }

    /// `issue` is `None` if GitHub does not have it.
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

    /// `listed` are the numbers of a whole list.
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

    pub(crate) fn take_unread(&mut self, issue: &Issue, label: &str) {
        if !self.issues.contains_key(&issue.number) {
            self.put(KnownIssue::unread(issue, label));
        }
    }

    pub(crate) fn settled(&self) -> impl Iterator<Item = &KnownIssue> {
        self.issues.values().filter(|issue| !issue.is_missing)
    }

    /// Says what the last list with `label` said. The other issues may have changed since.
    pub(crate) fn is_open(&self, issue: &IssueRef, label: &str) -> bool {
        let known = self.issues.get(&issue.number);
        issue.repository.is_none()
            && known.is_some_and(|known| known.belongs_to(label) && !known.is_missing)
    }

    /// The issues that changed since [`KnownIssues::new`] or the last call of this.
    pub(crate) fn take_changed(&mut self) -> impl Iterator<Item = &KnownIssue> {
        let changed = mem::take(&mut self.changed);
        changed.into_iter().map(|number| &self.issues[&number])
    }

    fn put(&mut self, issue: KnownIssue) {
        if self.issues.get(&issue.number) != Some(&issue) {
            self.changed.insert(issue.number);
            self.issues.insert(issue.number, issue);
        }
    }
}
