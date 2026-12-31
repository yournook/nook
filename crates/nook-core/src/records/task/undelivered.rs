//! An agent got what it was told once its command runs
//! ([`AgentStarted`](nook_protocol::event::AgentStarted)), unless the events say that it was never
//! heard, that its conversation is gone, or that Nook lost sight of it before it did anything. A
//! process group alone says nothing, because it is recorded before the command runs. That an agent
//! was silent says nothing about a kind that often is, unless it failed and also changed nothing
//! ([`Unused::DidNothing`](nook_protocol::event::Unused)). A text that is sent once more does
//! little harm, and one that is lost does more, so what is in doubt stays.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::records::task_log::operations;

#[derive(Debug, Default)]
pub(crate) struct Undelivered {
    prompts: Vec<String>,
    /// The last event with which the user wrote each text, also those that an agent got.
    written: BTreeMap<String, u64>,
    /// The prompts in the text for the last agent that got to Running.
    told: Vec<String>,
    /// Whether an agent ran since the text with `told` was ready.
    has_started: bool,
}

impl Undelivered {
    /// Adds what the user wrote with the event `seq`. A prompt that no agent got yet is there once,
    /// where it was written last. A blank one adds nothing.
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

    /// The task is Running now, or its last agent counts as one that got nothing.
    pub(crate) fn begin(&mut self) {
        self.told.clear();
        self.has_started = false;
    }

    /// The agent with these prompts starts next, also if another one of the run found its
    /// conversation gone.
    pub(crate) fn tell(&mut self, is_told: impl Fn(&str) -> bool) {
        self.has_started = false;
        let told = self.prompts.iter().filter(|prompt| is_told(prompt));
        self.told = told.cloned().collect();
    }

    pub(crate) fn start(&mut self) {
        self.has_started = true;
    }

    /// The task is not Running anymore, and nothing says that its agent got nothing.
    pub(crate) fn deliver(&mut self) {
        if self.has_started {
            self.prompts.retain(|prompt| !self.told.contains(prompt));
        }
    }

    /// What the last agent got, as far as that is known, the oldest first. `None` if it did not
    /// start or counts as one that got nothing.
    pub(crate) fn got(&self) -> Option<&[String]> {
        self.has_started.then_some(&self.told)
    }

    pub(crate) fn prompts(&self) -> &[String] {
        &self.prompts
    }

    pub(crate) fn last(&self) -> Option<&str> {
        self.prompts.last().map(String::as_str)
    }
}

/// Whether an agent that Nook lost sight of may never have begun: it told of no operation, although
/// it could. `logs` is the directory of its run.
pub(crate) fn is_in_doubt(logs: &Path) -> bool {
    match fs::metadata(operations::path(logs)) {
        Ok(file) => file.len() == 0,
        // An agent that cannot tell has no such file.
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests;
