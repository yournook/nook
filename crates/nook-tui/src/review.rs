//! Making a task of each of several issues: which ones the user marked, and what they see of
//! them before anything is created.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use nook_core::dependency::{Blocker, BlockerStatus};
use nook_core::issue::known::IssueRef;
use nook_core::issue::plan::PlannedIssue;
use nook_core::project::ProjectName;
use nook_core::protocol::Request;
use nook_core::queue::Priority;
use nook_core::scheduler::{Mistake, Needed, PlannedTask};
use nook_core::task::TaskId;

use crate::app::App;
use crate::asker::{Ask, Then};
use crate::form::Form;
use crate::issues::Way;
use crate::number::Numbered;
use crate::schedule::turned;

/// What the dialog for a new task knows about the issues that are marked.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Review {
    /// The numbers of the marked issues. A search does not change them.
    pub(crate) marked: BTreeSet<u64>,
    /// The priorities that the user changed.
    priorities: BTreeMap<u64, Priority>,
    /// What GitHub said about the marked issues.
    issues: Vec<PlannedIssue>,
    /// Why GitHub said nothing.
    pub(crate) failure: Option<String>,
    /// Whether GitHub was asked and has not answered.
    pub(crate) is_reading: bool,
    /// Whether the last answer was drawn.
    pub(crate) is_shown: bool,
    /// The number of the chosen issue. Its place changes with its priority.
    at: Option<u64>,
    /// The first one that is shown.
    pub(crate) first: usize,
}

/// A task that will be created.
#[derive(Debug)]
pub(crate) struct Entry<'a> {
    pub(crate) from: &'a PlannedIssue,
    pub(crate) priority: Priority,
    /// What it waits for: other entries by the names of their issues, and tasks.
    pub(crate) after: Vec<Needed>,
    /// The issues that block it on GitHub, and for which it does not wait.
    pub(crate) ignores: Vec<&'a Blocker>,
}

impl Entry<'_> {
    pub(crate) fn number(&self) -> u64 {
        self.from.issue.number
    }

    fn needs(&self, other: &Self) -> bool {
        self.after.contains(&Needed::Name(name(other.number())))
    }
}

/// What the task of an issue is called among those that are created with it.
fn name(number: u64) -> String {
    format!("#{number}")
}

/// `entries` in the order in which the queue starts them if nothing else is in it: each one
/// after those that it needs, and before others if its priority is higher or if one with a
/// higher priority needs it. Those that need each other in a circle are at the end.
fn in_order(mut entries: Vec<Entry<'_>>) -> Vec<Entry<'_>> {
    let mut urgency: BTreeMap<u64, Priority> = BTreeMap::new();
    // The priority goes from each one to those that it needs, one step at a time.
    for _ in &entries {
        for entry in &entries {
            let behind = entries.iter().filter(|other| other.needs(entry));
            let behind = behind.filter_map(|other| urgency.get(&other.number()).copied());
            let highest = behind.fold(entry.priority, Priority::max);
            urgency.insert(entry.number(), highest);
        }
    }
    let mut ordered = Vec::new();
    while !entries.is_empty() {
        let is_ready = |at: &usize| !entries.iter().any(|other| entries[*at].needs(other));
        let ready = (0..entries.len()).filter(is_ready);
        let next = ready.min_by_key(|&at| Reverse(urgency[&entries[at].number()]));
        ordered.push(entries.remove(next.unwrap_or(0)));
    }
    ordered
}

/// Whether the user can have a task for the issue `blocker`, too.
pub(crate) fn can_be_added(blocker: &Blocker) -> bool {
    blocker.issue.repository.is_none() && blocker.status == BlockerStatus::Open
}

/// The different blockers that some of `entries` do not wait for.
pub(crate) fn ignored<'a>(entries: &[Entry<'a>]) -> Vec<&'a Blocker> {
    let mut all: Vec<&Blocker> = Vec::new();
    for blocker in entries.iter().flat_map(|entry| &entry.ignores) {
        if !all.contains(blocker) {
            all.push(blocker);
        }
    }
    all
}

/// Why the daemon created none of the tasks.
pub(crate) fn why_none(mistakes: &[Mistake]) -> String {
    // The same mistake can be in each of them, such as that there is no such agent.
    let mut messages: Vec<&str> = Vec::new();
    for mistake in mistakes {
        if !messages.contains(&mistake.message.as_str()) {
            messages.push(&mistake.message);
        }
    }
    format!("No task was created: {}.", messages.join("; "))
}

impl Review {
    /// Marks the issue `number`, or takes its mark away.
    pub(crate) fn switch(&mut self, number: u64) {
        if !self.marked.remove(&number) {
            self.marked.insert(number);
        }
    }

