//! When a task starts: its priority and the tasks that it waits for, in the dialog for a new
//! task and in the one that changes a task that has not started.

use std::collections::BTreeSet;

use nook_protocol::dependency;
use nook_protocol::queue::{Priority, Reschedule};
use nook_protocol::task::{Task, TaskId, TaskState};

use crate::action::Action;
use crate::app::App;
use crate::field::Field;
use crate::form::{Form, Purpose};
use crate::text::fold;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

/// From left to right in their row.
pub(crate) const PRIORITIES: [Priority; 3] = [Priority::Low, Priority::Normal, Priority::Urgent];

/// The priority after `priority`, or the one before it. After the last one comes the first.
pub(crate) fn turned(priority: Priority, forward: bool) -> Priority {
    match (priority, forward) {
        (Priority::Low, true) | (Priority::Urgent, false) => Priority::Normal,
        (Priority::Normal, true) | (Priority::Low, false) => Priority::Urgent,
        (Priority::Urgent, true) | (Priority::Normal, false) => Priority::Low,
    }
}

/// What a dialog says about when its task starts.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Schedule {
    pub(crate) priority: Priority,
    /// The tasks that it waits for.
    pub(crate) after: BTreeSet<TaskId>,
    /// Both as they were when the dialog was opened.
    first: (Priority, BTreeSet<TaskId>),
    /// The list to choose those tasks from, while it is open.
    pub(crate) list: Option<TaskList>,
}

/// The tasks of the project to choose from.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct TaskList {
    pub(crate) find: Field,
    /// The task that is marked. The board can change while the list is open, so its place
    /// would not do. If it is not in the list, the first one is marked.
    pub(crate) at: Option<TaskId>,
    /// The first row that is shown.
    pub(crate) first: usize,
    /// What was chosen when the list was opened.
    before: BTreeSet<TaskId>,
}

impl Schedule {
    /// As `task` has it now.
    pub(crate) fn of(task: &Task) -> Self {
        let after: BTreeSet<TaskId> = task.after.iter().copied().collect();
        Self {
            priority: task.priority,
            after: after.clone(),
            first: (task.priority, after),
            list: None,
        }
    }

    /// What the user changed, if they did.
    pub(crate) fn change(&self) -> Option<Reschedule> {
        let (priority, after) = &self.first;
        let change = Reschedule {
            priority: (self.priority != *priority).then_some(self.priority),
            after: self.after.difference(after).copied().collect(),
            not_after: after.difference(&self.after).copied().collect(),
            agent: None,
        };
        (change != Reschedule::default()).then_some(change)
    }

    pub(crate) fn turn(&mut self, forward: bool) {
        self.priority = turned(self.priority, forward);
    }

    pub(crate) fn open_list(&mut self) {
        self.list = Some(TaskList {
            find: Field::line(),
            at: None,
            first: 0,
            before: self.after.clone(),
        });
    }
}

impl Form {
    /// Goes back from the list to the dialog, with what was chosen before it was opened.
    pub(crate) fn leave_list(&mut self) {
        if let Some(list) = self.schedule.list.take() {
            self.schedule.after = list.before;
            self.error = None;
        }
    }
}

/// The state of a task in words.
pub(crate) fn state_said(state: TaskState) -> String {
    state.as_str().replace('_', " ")
}

/// Those of `tasks` that have what the user looks for in their number, title, or state, the
/// newest first.
pub(crate) fn matching<'a>(tasks: impl Iterator<Item = &'a Task>, find: &str) -> Vec<&'a Task> {
    let wanted = fold(find.trim());
    let matches = |task: &&Task| {
        let text = format!("{} {} {}", task.id, task.title(), state_said(task.state));
        fold(&text).contains(&wanted)
    };
    let mut tasks: Vec<&Task> = tasks.filter(matches).collect();
    tasks.sort_by_key(|task| std::cmp::Reverse(task.id));
    tasks
}

