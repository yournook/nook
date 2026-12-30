//! What the user wrote for a run of a task that no agent got yet.
//!
//! An agent got what it was told once its command runs
//! ([`AgentStarted`](nook_protocol::event::AgentStarted)), unless the events say otherwise: that it
//! was never heard, that its conversation is gone, or that Nook lost sight of it before it did
//! anything. A process group alone says nothing, because it is recorded before the command runs.
//! That it was silent says nothing about a kind that often is, unless it failed and also changed
//! nothing ([`Unused::DidNothing`](nook_protocol::event::Unused)). A text that is sent once more
//! does little harm, and one that is lost without a word does more, so what is in doubt stays.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::records::task_log::operations;

/// These prompts, as they are after some events of a task.
#[derive(Debug, Default)]
pub(crate) struct Undelivered {
    prompts: Vec<String>,
    /// The last event with which the user wrote each text so far, also those that an agent got.
    written: BTreeMap<String, u64>,
    /// Those that are in the text for the agent of the last run that got to Running.
    told: Vec<String>,
    /// Whether the command of an agent ran since that text was ready.
    has_started: bool,
}

impl Undelivered {
    /// The user wrote `prompt` for a run that begins, with the event `seq`. What no agent got yet
    /// is there once, where they wrote it last. A blank one adds nothing.
    pub(crate) fn add(&mut self, prompt: &str, seq: u64) {
        if !prompt.trim().is_empty() {
            self.prompts.retain(|earlier| earlier != prompt);
            self.prompts.push(prompt.to_owned());
            self.written.insert(prompt.to_owned(), seq);
        }
    }

    /// Those that the user wrote last after the event `seq`, the oldest first.
    pub(crate) fn after(&self, seq: u64) -> impl Iterator<Item = &str> {
        let is_newer =
            move |prompt: &&String| self.written.get(*prompt).is_some_and(|at| *at > seq);
        self.prompts.iter().filter(is_newer).map(String::as_str)
    }

    /// The task is Running now, or its last agent counts as one that got nothing. So what starts
    /// next is an agent, and no agent has got anything yet.
    pub(crate) fn begin(&mut self) {
        self.told.clear();
        self.has_started = false;
    }

    /// The text for the agent has each of the prompts for which `is_told` holds. That agent starts
    /// next, also if another one of the run found its conversation gone.
    pub(crate) fn tell(&mut self, is_told: impl Fn(&str) -> bool) {
        self.has_started = false;
        let told = self.prompts.iter().filter(|prompt| is_told(prompt));
        self.told = told.cloned().collect();
    }

    /// The command of an agent of the run runs.
    pub(crate) fn start(&mut self) {
        self.has_started = true;
    }

    /// The task is not Running anymore, and nothing says that its agent did not get what it was
    /// told.
    pub(crate) fn deliver(&mut self) {
        if self.has_started {
            self.prompts.retain(|prompt| !self.told.contains(prompt));
        }
    }

    /// Those that the last agent got, the oldest first, as far as that is known by now. `None` if it
    /// did not start or counts as one that got nothing.
    pub(crate) fn got(&self) -> Option<&[String]> {
        self.has_started.then_some(&self.told)
    }

    /// The oldest first.
    pub(crate) fn prompts(&self) -> &[String] {
        &self.prompts
    }

    /// The one that the user wrote last.
    pub(crate) fn last(&self) -> Option<&str> {
        self.prompts.last().map(String::as_str)
    }
}

/// Whether an agent that Nook lost sight of may never have begun: it could tell Nook of its
/// operations, and told of none. `logs` is the directory of its run.
pub(crate) fn is_in_doubt(logs: &Path) -> bool {
    match fs::metadata(operations::path(logs)) {
        Ok(file) => file.len() == 0,
        // An agent that cannot tell has no such file.
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests;