    /// Takes in what GitHub says. What the user decided stays.
    pub(crate) fn take(&mut self, answer: Result<Vec<PlannedIssue>, String>) {
        (self.issues, self.failure) = match answer {
            Ok(issues) => (issues, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        self.is_reading = false;
        self.is_shown = false;
    }

    /// The place of the chosen one of `entries`.
    pub(crate) fn place(&self, entries: &[Entry<'_>]) -> usize {
        let place = entries.iter().position(|it| Some(it.number()) == self.at);
        place.unwrap_or(0)
    }

    pub(crate) fn choose(&mut self, number: u64) {
        self.at = Some(number);
    }
}

impl App {
    /// Marks the issue `number` in the list of `form`, or takes its mark away. One that has a
    /// task cannot be marked.
    pub(crate) fn mark(&self, form: &mut Form, number: u64) {
        let mut listed = form.picker.matches().into_iter();
        let issue = listed.find(|open| open.issue.number == number);
        let task = issue.and_then(|open| self.task_of(&open.issue));
        form.error = task.map(|task| format!("Issue #{number} has task {task} already."));
        if task.is_none() || form.review.marked.contains(&number) {
            form.review.switch(number);
        }
    }

    /// Goes from the list of the issues to what a task of each marked one would be.
    pub(crate) fn show_review(&mut self, form: &mut Form) {
        form.way = Way::Review;
        form.row = form.rows().first().copied();
        self.ask_for_review(form);
    }

    /// Asks what GitHub has about the marked issues.
    pub(crate) fn ask_for_review(&mut self, form: &mut Form) {
        form.review.failure = self.ensure_same_version().err();
        form.review.is_reading = form.review.failure.is_none();
        if form.review.is_reading {
            let project = self.spaces.shown().project.clone();
            let numbers = form.review.marked.iter().copied().collect();
            let request = Request::PlanIssues { project, numbers };
            let then = Then::Plan { form: form.number };
            self.asks.push(Ask::daemon(request, then));
        }
    }

    /// The tasks that `form` would create, in the order in which they start. An issue that
    /// has got a task is not among them.
    pub(crate) fn entries<'a>(&self, form: &'a Form) -> Vec<Entry<'a>> {
        let review = &form.review;
        let task_of = |issue: &IssueRef| -> Option<TaskId> {
            let mut planned = review.issues.iter();
            let same = planned.find(|it| *issue == own(it.issue.number))?;
            self.task_of(&same.issue)
        };
        let entry = |from: &'a PlannedIssue| {
            let mut after = Vec::new();
            let mut ignores = Vec::new();
            for blocker in &from.blocked_by {
                let is_marked = blocker.issue.repository.is_none()
                    && review.marked.contains(&blocker.issue.number);
                match (&blocker.status, task_of(&blocker.issue)) {
                    (_, Some(task)) => after.push(Needed::Task(task)),
                    _ if is_marked => after.push(Needed::Name(name(blocker.issue.number))),
                    (BlockerStatus::Task { task }, None) => after.push(Needed::Task(*task)),
                    (BlockerStatus::Completed { .. }, None) => {}
                    _ => ignores.push(blocker),
                }
            }
            let priority = review.priorities.get(&from.issue.number).copied();
            Entry {
                from,
                priority: priority.unwrap_or_default(),
                after,
                ignores,
            }
        };
        let without_task = { review.issues.iter() }.filter(|it| self.task_of(&it.issue).is_none());
        in_order(without_task.map(entry).collect())
    }

    /// The marked issues that have got a task, with that task.
    pub(crate) fn left_out(&self, form: &Form) -> Vec<(u64, TaskId)> {
        let issues = form.review.issues.iter();
        let with_task = issues.filter_map(|it| Some((it.issue.number, self.task_of(&it.issue)?)));
        with_task.collect()
    }

    /// Moves the choice by `steps`. It stops at the ends.
    pub(crate) fn step_in_review(&self, form: &mut Form, steps: isize) {
        let entries = self.entries(form);
        let last = entries.len().saturating_sub(1);
        let at = form.review.place(&entries).saturating_add_signed(steps);
        let at = entries.get(at.min(last)).map(Entry::number);
        form.review.at = at;
    }

    /// Does what the letter `key` does before the tasks are created.
    pub(crate) fn review_key(&mut self, form: &mut Form, key: char) {
        let entries = self.entries(form);
        let place = form.review.place(&entries);
        let Some(entry) = entries.get(place) else {
            return;
        };
        let (number, priority) = (entry.number(), entry.priority);
        match key {
            'o' => self.show_number(Numbered::Listed(entry.from.issue.clone())),
            // What is asked now would not be what is marked then.
            _ if form.review.is_reading => {}
            'p' => {
                let next = turned(priority, true);
                form.review.priorities.insert(number, next);
                form.review.choose(number);
            }
            'x' => {
                let next = entries
                    .get(place + 1)
                    .or(entries.get(place.wrapping_sub(1)));
                let next = next.map(Entry::number);
                form.review.at = next;
                form.review.marked.remove(&number);
                form.review.issues.retain(|it| it.issue.number != number);
                if next.is_none() {
                    self.show_tab(form, true);
                }
            }
            'a' => {
                let open = ignored(&entries).into_iter().filter(|it| can_be_added(it));
                let open: Vec<u64> = open.map(|blocker| blocker.issue.number).collect();
                if !open.is_empty() {
                    form.review.marked.extend(open);
                    self.ask_for_review(form);
                }
            }
            _ => {}
        }
    }

    /// Asks for all the tasks that `form` shows, or says why there are none to ask for.
    pub(crate) fn request_for_review(
        &self,
        form: &Form,
        project: ProjectName,
        agent: Option<&str>,
    ) -> Result<Request, String> {
        if !form.review.is_shown {
            return Err("GitHub has just answered. Look at it first.".to_owned());
        }
        let entries = self.entries(form);
        if entries.is_empty() {
            return Err("Each of these issues has a task already.".to_owned());
        }
        // The queue takes the older one of two that could start, so the order is that of
        // the list.
        let tasks = entries.into_iter().map(|entry| PlannedTask {
            name: Some(name(entry.number())),
            issue: Some(entry.number()),
            read: Some(entry.from.issue.clone()),
            after: entry.after,
            agent: agent.map(str::to_owned),
            priority: entry.priority,
            ..PlannedTask::default()
        });
        Ok(Request::RunAll {
            project,
            tasks: tasks.collect(),
            only_check: false,
            file: None,
        })
    }
}

/// The issue `number` of the repository itself.
fn own(number: u64) -> IssueRef {
    IssueRef {
        repository: None,
        number,
    }
}