impl App {
    /// The tasks that the list of `form` shows, the newest first: those that match what the
    /// user looks for. A closed one is only there if the task waits for it already, because
    /// there is nothing to wait for.
    pub(crate) fn tasks_to_wait_for(&self, form: &Form) -> Vec<&Task> {
        let schedule = &form.schedule;
        let find = schedule.list.as_ref().map_or("", |list| list.find.text());
        let is_offered = |task: &&Task| {
            let is_known = schedule.after.contains(&task.id) || schedule.first.1.contains(&task.id);
            Some(task.id) != form.task() && (is_known || !task.state.is_closed())
        };
        let tasks = self.spaces.shown().live.tasks();
        matching(tasks.filter(is_offered), find)
    }

    /// The place of the marked task in the list of `form`, which shows `tasks`.
    pub(crate) fn place_in_list(form: &Form, tasks: &[&Task]) -> usize {
        let at = form.schedule.list.as_ref().and_then(|list| list.at);
        let place = tasks.iter().position(|task| Some(task.id) == at);
        place.unwrap_or(0)
    }

    /// Does what `key` does while the list of tasks is open.
    pub(crate) fn list_key(&self, form: &mut Form, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => form.leave_list(),
            KeyCode::Enter => {
                // A circle has to be solved here, where its tasks are.
                form.error = self.circle(form);
                if form.error.is_none() {
                    form.schedule.list = None;
                }
            }
            KeyCode::Down => self.step_in_list(form, 1),
            KeyCode::Up => self.step_in_list(form, -1),
            KeyCode::Char(' ' | '\u{3000}') => {
                let tasks = self.tasks_to_wait_for(form);
                let marked = tasks.get(Self::place_in_list(form, &tasks));
                if let Some(task) = marked.map(|task| task.id) {
                    self.switch_after(form, task);
                }
            }
            _ => {
                if let Some(list) = &mut form.schedule.list {
                    list.find.key(key);
                }
            }
        }
    }

    /// Moves the mark in the list by `steps`. It stops at the ends.
    pub(crate) fn step_in_list(&self, form: &mut Form, steps: isize) {
        let tasks = self.tasks_to_wait_for(form);
        let last = tasks.len().saturating_sub(1);
        let at = Self::place_in_list(form, &tasks);
        let at = tasks.get(at.saturating_add_signed(steps).min(last));
        let at = at.map(|task| task.id);
        if let Some(list) = &mut form.schedule.list {
            list.at = at;
        }
    }

    /// Chooses `task` in the list, or takes it away, and says if that makes a circle.
    pub(crate) fn switch_after(&self, form: &mut Form, task: TaskId) {
        let after = &mut form.schedule.after;
        if !after.remove(&task) {
            after.insert(task);
        }
        if let Some(list) = &mut form.schedule.list {
            list.at = Some(task);
        }
        form.error = self.circle(form);
    }

    /// The tasks that would wait for each other with what is chosen in `form`. Nothing waits
    /// for a new task yet, so it is in no circle.
    fn circle(&self, form: &Form) -> Option<String> {
        let live = &self.spaces.shown().live;
        let after: Vec<TaskId> = form.schedule.after.iter().copied().collect();
        let needs_of = |id| live.task(id).map_or_default(Task::needs);
        let circle = dependency::circle_of_tasks(form.task()?, &after, needs_of)?;
        Some(format!(
            "The tasks would wait for each other in a circle: {circle}."
        ))
    }

    /// Those of the chosen tasks that were dropped or cleaned, in the dialog that changes a
    /// task. It does not start as long as it waits for them.
    pub(crate) fn given_up(&self, form: &Form) -> Vec<(TaskId, TaskState)> {
        if !matches!(form.purpose, Purpose::Act(Action::Change, _)) {
            return Vec::new();
        }
        let live = &self.spaces.shown().live;
        let chosen = form.schedule.after.iter().filter_map(|&id| live.task(id));
        chosen
            .filter(|task| matches!(task.state, TaskState::Dropped | TaskState::Cleaned))
            .map(|task| (task.id, task.state))
            .collect()
    }

    /// Takes the tasks that were dropped or cleaned out of what the task waits for. The
    /// user still confirms that.
    pub(crate) fn take_given_up_away(&self, form: &mut Form) {
        for (task, _) in self.given_up(form) {
            form.schedule.after.remove(&task);
        }
    }
}
