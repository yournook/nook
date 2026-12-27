//! Starting a task from an issue on GitHub, and looking at what was asked.
//!
//! Anyone can write an issue, so its text is cleaned when it arrives, like pasted text.
//! What the user reads is then what is recorded and what the agent gets.

use std::collections::BTreeMap;

use nook_core::branch::BranchName;
use nook_core::issue::{Issue, OpenIssue, OpenIssues};
use nook_core::protocol::Request;
use nook_core::task::{Task, TaskId};
use nook_core::text::plain_line;

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then, Want};
use crate::details::Details;
use crate::field::Field;
use crate::form::Form;
use crate::project_group::Card;
use crate::text::fold;

/// What every page that Nook opens begins with.
pub(crate) const GITHUB: &str = "https://github.com/";

/// Where the text of a new task comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Way {
    /// The user writes it.
    Write,
    /// The user chooses an issue.
    Pick,
    /// From this issue, and the user can change it.
    Issue(Issue),
    /// The user looks at what a task of each marked issue would be.
    Review,
}

/// How far the list of the open issues is.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Listing {
    Reading,
    Failed(String),
    Listed {
        /// Each issue with what is searched, in the form that [`fold`] gives.
        issues: Vec<(OpenIssue, String)>,
        has_more: bool,
    },
}

/// The open issues to choose from, and the texts that are not on the screen.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Picker {
    pub(crate) find: Field,
    /// `None` until the user has looked at the issues.
    pub(crate) listing: Option<Listing>,
    /// The place of the chosen issue among those that match.
    pub(crate) at: usize,
    /// The first one that is shown.
    pub(crate) first: usize,
    /// What the user wrote without an issue.
    pub(crate) written: Field,
    /// What the user made of the texts of issues, by their numbers.
    drafts: BTreeMap<u64, Field>,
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

    /// The issues that have what the user looks for, the newest first.
    pub(crate) fn matches(&self) -> Vec<&OpenIssue> {
        let Some(Listing::Listed { issues, .. }) = &self.listing else {
            return Vec::new();
        };
        let wanted = fold(self.find.text().trim());
        let found = issues.iter().filter(|(_, text)| text.contains(&wanted));
        found.map(|(open, _)| open).collect()
    }

    /// The chosen issue.
    pub(crate) fn chosen(&self) -> Option<&Issue> {
        let found = self.matches();
        let at = self.at.min(found.len().checked_sub(1)?);
        Some(&found[at].issue)
    }

    /// Moves the choice by `steps`. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let last = self.matches().len().saturating_sub(1);
        self.at = self.at.min(last).saturating_add_signed(steps).min(last);
    }

    /// Takes in what GitHub says.
    pub(crate) fn take(&mut self, issues: Result<OpenIssues, String>) {
        self.listing = Some(match issues {
            Err(error) => Listing::Failed(error),
            Ok(OpenIssues { issues, has_more }) => Listing::Listed {
                issues: issues.into_iter().map(cleaned).collect(),
                has_more,
            },
        });
    }

    /// Whether there is a text that is not on the screen.
    pub(crate) fn has_text(&self) -> bool {
        !self.written.text().is_empty() || !self.drafts.is_empty()
    }
}

/// `open` without what could control a terminal, and what is searched of it.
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
    /// Puts the text aside and shows the issues.
    fn show_issues(&mut self) {
        let text = std::mem::replace(&mut self.text, Field::lines());
        match std::mem::replace(&mut self.way, Way::Pick) {
            Way::Write => self.picker.written = text,
            Way::Issue(issue) if text.text() != self.first => {
                self.picker.drafts.insert(issue.number, text);
            }
            Way::Issue(_) | Way::Pick | Way::Review => {}
        }
        self.first.clear();
        self.suggest_branch("");
        self.row = self.rows().first().copied();
    }

    /// Goes back to what the user wrote without an issue.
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
        let mut text = Field::lines();
        text.insert(&issue.text());
        text.text().clone_into(&mut self.first);
        self.text = self.picker.drafts.remove(&issue.number).unwrap_or(text);
        self.suggest_branch(BranchName::for_issue(&issue).as_str());
        self.way = Way::Issue(issue);
        self.row = self.rows().first().copied();
    }
}

