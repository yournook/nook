//! On the board of a group: which project a new task goes to, and dialogs that name the
//! project they are about.

use std::collections::{BTreeMap, BTreeSet};

use nook_client::text::one_line;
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
use crate::space::Space;
use crate::text::fit;
use crate::ui::Does;

/// How wide the name of a project is at most in the title of a dialog.
const LABEL_WIDTH: usize = 24;

/// What the dialog for a new task has for the projects of a group.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForGroup {
    /// Whether the user chooses the project of the task.
    pub(crate) has_projects: bool,
    /// What belongs to the projects that were chosen before, by the numbers of their spaces.
    aside: BTreeMap<u64, Aside>,
    /// The task that was open behind the dialog until another project was chosen, and whether
    /// that was a conversation.
    behind: Option<(Card, bool)>,
    /// The task that was started before the dialog opened again for the rest, and whether it
    /// is a conversation. The user sees it once the dialog is closed.
    pub(crate) started: Option<(Card, bool)>,
}

/// What the user did in the dialog for a project that is not chosen now.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
struct Aside {
    picker: Picker,
    review: Review,
    /// The tasks to wait for.
    after: BTreeSet<TaskId>,
}

impl Default for Aside {
    fn default() -> Self {
        Self {
            picker: Picker::new(),
            review: Review::default(),
            after: BTreeSet::new(),
        }
    }
}

impl Aside {
    /// Whether there is a text or an issue to start a task from.
    fn has_work(&self) -> bool {
        self.picker.has_text() || !self.review.marked.is_empty()
    }
}

impl ForGroup {
    /// Whether the user wrote or marked something for a project that is not chosen now.
    pub(crate) fn has_text(&self) -> bool {
        let mut aside = self.aside.values();
        aside.any(|it| it.has_work() || !it.after.is_empty())
    }
}

impl Form {
    /// Why a new task cannot start yet with the agent that the user marked for it: whether
    /// the project called `label` has it is not known, or the user has not seen that it has
    /// none. Another agent never takes its place without a word.
    pub(crate) fn ensure_agent(&self, label: &str) -> Result<(), String> {
        if let (Some(marked), None) = (&self.chosen, &self.agents) {
            return Err(one_line(&format!(
                "The agents of {label} are still being read, so it is not known whether \
                 {marked} is one of them."
            )));
        }
        match self.about_the_agent(label) {
            Some(says) if self.said.as_ref() != Some(&says) => Err(says),
            _ => Ok(()),
        }
    }

    /// Whether the user marked an agent, and those of the project could not be read.
    pub(crate) fn lacks_agents(&self) -> bool {
        self.chosen.is_some() && matches!(self.agents, Some(Err(_)))
    }

    /// What the user has to know about the agent that they marked for a new task, once the
    /// agents of the project called `label` were read, or could not be.
    pub(crate) fn about_the_agent(&self, label: &str) -> Option<String> {
        let marked = self
            .chosen
            .as_ref()
            .filter(|_| self.purpose == Purpose::New)?;
        let says = match self.agents.as_ref()? {
            Err(_) => format!(
                "The agents of {label} could not be read, so it is not known whether {marked} \
                 is one of them. enter reads them again."
            ),
            Ok(agents) if agents.contains(marked) => return None,
            Ok(agents) => match agents.first() {
                Some(first) => format!("{label} has no agent {marked}. {first} is taken instead."),
                None => format!("{label} has no agent {marked}."),
            },
        };
        Some(one_line(&says))
    }
}

impl App {
    /// What the open dialog `form` says below its rows: what went wrong, or else what there
    /// is to know about the marked agent.
    pub(crate) fn said_in(&self, form: &Form) -> Option<String> {
        let about_agent = || form.about_the_agent(&self.spaces.shown().label);
        form.error.clone().or_else(about_agent)
    }

    /// Takes in which agents the project of the open dialog `number` has.
    pub(crate) fn take_agents(&mut self, number: u64, agents: Result<Vec<String>, String>) {
        let label = &self.spaces.shown().label;
        if let Some(form) = self.form.as_mut().filter(|form| form.number == number) {
            // That they are still being read is not true anymore.
            if form.error == form.ensure_agent(label).err() {
                form.error = None;
            }
            form.agents = Some(agents);
        }
    }

    /// Reads the agents again if the user marked one and they could not be read. The dialog
    /// says that meanwhile.
    pub(crate) fn read_agents_again(&mut self, form: &mut Form) {
        form.agents = None;
        form.error = form.ensure_agent(&self.spaces.shown().label).err();
        self.ask_for_agents(form);
    }

