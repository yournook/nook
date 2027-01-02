//! Starting a task from an issue on GitHub, and looking at what was asked.
//!
//! Anyone can write an issue, so its text is cleaned when it arrives, like pasted text. What the
//! user reads is then what the agent gets.

use std::collections::BTreeMap;

use nook_protocol::branch::BranchName;
use nook_protocol::issue::{Issue, OpenIssue, OpenIssues};
use nook_protocol::protocol::Request;
use nook_protocol::text::plain_line;
use nook_words::say;

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then, Want};
use crate::details::Details;
use crate::field::Field;
use crate::form::Form;
use crate::machine::ProjectKey;
use crate::project_group::Card;
use crate::text::fold;

/// Every page that Nook opens begins with it.
pub(crate) const GITHUB: &str = "https://github.com/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Way {
    Write,
    Pick,
    Issue(Issue),
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Listing {
    Reading,
    Failed(String),
    Listed {
        /// With what is searched, in the form that [`fold`] gives.
        issues: Vec<(OpenIssue, String)>,
        has_more: bool,
    },
}

/// Has the texts that are not on the screen too.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Picker {
    pub(crate) find: Field,
    /// `None` until the user has looked at the issues.
    pub(crate) listing: Option<Listing>,
    pub(crate) at: usize,
    pub(crate) first: usize,
    pub(crate) written: Field,
    pub(crate) drafts: BTreeMap<u64, Field>,
}

impl Picker {
    pub(crate) fn new() -> Self {
        Self {
            find: Field::line(),
            listing: None,
            at: 0,
            first: 0,
            written: Field::lines(),
            drafts: BTreeMap::new(),
        }
    }

    pub(crate) fn matches(&self) -> Vec<&OpenIssue> {
        let Some(Listing::Listed { issues, .. }) = &self.listing else {
            return Vec::new();
        };
        let wanted = fold(self.find.text().trim());
        let found = issues.iter().filter(|(_, text)| text.contains(&wanted));
        found.map(|(open, _)| open).collect()
    }

    pub(crate) fn chosen(&self) -> Option<&Issue> {
        self.matches().get(self.at).map(|open| &open.issue)
    }

    pub(crate) fn step(&mut self, steps: isize) {
        let last = self.matches().len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(steps).min(last);
    }

    pub(crate) fn take(&mut self, issues: Result<OpenIssues, String>) {
        self.listing = Some(match issues {
            Err(error) => Listing::Failed(error),
            Ok(OpenIssues { issues, has_more }) => Listing::Listed {
                issues: issues.into_iter().map(cleaned).collect(),
                has_more,
            },
        });
    }

    pub(crate) fn has_text(&self) -> bool {
        !self.written.text().is_empty() || !self.drafts.is_empty()
    }
}

fn cleaned(open: OpenIssue) -> (OpenIssue, String) {
    let labels = open.labels.iter().map(|label| plain_line(label));
    let open = OpenIssue {
        labels: labels.collect(),
        issue: open.issue.cleaned(),
    };
    let Issue { number, title, .. } = &open.issue;
    let text = fold(&format!("#{number} {title} {}", open.labels.join(" ")));
    (open, text)
}

impl Form {
    fn show_issues(&mut self) {
        let text = std::mem::replace(&mut self.text, Field::lines());
        match std::mem::replace(&mut self.way, Way::Pick) {
            Way::Write => self.picker.written = text,
            Way::Issue(issue) if text.text() != self.first => {
                self.picker.drafts.insert(issue.number, text);
            }
            Way::Issue(_) | Way::Pick => {}
        }
        self.first.clear();
        self.suggest_branch("");
        self.row = self.rows().first().copied();
    }

    fn show_written(&mut self) {
        if self.way == Way::Write {
            return;
        }
        self.show_issues();
        self.text = std::mem::replace(&mut self.picker.written, Field::lines());
        self.way = Way::Write;
        self.row = self.rows().first().copied();
    }

    /// Shows the text of `issue`, or what the user made of it before. The branch gets its
    /// name from the title, unless the user has typed one, also for another issue.
    fn show_issue(&mut self, issue: Issue) {
        let text = Field::lines().with(&issue.text());
        text.text().clone_into(&mut self.first);
        self.text = self.picker.drafts.remove(&issue.number).unwrap_or(text);
        self.suggest_branch(BranchName::for_issue(&issue).as_str());
        self.way = Way::Issue(issue);
        self.row = self.rows().first().copied();
    }
}