impl App {
    /// Shows the other tab of the dialog for a new task. From the text of an issue, it
    /// goes back to the issues.
    pub(crate) fn switch_tab(&mut self, form: &mut Form) {
        self.show_tab(form, form.way != Way::Pick);
    }

    /// Shows the open issues, or else what the user wrote.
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
        form.picker.listing = Some(match self.ensure_same_version() {
            Ok(()) => {
                let project = self.spaces.shown().project.clone();
                let request = Request::ListIssues { project };
                let then = Then::Issues { form: form.number };
                self.asks.push(Ask::daemon(request, then));
                Listing::Reading
            }
            Err(error) => Listing::Failed(error),
        });
    }

    /// The last task that was started from `issue` and is not closed.
    pub(crate) fn task_of(&self, issue: &Issue) -> Option<TaskId> {
        let from_it = |overview: &&Task| {
            let its = overview.issue.as_ref();
            its.is_some_and(|its| its.url == issue.url) && !overview.state.is_closed()
        };
        let tasks = self.spaces.shown().live.tasks().filter(from_it);
        tasks.map(|overview| overview.id).max()
    }

    /// Goes on with the marked issues, or else with the chosen one: to its text, or to the
    /// task that it has already. Returns whether the dialog is done.
    pub(crate) fn pick(&mut self, form: &mut Form) -> bool {
        form.error = None;
        if !form.review.marked.is_empty() {
            self.show_review(form);
            return false;
        }
        if matches!(form.picker.listing, Some(Listing::Failed(_))) {
            // What was missing may be there now.
            self.ask_for_issues(form);
            return false;
        }
        let Some(issue) = form.picker.chosen().cloned() else {
            return false;
        };
        let Some(task) = self.task_of(&issue) else {
            form.show_issue(issue);
            return false;
        };
        if form.has_text() {
            form.error = Some(format!(
                "It has task {task}. Opening that would lose what you wrote here."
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

    /// Shows what was asked in the details of the current task.
    pub(crate) fn show_asked(&mut self) {
        if self.current().is_none() {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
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

    /// The page on GitHub that the current task has, with its name: the issue while that
    /// is what is looked at or if there is no pull request, and else the pull request.
    pub(crate) fn page(&self) -> Option<(String, &str)> {
        let overview = self.spaces.shown().live.task(self.current()?)?;
        let details = self.details.as_ref().filter(|_| self.talk.is_none());
        let looks_at_it = details.is_some_and(Details::shows_asked);
        let (name, url) = match (&overview.issue, &overview.pull_request) {
            (Some(issue), open) if looks_at_it || open.is_none() => {
                (format!("issue #{}", issue.number), &issue.url)
            }
            (_, Some(open)) => (format!("PR #{}", open.number), &open.url),
            (_, None) => return None,
        };
        // Nothing but a page is ever passed to the program that opens it.
        url.starts_with(GITHUB).then_some((name, url))
    }

    /// Opens the page of the current task in the browser, or says why there is none.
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
            Some(id) => format!("Task {id} has no issue and no pull request on GitHub."),
            None => "There is no task here.".to_owned(),
        });
    }

    /// Opens `url`, which is the page of what is called `name`, or says that it is none on
    /// GitHub.
    pub(crate) fn open_if_on_github(&mut self, name: &str, url: String) {
        // Nothing but a page is ever passed to the program that opens it.
        if url.starts_with(GITHUB) {
            self.open_in_the_browser(name, url);
        } else {
            self.bottom = Bottom::Wrong(format!("The address of {name} is not on GitHub."));
        }
    }

    fn open_in_the_browser(&mut self, name: &str, url: String) {
        self.bottom = Bottom::done(format!("Opening {name} in the browser."));
        self.asks.push(Ask {
            want: Want::Open(url),
            then: Then::Tried,
        });
    }
}

#[cfg(test)]
mod tests;