    /// Makes the project with the space `number` the one that what the user does is for, as
    /// [`Self::turn_to`] does. If the board that is shown does not have its tasks anymore,
    /// its own board is shown.
    fn go_to_project(&mut self, number: u64) {
        let there = self.spaces.on_the_board();
        if there.iter().any(|space| space.number == number) {
            self.turn_to(number);
            return;
        }
        if let Some(space) = self.spaces.by_number_mut(number) {
            space.keep_choice();
            let project = space.project.clone();
            self.show(&project);
        }
    }

    /// Closes the dialog that is open about a task, if there is one, as `esc` does.
    pub(crate) fn close_form(&mut self) {
        if let Some(form) = self.form.take() {
            self.go_back_behind(&form.group);
        }
    }

    /// Goes on after the user closed the dialog with `group`: to the task that was started
    /// before, or else to the one that was open behind the dialog, unless that is gone.
    pub(crate) fn go_back_behind(&mut self, group: &ForGroup) {
        if let Some((card, talks)) = group.started {
            self.go_to_started(card, talks);
            return;
        }
        let Some((card, talks)) = group.behind else {
            return;
        };
        if self.spaces.find(card).is_none() {
            return;
        }
        self.go_to_project(card.space);
        if talks {
            self.open_talk(card.task);
        } else {
            self.open_details_of(card.task);
        }
    }

    /// Chooses the new task `card`, and opens its conversation if it `talks`. Its event can
    /// have come already, or comes later.
    fn go_to_started(&mut self, card: Card, talks: bool) {
        self.go_to_project(card.space);
        self.follow_started(Some((card, talks)));
        self.sync();
    }

    /// Has the new task in `started` chosen once its board has it. A project that is gone from
    /// nook has none, and another one has other tasks.
    pub(crate) fn follow_started(&mut self, started: Option<(Card, bool)>) {
        let Some((card, talks)) = started else {
            return;
        };
        if let Some(space) = self.spaces.by_number_mut(card.space) {
            space.follow = Some((card.task, talks));
        }
    }

    /// Goes on once `task` was started from the dialog `open`: to that task, or to what the
    /// user wrote or marked for another project.
    pub(crate) fn go_on_after_new(&mut self, task: TaskId, open: Form) {
        self.details = None;
        self.close_talk();
        self.closed = None;
        let space = self.spaces.shown().number;
        let new = (Card { space, task }, open.talks);
        // Only another conversation takes the place of one that the user began.
        let begun = open
            .group
            .started
            .filter(|(_, talks)| *talks && !open.talks);
        let started = begun.unwrap_or(new);
        if !self.go_on_with_the_rest(started, open) {
            self.go_to_started(started.0, started.1);
        }
    }

    /// Opens the dialog again with what the user wrote or marked in `open` for another project
    /// than the shown one, where tasks were started. Returns whether there is such a project.
    fn go_on_with_the_rest(&mut self, started: (Card, bool), open: Form) -> bool {
        // A project can have left the group meanwhile.
        let there = self.spaces.on_the_board();
        let is_there = |number: u64| there.iter().any(|space| space.number == number);
        let mut aside = open.group.aside;
        aside.retain(|&number, _| is_there(number));
        let number = { aside.iter() }.find_map(|(&number, it)| it.has_work().then_some(number));
        let Some((number, rest)) = number.and_then(|it| aside.remove_entry(&it)) else {
            return false;
        };
        let before = self.spaces.shown().label.clone();
        self.turn_to(number);
        self.open_form(Purpose::New, "", "");
        let label = &self.spaces.shown().label;
        let says = format!("Started in {before}. This is left for {label}.");
        if let Some(form) = &mut self.form {
            (form.picker, form.review) = (rest.picker, rest.review);
            form.schedule.after = rest.after;
            form.chosen = open.chosen;
            form.group.aside = aside;
            form.group.started = Some(started);
            form.way = Way::Pick;
            form.row = Some(Row::Find);
            form.error = Some(says);
        }
        true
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
        let mut aside = form.group.aside.remove(&number).unwrap_or_default();
        std::mem::swap(&mut form.picker, &mut aside.picker);
        std::mem::swap(&mut form.review, &mut aside.review);
        std::mem::swap(&mut form.schedule.after, &mut aside.after);
        // The text without an issue is for whichever project is chosen.
        std::mem::swap(&mut form.picker.written, &mut aside.picker.written);
        if matches!(aside.picker.listing, Some(Listing::Reading)) {
            aside.picker.listing = None;
        }
        form.group.aside.insert(before, aside);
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
        self.titled_in(Some(self.spaces.shown()), title, task)
    }

    /// The same for the project of `space`, which can be another one than the chosen task has.
    pub(crate) fn titled_in(
        &self,
        space: Option<&Space>,
        title: &str,
        task: Option<TaskId>,
    ) -> String {
        let Some(label) = space.and_then(|space| self.names(space)) else {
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
