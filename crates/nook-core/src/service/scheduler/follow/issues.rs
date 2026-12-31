//! Reading the issues with the label of a project, in the requests for its pull requests.
//!
//! The first request of a round has the first page of the list, and by their numbers the
//! issues that the rounds before left open. So one request is enough unless more issues
//! have the label than fit into a page, or many of them are new, see [`Round::finish`]. What an
//! answer lacks changes nothing that is known.

use std::collections::HashSet;
use std::time::SystemTime;

use super::{Round, detail_of};
use crate::Error;
use crate::records::config::IssueLabels;
use crate::records::issue::answer::{Page, list, named, read_list, read_named};
use crate::records::issue::known::{IssueSync, KnownIssues, NAMED};
use crate::records::store::EventStore;
use crate::repository::github::{Answers, GitHub, Part, repository_of};
use crate::system::environment::Environment;

/// The issues of a project during one round.
pub(super) struct Reading {
    pub(super) repository: String,
    pub(super) known: KnownIssues,
    /// The issues that are asked for by their numbers.
    named: Vec<u64>,
    /// The numbers in the pages of the list so far.
    listed: HashSet<u64>,
    next: Next,
    pub(super) sync: IssueSync,
    /// The setting of the project.
    pub(super) labels: IssueLabels,
}

/// What of the list is asked for next.
enum Next {
    First,
    After(String),
    Nothing,
}

impl Round<'_> {
    /// Begins to read the issues with the `labels`, the setting of the project. Returns `None`
    /// if there is nothing to ask GitHub for.
    pub(super) fn start_reading(
        &mut self,
        labels: Result<Option<IssueLabels>, Error>,
    ) -> Result<Option<Reading>, Error> {
        let before = self.store.issue_sync()?;
        let labels = match labels {
            Ok(Some(labels)) => labels,
            Ok(None) => {
                if before.is_some() {
                    self.store.forget_issues()?;
                }
                return Ok(None);
            }
            // Whether to read them is not known, so what was read stays.
            Err(error) => {
                if let Some(mut sync) = before {
                    sync.problem = Some(detail_of(error));
                    self.store.save_issues(&sync, [])?;
                }
                return Ok(None);
            }
        };
        let repository = repository_of(self.repo);
        let is_other = |before: &IssueSync| {
            let known = before.repository.as_ref();
            let moved = |now: &String| known.is_some_and(|known| !known.eq_ignore_ascii_case(now));
            before.label != labels.task || repository.as_ref().is_ok_and(moved)
        };
        let mut sync = match before {
            Some(before) if !is_other(&before) => before,
            other => {
                if other.is_some() {
                    self.store.forget_issues()?;
                }
                IssueSync::new(labels.task.clone())
            }
        };
        let repository = match repository {
            Ok(repository) => repository,
            Err(error) => {
                sync.problem = Some(detail_of(error));
                self.store.save_issues(&sync, [])?;
                return Ok(None);
            }
        };
        sync.repository = Some(repository.clone());
        sync.problem = None;
        let mut known = KnownIssues::new(self.store.issues()?);
        // What was read is forgotten when the setting is turned off, and the tasks stay.
        for task in self.store.tasks()? {
            if let Some(issue) = &task.issue
                && task.by_label
                && !task.state.is_closed()
            {
                known.take_unread(issue, &sync.label);
            }
        }
        Ok(Some(Reading {
            repository,
            named: known.to_ask(&sync.label),
            known,
            listed: HashSet::new(),
            next: Next::First,
            sync,
            labels,
        }))
    }
}

impl Reading {
    /// What the next request has to ask for, which is nothing once all is read.
    pub(super) fn parts(&self) -> Vec<Part<'static>> {
        let label = &self.sync.label;
        match &self.next {
            Next::First => vec![list(label, None), named(&self.named)],
            Next::After(cursor) => vec![list(label, Some(cursor))],
            Next::Nothing => Vec::new(),
        }
    }

    /// Takes in the answer to [`Reading::parts`].
    pub(super) fn take(&mut self, answers: &mut Answers) {
        let is_first = matches!(self.next, Next::First);
        match read_list(answers, &self.repository) {
            Ok(page) => self.take_page(page),
            Err(error) => self.fail(detail_of(error)),
        }
        // They are as new as the list and have the texts, so they come after it.
        if is_first {
            self.take_named(answers);
        }
    }

    fn take_named(&mut self, answers: &mut Answers) {
        match read_named(answers, &self.repository, &self.named) {
            Ok(issues) => {
                for (number, issue) in issues {
                    self.known.take_named(number, issue);
                }
            }
            Err(error) => self.sync.problem = Some(detail_of(error)),
        }
    }

    fn take_page(&mut self, page: Page) {
        for issue in page.issues {
            self.listed.insert(issue.number);
            self.known.take_listed(issue);
        }
        self.next = page.next.map_or(Next::Nothing, Next::After);
        if matches!(self.next, Next::Nothing) {
            self.known.note_missing(&self.sync.label, &self.listed);
            self.sync.last_read = Some(SystemTime::now());
        }
    }

    /// Ends the list because of `detail`. The pages before stay.
    pub(super) fn fail(&mut self, detail: String) {
        self.sync.problem = Some(detail);
        self.next = Next::Nothing;
    }

    /// Asks for everything that is left, on its own.
    pub(super) fn read_all(&mut self, environment: &Environment) {
        loop {
            let parts = self.parts();
            if parts.is_empty() {
                break;
            }
            let github = GitHub {
                environment,
                repository: &self.repository,
            };
            match github.ask(&parts) {
                Ok(mut answers) => self.take(&mut answers),
                Err(error) => self.fail(detail_of(error)),
            }
        }
    }

    /// Whether the first request asked for as many texts as it may, so there can be more.
    pub(super) fn has_many_new(&self) -> bool {
        self.named.len() == NAMED
    }

    /// Asks for texts that are still missing, some at a time, and not for the list again.
    /// Returns whether there were any to ask for.
    pub(super) fn read_more(&mut self, environment: &Environment) -> bool {
        self.named = self.known.to_ask(&self.sync.label);
        if self.has_failed() || self.named.is_empty() {
            return false;
        }
        let github = GitHub {
            environment,
            repository: &self.repository,
        };
        match github.ask(&[named(&self.named)]) {
            Ok(mut answers) => self.take_named(&mut answers),
            Err(error) => self.fail(detail_of(error)),
        }
        true
    }

    /// Whether something could not be read.
    pub(super) fn has_failed(&self) -> bool {
        self.sync.problem.is_some()
    }

    /// Keeps what was read.
    pub(super) fn save(&mut self, store: &mut EventStore) -> Result<(), Error> {
        store.save_issues(&self.sync, self.known.changed())?;
        self.known.note_saved();
        Ok(())
    }
}
