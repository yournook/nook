//! What Nook tells a lead without being asked by a person, and what it has told it already.
//!
//! Each reason to do so has a mark of its own in the `woken.json` of the conversation, because the next
//! one knows nothing of this one. It is written once the lead has answered, so that a daemon which is
//! killed before that tells it again, and nobody tells it the same twice.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use nook_agent::Kind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use super::key::LeadKey;
use crate::issue::counted::Counted;
use crate::project::ProjectName;
use crate::project::lead_may::FromIssues;
use crate::usage::Usage;
use crate::{Error, private};

/// The mark of each reason, by its name.
pub(crate) type Marks = BTreeMap<String, Value>;

/// A message of Nook with which the program of a lead starts.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Wake {
    pub(crate) text: String,
    /// What the lead is told with that.
    pub(crate) marks: Marks,
    /// The [`Wakes::turn`] at which Nook looked for that.
    pub(crate) turn: u64,
}

/// How the answer to a message of Nook has ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    /// Somebody broke it off, so nobody wants the lead to hear of it again.
    BrokenOff,
    /// It was complete, with what the lead has listed.
    With(Listed),
}

/// The issues in the lists that a lead has made for one message, those that it leaves out too.
pub(crate) type Listed = Vec<(ProjectName, BTreeSet<u64>)>;

/// The marks in `file`. There are none if it is not there.
///
/// # Errors
///
/// Fails if it cannot be read or understood. Then nobody knows what the lead was told.
pub(crate) fn read_marks(file: &Path) -> Result<Marks, Error> {
    let what = || format!("could not read {}", file.display());
    match fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).map_err(|error| Error::failed(what(), error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Marks::new()),
        Err(error) => Err(Error::failed(what(), error)),
    }
}

/// Lets `change` say which marks are in `file` from now on. The caller holds what keeps others from it.
///
/// # Errors
///
/// Fails as [`read_marks`] does, and if the file cannot be written.
pub(crate) fn change_marks(file: &Path, change: impl FnOnce(&mut Marks)) -> Result<(), Error> {
    let mut marks = read_marks(file)?;
    change(&mut marks);
    let text = serde_json::to_vec(&marks).expect("names and texts are valid JSON");
    private::create_parent(file)
        .and_then(|()| private::replace(file, &text))
        .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
}

/// What this daemon knows of the leads that work by themselves. The next one finds it out again.
#[derive(Debug, Default)]
pub(crate) struct Wakes {
    /// Told when a person has changed what a lead may do.
    pub(crate) changed: Notify,
    known: Mutex<Known>,
}

#[derive(Debug, Default)]
struct Known {
    /// How often a person has changed what each lead does with the issues.
    turns: HashMap<LeadKey, u64>,
    /// How much is used of the plans of the accounts that new agents use.
    usages: Vec<Usage>,
    /// How often the program of each lead was started for these marks without an answer.
    starts: HashMap<LeadKey, (Marks, u32)>,
    /// What keeps each lead from going on by itself now, each a sentence.
    troubles: HashMap<LeadKey, Vec<String>>,
}

impl Wakes {
    pub(crate) fn usages(&self) -> Vec<Usage> {
        self.known().usages.clone()
    }

    pub(crate) fn set_usages(&self, usages: Vec<Usage>) {
        self.known().usages = usages;
    }

    /// How often the program of `lead` was started for just these `marks` and has not answered.
    pub(crate) fn starts(&self, lead: &LeadKey, marks: &Marks) -> u32 {
        let known = self.known();
        let of_it = known.starts.get(lead).filter(|(of, _)| of == marks);
        of_it.map_or(0, |(_, starts)| *starts)
    }

    /// Takes in that its program was started for them once more.
    pub(crate) fn note_start(&self, lead: &LeadKey, marks: &Marks) {
        let starts = self.starts(lead, marks) + 1;
        let starts = (marks.clone(), starts);
        self.known().starts.insert(lead.clone(), starts);
    }

    /// Forgets how often `lead` was told something, because it goes on.
    pub(crate) fn forget_starts(&self, lead: &LeadKey) {
        self.known().starts.remove(lead);
    }

    /// Which change of what `lead` does with the issues counts now. Whatever began at another one is
    /// not wanted anymore, also if the person has only turned it off and on.
    pub(crate) fn turn(&self, lead: &LeadKey) -> u64 {
        self.known().turns.get(lead).copied().unwrap_or_default()
    }

    /// Takes in that a person has changed that, so that `lead` begins anew.
    pub(crate) fn turned(&self, lead: &LeadKey) {
        let mut known = self.known();
        *known.turns.entry(lead.clone()).or_default() += 1;
        known.starts.remove(lead);
        known.troubles.remove(lead);
    }

    pub(crate) fn troubles(&self, lead: &LeadKey) -> Vec<String> {
        self.known().troubles.get(lead).cloned().unwrap_or_default()
    }

    /// Takes in what keeps `lead` from going on now, instead of what did so before. It says nothing if
    /// somebody looked for that at another `turn`.
    pub(crate) fn set_troubles(&self, lead: &LeadKey, turn: u64, troubles: Vec<String>) {
        let mut known = self.known();
        if known.turns.get(lead).copied().unwrap_or_default() == turn {
            known.troubles.insert(lead.clone(), troubles);
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // A holder that panics leaves nothing half done.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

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
    /// What of this a lead was told that knew of `before` and has `listed` these issues now. The others
    /// are new still, such as after GitHub did not answer it.
    pub(crate) fn once_listed(self, before: &Self, listed: &Listed) -> Self {
        let is_same = before.under == self.under;
        let projects = self.projects.into_iter().map(|(name, now)| {
            let known = before.projects.get(&name).filter(|_| is_same);
            let is_listed = |number| {
                let mut of_it = listed.iter().filter(|(of, _)| *of == name);
                of_it.any(|(_, issues)| issues.contains(&number))
            };
            let told = now.into_iter().filter_map(|(number, digest)| {
                if is_listed(number) {
                    return Some((number, digest));
                }
                known?.get(&number).map(|digest| (number, digest.clone()))
            });
            let told = told.collect();
            (name, told)
        });
        Self {
            under: self.under,
            projects: projects.collect(),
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

/// The numbers of the issues that are there `now` and were not `before`, or were another.
pub(crate) fn news(before: Option<&Issues>, now: &Issues) -> Vec<u64> {
    let is_known = |number, digest| before.is_some_and(|it| it.get(number) == Some(digest));
    let new = now
        .iter()
        .filter(|(number, digest)| !is_known(number, *digest));
    new.map(|(number, _)| *number).collect()
}

/// Whether a lead of this `kind`, or of any if that is not known, does nothing by itself at `now`, because
/// a limit of its plan is near or because nobody has told yet. `usages` are those of the accounts that new
/// agents use. An agent that cannot tell has no numbers, and the lead goes on then.
pub(crate) fn waits_for_plan(usages: &[Usage], kind: Option<Kind>, now: SystemTime) -> bool {
    let mut of_kind = { usages.iter() }.filter(|it| kind.is_none_or(|kind| kind == it.kind));
    of_kind.any(|usage| {
        let report = usage.numbers(now).map(|(_, report)| report);
        let mut limits = report.into_iter().flat_map(|report| &report.limits);
        usage.answer.is_none() || limits.any(|limit| limit.is_near && !limit.is_over(now))
    })
}

#[cfg(test)]
mod tests;
