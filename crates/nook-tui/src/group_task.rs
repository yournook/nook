//! On the board of a group: which project a new task goes to, and dialogs that name the
//! project they are about.

use std::collections::BTreeMap;

use nook_core::project::ProjectName;
use nook_core::task::TaskId;
use ratatui::layout::Rect;

use crate::app::App;
use crate::canvas::Canvas;
use crate::form::{Form, Purpose, Row};
use crate::form_view::chips;
use crate::issues::{Listing, Picker, Way};
use crate::parts::Look;
use crate::project_group::Card;
use crate::review::Review;
use crate::text::fit;
use crate::ui::Does;

/// How wide the name of a project is at most in the title of a dialog.
const LABEL_WIDTH: usize = 24;

/// What the dialog for a new task has for the projects of a group.
#[derive(Debug, Default)]
pub(crate) struct ForGroup {
    /// Whether the user chooses the project of the task.
    pub(crate) has_projects: bool,
    /// The issues of the projects that were chosen before, by the numbers of their spaces, with
    /// what the user did with them.
    aside: BTreeMap<u64, (Picker, Review)>,
    /// The task that was open behind the dialog until another project was chosen, and whether
    /// that was a conversation.
    behind: Option<(Card, bool)>,
}

impl ForGroup {
    /// Whether the user wrote or marked something for a project that is not chosen now.
    pub(crate) fn has_text(&self) -> bool {
        self.with_text().is_some()
    }

    /// The number of the space of the first such project.
    fn with_text(&self) -> Option<u64> {
        let mut aside = self.aside.iter();
        let has_text =
            |(picker, review): &(Picker, Review)| picker.has_text() || !review.marked.is_empty();
        let found = aside.find(|(_, it)| has_text(it));
        found.map(|(&number, _)| number)
    }
}

impl App {
    /// Closes the dialog that is open about a task, if there is one, as `esc` does.
    pub(crate) fn close_form(&mut self) {
        if let Some(form) = self.form.take() {
            self.go_back_behind(&form.group);
        }
    }

    /// Opens the task again that was open behind the dialog with `group`, which the user
    /// closed, unless the task is gone.
    pub(crate) fn go_back_behind(&mut self, group: &ForGroup) {
        let Some((card, talks)) = group.behind else {
            return;
        };
        if self.spaces.find(card).is_none() {
            return;
        }
        self.turn_to(card.space);
        if talks {
            self.open_talk(card.task);
        } else {
            self.open_details();
        }
    }

    /// Once tasks were started in the project `started`, opens the dialog again with what the
    /// user wrote or marked for another one in `group`, if there is such a project.
    pub(crate) fn go_on_with_the_rest(&mut self, started: &ProjectName, mut group: ForGroup) {
        // A project can have left the group meanwhile.
        let there = self.spaces.on_the_board();
        let is_there = |number: u64| there.iter().any(|space| space.number == number);
        group.aside.retain(|&number, _| is_there(number));
        let number = group.with_text();
        let Some((number, rest)) = number.and_then(|it| group.aside.remove_entry(&it)) else {
            return;
        };
        self.turn_to(number);
        self.open_form(Purpose::New, "", "");
        let started = self.spaces.by_project(started);
        let started = started.map_or_else(String::new, |space| space.label.clone());
        let label = &self.spaces.shown().label;
        let says = format!("Started in {started}. This is left for {label}.");
        if let Some(form) = &mut self.form {
            (form.picker, form.review) = rest;
            form.group.aside = group.aside;
            form.way = Way::Pick;
            form.row = Some(Row::Find);
            form.error = Some(says);
        }
    }

    /// Lets the new task of `form` go to the project with the space `number`. What the user
    /// wrote stays. The agents, the issues, and the tasks to wait for are those of the project.
    pub(crate) fn put_into(&mut self, form: &mut Form, number: u64) {
        form.row = Some(Row::Project);
        let before = self.spaces.shown().number;
        let open = self.details.as_ref().map(|details| {
            let (space, task) = (before, details.task);
            (Card { space, task }, self.talk.is_some())
        });
        self.turn_to(number);
        if self.spaces.shown().number == before {
            return;
        }
        form.group.behind = form.group.behind.or(open);
        // What was asked about the project before is not taken for an answer about this one.
        form.number = self.next_number();
        form.error = None;
        form.agents = None;
        form.schedule.after.clear();
        let aside = &mut form.group.aside;
        let none = || (Picker::new(), Review::default());
        let (mut picker, mut review) = aside.remove(&number).unwrap_or_else(none);
        std::mem::swap(&mut form.picker, &mut picker);
        std::mem::swap(&mut form.review, &mut review);
        // The text without an issue is for whichever project is chosen.
        std::mem::swap(&mut form.picker.written, &mut picker.written);
        if matches!(picker.listing, Some(Listing::Reading)) {
            picker.listing = None;
        }
        aside.insert(before, (picker, review));
        self.ask_for_agents(form);
        if form.way == Way::Pick && !matches!(form.picker.listing, Some(Listing::Listed { .. })) {
            self.ask_for_issues(form);
        }
    }

    /// Lets the new task of `form` go to the next project of the group, or to the previous one.
    pub(crate) fn turn_project(&mut self, form: &mut Form, forward: bool) {
        let shown = self.spaces.shown().number;
        let spaces = self.spaces.on_the_board();
        let numbers: Vec<u64> = spaces.iter().map(|space| space.number).collect();
        let at = numbers.iter().position(|&number| number == shown);
        let by = if forward { 1 } else { numbers.len() - 1 };
        self.put_into(form, numbers[(at.unwrap_or(0) + by) % numbers.len()]);
    }

    /// Draws the projects of the group to choose from in `area`.
    pub(crate) fn draw_projects(
        &self,
        canvas: &mut Canvas<'_>,
        look: Look,
        area: Rect,
        hits: &mut Vec<(Rect, Does)>,
    ) {
        let spaces = self.spaces.on_the_board();
        let shown = self.spaces.shown().number;
        let at = spaces.iter().position(|space| space.number == shown);
        let names: Vec<&str> = spaces.iter().map(|space| space.label.as_str()).collect();
        let does = |index: usize| Does::InProject(spaces[index].number);
        chips(canvas, look, area, (&names, at), does, hits);
    }

    /// The `title` of a dialog about `task`. On the board of a group, it names the project.
    pub(crate) fn titled(&self, title: &str, task: Option<TaskId>) -> String {
        let Some(label) = self.names(self.spaces.shown()) else {
            return title.to_owned();
        };
        let label = fit(&label, LABEL_WIDTH);
        let task = task.map(|task| format!("task {task}"));
        if let Some(task) = task.filter(|task| title.contains(task)) {
            return title.replacen(&task, &format!("{task} · {label}"), 1);
        }
        match title.strip_suffix('?') {
            Some(asks) => format!("{asks} · {label}?"),
            None => format!("{title} · {label}"),
        }
    }
}

#[cfg(test)]
mod tests;