impl App {
    /// From the text of an issue, it goes back to the issues.
    pub(crate) fn switch_tab(&mut self, form: &mut Form) {
        self.show_tab(form, form.way != Way::Pick);
    }

    pub(crate) fn show_tab(&mut self, form: &mut Form, issues: bool) {
        form.error = None;
        if !issues {
            form.show_written();
            return;
        }
        form.show_issues();
        if !matches!(form.picker.listing, Some(Listing::Listed { .. })) {
            self.ask_for_issues(form);
        }
    }

    pub(crate) fn ask_for_issues(&mut self, form: &mut Form) {
        if matches!(form.picker.listing, Some(Listing::Reading)) {
            return;
        }
        form.picker.listing = Some(match self.ensure_same_version(&form.project) {
            Ok(()) => {
                let ProjectKey { machine, name } = form.project.clone();
                let request = Request::ListIssues { project: name };
                let then = Then::Issues { form: form.number };
                self.asks.push(Ask::daemon(machine, request, then));
                Listing::Reading
            }
            Err(error) => Listing::Failed(error),
        });
    }

    /// Goes on with the chosen issue: to its text, or to the task that it has already. Returns whether the dialog is done.
    pub(crate) fn pick(&mut self, form: &mut Form) -> bool {
        form.error = None;
        if matches!(form.picker.listing, Some(Listing::Failed(_))) {
            // What was missing may be there now.
            self.ask_for_issues(form);
            return false;
        }
        let Some(issue) = form.picker.chosen().cloned() else {
            return false;
        };
        let live = &self.spaces.shown().live;
        let Some(task) = live.open_task_of(&issue).map(|task| task.id) else {
            form.show_issue(issue);
            return false;
        };
        if form.has_text() {
            form.error = Some(say!(
                "It has task {task}. Opening that would lose what you wrote here.",
                task
            ));
            return false;
        }
        self.close_talk();
        self.details = None;
        // The task is on the board, not in the list of the closed ones.
        self.closed = None;
        let space = self.spaces.shown().number;
        self.spaces.select(Card { space, task });
        self.open_details();
        true
    }

    pub(crate) fn show_asked(&mut self) {
        if self.current().is_none() {
            self.bottom = Bottom::Wrong(say!("There is no task here.").to_owned());
            return;
        }
        self.leave_talk();
        if self.details.is_none() {
            self.open_details();
        }
        if let Some(details) = &mut self.details {
            details.choose_asked();
        }
    }

    /// The issue while that is what is looked at or if there is no pull request, and else the pull
    /// request.
    pub(crate) fn page(&self) -> Option<(String, &str)> {
        let overview = self.spaces.shown().live.task(self.current()?)?;
        let details = self.details.as_ref().filter(|_| self.talk.is_none());
        let looks_at_it = details.is_some_and(Details::shows_asked);
        let (name, url) = match (&overview.issue, &overview.pull_request) {
            (Some(issue), open) if looks_at_it || open.is_none() => {
                (say!("issue #{issue}", issue = issue.number), &issue.url)
            }
            (_, Some(open)) => (say!("PR #{number}", number = open.number), &open.url),
            (_, None) => return None,
        };
        // Nothing but a page is ever passed to the program that opens it.
        url.starts_with(GITHUB).then_some((name, url))
    }

    pub(crate) fn open_page(&mut self) {
        let Some((name, url)) = self.page() else {
            self.say_that_there_is_no_page();
            return;
        };
        let url = url.to_owned();
        self.open_in_the_browser(&name, url);
    }

    pub(crate) fn say_that_there_is_no_page(&mut self) {
        self.bottom = Bottom::Wrong(match self.current() {
            Some(id) => say!("Task {id} has no issue and no pull request on GitHub.", id),
            None => say!("There is no task here.").to_owned(),
        });
    }

    /// `name` is what the page is called. Says so if it is none on GitHub.
    pub(crate) fn open_if_on_github(&mut self, name: &str, url: String) {
        // Nothing but a page is ever passed to the program that opens it.
        if url.starts_with(GITHUB) {
            self.open_in_the_browser(name, url);
        } else {
            self.bottom = Bottom::Wrong(say!("The address of {name} is not on GitHub.", name));
        }
    }

    fn open_in_the_browser(&mut self, name: &str, url: String) {
        self.bottom = Bottom::done(say!("Opening {name} in the browser.", name));
        self.asks.push(Ask {
            want: Want::Open(url),
            then: Then::Tried,
        });
    }
}

#[cfg(test)]
mod tests;
