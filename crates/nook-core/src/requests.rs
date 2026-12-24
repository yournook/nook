//! What a person asked for in the runs of a task, and how the agent of a retry gets it.
//!
//! What they write for a retry is often only a correction, such as "go on from there", so
//! the agent also gets what was asked before. Each run records only what the person wrote
//! for it, and the text for the agent is put together when the run starts.
//!
//! The first request can be the text of an issue, which anyone can write. It can have
//! headings of its own, so the agent is told that what the user asks for now is at the end.

use std::fmt::Write as _;

use crate::status::AgentReport;

/// What the agent of a retry is told before the parts.
const INTRO: &str = "The user runs this task again and adds to what they asked for. The oldest \
                     part is first, and what they ask for now is at the end. If two parts \
                     disagree, the later one counts.\n";

/// What a person asked for in the runs of a task. What Nook wrote for a fix is not in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requests {
    first: Option<String>,
    later: Vec<String>,
}

impl Requests {
    /// The requests of a task that was created with the prompt `first`.
    #[must_use]
    pub fn new(first: Option<String>) -> Self {
        Self {
            first,
            later: Vec::new(),
        }
    }

    /// The requests in `runs`, which are all runs of the agent of a task.
    #[must_use]
    pub fn of(runs: &[AgentReport]) -> Self {
        let mut by_a_person = runs.iter().filter(|run| run.fix.is_empty());
        let first = by_a_person.next().and_then(|run| run.prompt.clone());
        let mut requests = Self::new(first);
        for run in by_a_person {
            requests.add(run.prompt.as_deref());
        }
        requests
    }

    /// Adds the prompt of a later run. A retry without a text of its own has the first
    /// request again, and a conversation the last one, so neither adds anything.
    pub fn add(&mut self, prompt: Option<&str>) {
        if let Some(prompt) = prompt
            && self.first.as_deref() != Some(prompt)
            && self.later.last().is_none_or(|last| last != prompt)
        {
            self.later.push(prompt.to_owned());
        }
    }

    /// What the user asked for when they created the task.
    #[must_use]
    pub fn first(&self) -> Option<&str> {
        self.first.as_deref()
    }

    /// Each request with its heading, the oldest first.
    pub(crate) fn parts(&self) -> Vec<(&'static str, &str)> {
        let first = self.first().map(|first| ("What the user asked for", first));
        let later = self.later.iter();
        let later = later.map(|later| ("What the user asked for after that", later.as_str()));
        first.into_iter().chain(later).collect()
    }

    /// What the agent gets in a run with the prompt `now`, which was added: that prompt
    /// after all earlier ones, or alone if it is the first request.
    #[must_use]
    pub fn text(&self, now: &str) -> String {
        let mut parts = self.parts();
        if self.first() == Some(now) {
            return now.to_owned();
        }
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

/// The last part of a text for an agent: `now` with its heading.
pub(crate) fn asked_now(now: &str) -> String {
    format!("\n## What the user asks for now\n\n{}", now.trim_end())
}

#[cfg(test)]
mod tests {
    use super::Requests;

    fn requests(first: Option<&str>, later: &[Option<&str>]) -> Requests {
        let mut requests = Requests::new(first.map(str::to_owned));
        for prompt in later {
            requests.add(*prompt);
        }
        requests
    }

    #[test]
    fn a_new_text_comes_last_after_everything_that_was_asked_before() {
        let requests = requests(Some("Fix it\n\n## Tasks\n"), &[Some("b"), Some("c\n")]);
        assert_eq!(
            requests.text("c\n"),
            "The user runs this task again and adds to what they asked for. The oldest part is \
             first, and what they ask for now is at the end. If two parts disagree, the later \
             one counts.\n\
             \n## What the user asked for\n\nFix it\n\n## Tasks\n\
             \n## What the user asked for after that\n\nb\n\
             \n## What the user asks for now\n\nc"
        );
    }

    #[test]
    fn the_first_request_alone_is_unchanged() {
        assert_eq!(requests(Some("a\n"), &[]).text("a\n"), "a\n");
        // A retry without a text after one that had one.
        let again = requests(Some("a\n"), &[Some("b"), Some("a\n")]);
        assert_eq!(again.text("a\n"), "a\n");
    }

    #[test]
    fn the_only_request_needs_no_heading_also_if_the_task_began_without_one() {
        assert_eq!(requests(None, &[Some("b\n")]).text("b\n"), "b\n");
        let two = requests(None, &[None, Some("b"), Some("c")]).text("c");
        assert!(two.contains("\n## What the user asked for after that\n\nb\n"));
        assert!(two.ends_with("\n## What the user asks for now\n\nc"));
    }

    #[test]
    fn a_text_that_a_run_only_repeats_is_there_once() {
        // The third run has no text of its own, and the others are conversations.
        let runs = [Some("b"), Some("b"), Some("a"), Some("a"), Some("c")];
        assert_eq!(
            requests(Some("a"), &runs),
            requests(Some("a"), &[Some("b"), Some("c")])
        );
        // The same words for another retry are still what the user asks for now.
        let words = requests(Some("a"), &[Some("go on"), Some("go on")]).text("go on");
        assert_eq!(words.matches("go on").count(), 1);
        let after_another = requests(Some("a"), &[Some("go on"), Some("b"), Some("go on")]);
        assert_eq!(after_another.text("go on").matches("go on").count(), 2);
    }
}
