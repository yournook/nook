//! What Nook tells a lead without being asked by a person, and what it has told it already.
//!
//! Each reason to do so has a mark of its own in the `woken.json` of the conversation, because the next
//! one knows nothing of this one. It is written once the lead has done what it was told, so that a daemon
//! which is killed before that tells it again, and nobody tells it the same twice.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use nook_agent::{Kind, beginning};
use serde_json::Value;
use tokio::sync::Notify;

use super::key::LeadKey;
use crate::usage::Usage;
use crate::{Error, private};

/// The mark of each reason, by its name.
pub(crate) type Marks = BTreeMap<String, Value>;

/// A message of Nook with which the program of a lead starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Wake {
    pub(crate) text: String,
    /// What the lead is told with that, and nothing that it knew before.
    pub(crate) marks: Marks,
    /// The [`Wakes::turn`] at which Nook looked for that.
    pub(crate) turn: u64,
    /// The number of the conversation that went on then, if one did, and what the lead was told in it.
    pub(crate) before: (Option<u32>, Marks),
}

impl Wake {
    /// Whether this is the message of which the hook of the program has told the beginning `text`.
    pub(crate) fn is_message(&self, text: &str) -> bool {
        text.trim_end() == beginning(&self.text).trim_end()
    }
}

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
    /// How often the program of each lead was started since it has last done what it was told. It does
    /// not matter for what, because that can be another thing each time, such as while GitHub answers
    /// for one project only now and then. Nor does it matter in which conversation, because one whose
    /// program ends too early can begin a new one with each start.
    starts: HashMap<LeadKey, u32>,
    /// What keeps each lead from going on by itself now, each a sentence.
    troubles: HashMap<LeadKey, BTreeMap<Doing, Vec<String>>>,
}

/// What Nook does for a lead that works by itself. Each goes wrong on its own, and what is known of one
/// holds until Nook has tried that one again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Doing {
    /// To add the tasks that wait.
    Adding,
    /// To look for something new, and to start the program.
    Waking,
}

impl Wakes {
    pub(crate) fn usages(&self) -> Vec<Usage> {
        self.known().usages.clone()
    }

    pub(crate) fn set_usages(&self, usages: Vec<Usage>) {
        self.known().usages = usages;
    }

    /// How often Nook has started the program of `lead` and nothing came of it.
    pub(crate) fn starts(&self, lead: &LeadKey) -> u32 {
        self.known().starts.get(lead).copied().unwrap_or_default()
    }

    /// Takes in that its program was started once more.
    pub(crate) fn note_start(&self, lead: &LeadKey) {
        *self.known().starts.entry(lead.clone()).or_default() += 1;
    }

    /// Forgets how often it was, because `lead` goes on, Nook has given up what it told it, or a person
    /// has cleared its conversation.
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
        let known = self.known();
        let of_it = known.troubles.get(lead).into_iter();
        of_it
            .flat_map(BTreeMap::values)
            .flatten()
            .cloned()
            .collect()
    }

    /// Takes in what went wrong with `doing` this for `lead` now, instead of what did so before. It says
    /// nothing if somebody tried that at another `turn`.
    pub(crate) fn set_troubles(
        &self,
        lead: &LeadKey,
        turn: u64,
        doing: Doing,
        troubles: Vec<String>,
    ) {
        let mut known = self.known();
        if known.turns.get(lead).copied().unwrap_or_default() == turn {
            let of_it = known.troubles.entry(lead.clone()).or_default();
            of_it.insert(doing, troubles);
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // A holder that panics leaves nothing half done.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
