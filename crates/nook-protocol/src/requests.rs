//! What a person writes for a retry is often only a correction, such as "go on from there", so the
//! agent also gets what was asked before.
//!
//! The first request can be the text of an issue, which anyone can write. It can have headings of
//! its own, so the agent is told that what the user asks for now is at the end.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedPart {
    pub text: String,
    pub by: AskedBy,
    /// Counted from 1. `None` if the text was added for the next automatic retry.
    pub run: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskedBy {
    User,
    /// Whoever wrote the issue that the task was made from.
    Issue,
}

impl AskedPart {
    /// For a person, such as `the user, for run 2`.
    #[must_use]
    pub fn origin(&self) -> String {
        let by = match self.by {
            AskedBy::User => "the user",
            AskedBy::Issue => "the issue",
        };
        match self.run {
            Some(run) => format!("{by}, for run {run}"),
            None => format!("{by}, for the next run"),
        }
    }
}

const INTRO: &str = "The user runs this task again and adds to what they asked for. The oldest \
                     part is first, and what they ask for now is at the end. If two parts \
                     disagree, the later one counts.\n";

/// What Nook wrote for a fix is not in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requests {
    first: Option<String>,
    later: Vec<String>,
}

impl Requests {
    #[must_use]
    pub fn new(first: Option<String>) -> Self {
        Self {
            first,
            later: Vec::new(),
        }
    }

    #[must_use]
    pub fn of(parts: &[AskedPart]) -> Self {
        // A task that began without a prompt has only later ones.
        let (first, later) = match parts {
            [first, later @ ..] if first.run == Some(1) => (Some(first.text.clone()), later),
            _ => (None, parts),
        };
        Self {
            first,
            later: later.iter().map(|part| part.text.clone()).collect(),
        }
    }

    /// A retry without a text of its own has the first request again, and a conversation the last
    /// one, so neither adds anything.
    pub fn add(&mut self, prompt: Option<&str>) {
        if let Some(prompt) = prompt.filter(|prompt| self.is_new(prompt)) {
            self.later.push(prompt.to_owned());
        }
    }

    #[must_use]
    pub fn is_new(&self, prompt: &str) -> bool {
        self.first.as_deref() != Some(prompt) && self.later.last().is_none_or(|last| last != prompt)
    }

    #[must_use]
    pub fn first(&self) -> Option<&str> {
        self.first.as_deref()
    }

    /// The oldest first, each with its heading.
    #[must_use]
    pub fn parts(&self) -> Vec<(&'static str, &str)> {
        let first = self.first().map(|first| ("What the user asked for", first));
        let later = self.later.iter();
        let later = later.map(|later| ("What the user asked for after that", later.as_str()));
        first.into_iter().chain(later).collect()
    }

    /// The prompt `now` after all earlier ones, or alone if it is the first request.
    #[must_use]
    pub fn text(&self, now: &str) -> String {
        if self.first() == Some(now) {
            return now.to_owned();
        }
        self.whole(now)
    }

    /// Like [`Self::text`], but after all earlier ones also if `now` is the first request again.
    #[must_use]
    pub fn whole(&self, now: &str) -> String {
        let mut parts = self.parts();
        parts.pop_if(|(_, last)| *last == now);
        if parts.is_empty() {
            return now.to_owned();
        }
        let mut text = INTRO.to_owned();
        for (heading, part) in parts {
            let _ = write!(text, "\n## {heading}\n\n{}\n", part.trim_end());
        }
        text + &asked_now(now)
    }
}

#[must_use]
pub fn asked_now(now: &str) -> String {
    format!("\n## What the user asks for now\n\n{}", now.trim_end())
}

#[cfg(test)]
mod tests;
