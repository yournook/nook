//! The issues that a lead was told of, as the mark of that reason, see [`super::wake`].
//!
//! What counts as told is an issue whose state the lead has judged, or that the person has seen in a
//! list. One that only had no room is not told.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::issue::counted::Counted;
use crate::project::ProjectName;
use crate::project::lead_may::FromIssues;

/// The issues of one project, each with what changes if the lead has to look at it again.
pub(crate) type Issues = BTreeMap<u64, String>;

/// The issues that a lead was told of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// What it was to do with them. For another step, all of them are new.
    pub(crate) under: FromIssues,
    pub(crate) projects: BTreeMap<ProjectName, Issues>,
}

impl Seen {
    /// Those in `mark`. If nobody understands it, the lead is told of all of them again.
    pub(crate) fn of(mark: Option<Value>) -> Self {
        let seen = mark.and_then(|mark| serde_json::from_value(mark).ok());
        seen.unwrap_or_default()
    }

    /// These, and those that the lead is told of `now`.
    pub(crate) fn and(mut self, now: Self) -> Self {
        if self.under != now.under {
            return now;
        }
        for (project, issues) in now.projects {
            self.projects.entry(project).or_default().extend(issues);
        }
        self
    }

    /// What of this is left if only the issues of `now` are there. One that somebody closes is new once
    /// it is open again.
    pub(crate) fn left_in(&self, now: &Self) -> Self {
        let is_same = self.under == now.under;
        let projects = now.projects.iter().map(|(project, now)| {
            let told = self.projects.get(project).filter(|_| is_same);
            let told = told.into_iter().flatten();
            let left = told.filter(|(number, _)| now.contains_key(number));
            let left = left.map(|(number, digest)| (*number, digest.clone()));
            (project.clone(), left.collect())
        });
        Self {
            under: now.under,
            projects: projects.collect(),
        }
    }

    /// Takes these issues of `project` out again.
    pub(crate) fn forget(&mut self, project: &ProjectName, issues: &[u64]) {
        if let Some(told) = self.projects.get_mut(project) {
            told.retain(|number, _| !issues.contains(number));
        }
    }
}

/// What of an issue matters for a lead: its text, and what blocks it.
pub(crate) fn digest(it: &Counted) -> String {
    let mut hasher = Sha256::new();
    for text in [&it.issue.title, &it.issue.body] {
        // The length keeps the end of one from being taken for the beginning of the next.
        hasher.update(text.len().to_le_bytes());
        hasher.update(text);
    }
    for on in &it.blocked_by {
        hasher.update(format!("{on} "));
    }
    format!("{:x}", hasher.finalize())
}

/// What matters of a task that stopped: why it needs somebody.
pub(crate) fn digest_of(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}

/// The numbers of the issues that are there `now` and were not `before`, or were another.
pub(crate) fn news(before: Option<&Issues>, now: &Issues) -> Vec<u64> {
    let is_known = |number, digest| before.is_some_and(|it| it.get(number) == Some(digest));
    let new = now
        .iter()
        .filter(|(number, digest)| !is_known(number, *digest));
    new.map(|(number, _)| *number).collect()
}

#[cfg(test)]
mod tests;
