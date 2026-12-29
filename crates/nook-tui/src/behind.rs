//! The dialog about the tasks that wait for one that was dropped or cleaned: what the user
//! does with all of them at once, in the same ways as `nook task behind`.
//!
//! The daemon says which tasks these are, when the dialog opens and when a way is taken. If
//! others wait by then, it changes nothing, and the dialog shows them anew.

use nook_client::text::one_line;
use nook_core::behind::{Behind, Way, listed};
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::ui_settings::Keys;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Got, Then};
use crate::field::Field;
use crate::form::{SHOWS_CLOSED, sentence};
use crate::input::Top;
use crate::keys::fill;
use crate::schedule::matching;

/// What an answer about the tasks behind the task `id` is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AboutBehind {
    pub(crate) project: ProjectName,
    pub(crate) id: TaskId,
    pub(crate) wants: Wants,
}

/// Why the daemon was asked about them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wants {
    /// The task was just dropped, so the dialog opens if any wait for it. This was said about
    /// the drop.
    Offer(String),
    /// The user wants to see them.
    Show,
    /// The dialog with this number takes a way.
    Take(u64, Way),
}

impl Wants {
    /// What is said instead of opening the dialog. It takes the place of what was said about
    /// the drop, which the user may not have seen, so it begins with that.
    fn told(&self, what: String) -> String {
        match self {
            Self::Offer(dropped) => format!("{dropped} {what}"),
            Self::Show | Self::Take(..) => what,
        }
    }
}

/// What the dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The tasks, and the ways to choose from.
    Ways,
    /// The tasks that they can wait for instead.
    Other,
    /// Every task that would be dropped.
    DropAll,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct BehindForm {
    number: u64,
    pub(crate) project: ProjectName,
    /// The task that was dropped or cleaned.
    pub(crate) id: TaskId,
    pub(crate) behind: Behind,
    /// Of [`Behind::all`], in its order.
    pub(crate) titles: Vec<String>,
    pub(crate) step: Step,
    /// What the user looks for among the other tasks.
    pub(crate) find: Field,
    /// The marked one of them, as it was drawn. If it is not in the list, the next drawing
    /// marks the first one.
    pub(crate) at: Option<TaskId>,
    /// The first row of the list that is shown.
    pub(crate) first: usize,
    pub(crate) error: Option<String>,
    /// Whether the daemon was asked and has not answered.
    pub(crate) sending: bool,
    /// Whether this step was drawn. Nothing is done that the user has not seen.
    pub(crate) is_shown: bool,
}

impl BehindForm {
    fn go(&mut self, step: Step) {
        self.step = step;
        self.find = Field::line();
        self.at = None;
        self.first = 0;
        self.error = None;
        self.is_shown = false;
    }

    /// Whether what is typed goes into a field.
    pub(crate) fn has_field(&self) -> bool {
        self.step == Step::Other
    }

    /// Something else is looked for, so the first task that matches is marked once it is drawn.
    fn typed(&mut self) {
        self.at = None;
        self.error = None;
    }
}

impl App {
    /// Asks for the tasks behind the task that is chosen, or behind the one that it is stuck
    /// behind.
    pub(crate) fn show_behind(&mut self) {
        let space = self.spaces.shown();
        let Some(task) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
            return;
        };
        let id = match task.stuck_behind().first() {
            Some(holder) => holder.task,
            None if is_given_up(task) => task.id,
            None => {
                self.bottom = Bottom::Message(format!(
                    "Task {} was not dropped or cleaned, and does not wait for such a task.",
                    task.id
                ));
                return;
            }
        };
        let project = space.project.clone();
        match self.ensure_same_version() {
            Ok(()) => self.ask_behind(project, id, Wants::Show),
            Err(error) => self.bottom = Bottom::Wrong(error),
        }
    }

    /// Asks for the tasks behind the task `id`, for the dialog to open. It is not asked while the
    /// dialog about them is open or an answer about them is awaited: another answer could come
    /// once the user has taken a way, and say what is not so anymore.
    pub(crate) fn ask_behind(&mut self, project: ProjectName, id: TaskId, wants: Wants) {
        let mut open = self.behind.iter();
        if open.any(|open| open.project == project && open.id == id) {
            return;
        }
        let Some(space) = self.spaces.by_project_mut(&project) else {
            return;
        };
        let is_wanted = wants == Wants::Show;
        if let Some(asked) = space.behind_asked.get_mut(&id) {
            *asked |= is_wanted;
            return;
        }
        space.behind_asked.insert(id, is_wanted);
        let request = Request::PlanBehind {
            project: project.clone(),
            task: id,
            way: None,
            seen: None,
        };
        let about = AboutBehind { project, id, wants };
        self.asks.push(Ask::daemon(request, Then::Behind(about)));
    }

    /// Whether `task` is stuck, or was given up while others wait for it.
    pub(crate) fn has_behind(&self, task: &Task) -> bool {
        let tasks = self.spaces.shown().live.tasks();
        !task.stuck_behind().is_empty()
            || (is_given_up(task) && !Behind::of(task.id, tasks).is_empty())
    }

    /// Takes in what the daemon says about the tasks behind another one.
    pub(crate) fn behind_answered(&mut self, about: AboutBehind, got: Result<Got, String>) {
        let id = about.id;
        let space = self.spaces.by_project_mut(&about.project);
        let asked = space.and_then(|space| space.behind_asked.remove(&id));
        let Wants::Take(number, way) = about.wants else {
            let why = match got {
                Ok(Got::Response(Response::Behind { behind, titles })) => {
                    return self.open_behind(about, behind, titles, asked == Some(true));
                }
                Ok(other) => other.unexpected(),
                Err(error) => error,
            };
            let why = one_line(&why);
            let what = format!("The tasks behind task {id} are not known: {why}");
            return self.tell_about(&about.project, Bottom::Wrong(about.wants.told(what)));
        };
        let open = self.behind.take_if(|open| open.number == number);
        let why = match got {
            Ok(Got::Response(Response::BehindChanged { tasks })) => {
                let ids: Vec<_> = tasks.iter().map(|task| task.id).collect();
                let done = Bottom::done(said(id, way, &listed(&ids), self.settings.keys()));
                return self.tell_about(&about.project, done);
            }
            Ok(Got::Response(Response::Behind { behind, titles })) => {
                let why = "Nothing was changed, because other tasks wait now.";
                if let Some(mut open) = open.filter(|_| !behind.is_empty()) {
                    open.go(Step::Ways);
                    (open.behind, open.titles) = (behind, titles);
                    open.sending = false;
                    open.error = Some(why.to_owned());
                    self.behind = Some(open);
                } else {
                    self.tell_about(&about.project, Bottom::Wrong(why.to_owned()));
                }
                return;
            }
            Ok(other) => other.unexpected(),
            Err(error) => error,
        };
        let why = one_line(&why);
        if let Some(mut open) = open {
            open.sending = false;
            open.error = Some(sentence(&why));
            self.behind = Some(open);
        } else {
            // Whether they were changed is not known if the connection ended before the answer.
            let what = format!("About the tasks behind task {id}: {why}");
            self.tell_about(&about.project, Bottom::Wrong(what));
        }
    }

    /// Opens the dialog about the tasks `behind` another one, unless the user is doing
    /// something else by now. Then it is only said that they wait. If none does, that is only
    /// said if the user asked, so that it `is_wanted`.
    fn open_behind(
        &mut self,
        about: AboutBehind,
        behind: Behind,
        titles: Vec<String>,
        is_wanted: bool,
    ) {
        let AboutBehind { project, id, wants } = about;
        if behind.is_empty() {
            if is_wanted {
                let none = format!("No task waits for task {id}.");
                self.tell_about(&project, Bottom::Message(none));
            }
            return;
        }
        // On the board of a group, the open task can be one of another project.
        let is_shown = self.spaces.shown().project == project;
        let is_free = match self.top() {
            Top::Board | Top::Closed => true,
            Top::Details => is_shown,
            Top::Talk => is_shown && !self.types_to_the_agent(),
            _ => false,
        };
        let mut on_the_board = self.spaces.on_the_board().into_iter();
        let space = on_the_board.find(|space| space.project == project);
        let Some(number) = space.map(|space| space.number).filter(|_| is_free) else {
            let tasks = listed(&behind.changed_by(Way::DropAll));
            let helps = fill(self.settings.keys(), "<behind> on one of them helps.");
            let wait = format!("Still behind task {id}: {tasks}. {helps}");
            self.tell_about(&project, Bottom::Message(wants.told(wait)));
            return;
        };
        self.turn_to(number);
        self.behind = Some(Box::new(BehindForm {
            number: self.next_number(),
            project,
            id,
            behind,
            titles,
            step: Step::Ways,
            find: Field::line(),
            at: None,
            first: 0,
            error: None,
            sending: false,
            is_shown: false,
        }));
    }

    pub(crate) fn behind_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.behind.take() else {
            return;
        };
        let is_plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        match (form.step, key.code) {
            (Step::Ways, KeyCode::Esc) => return,
            (_, KeyCode::Esc) if form.sending => return,
            (_, KeyCode::Esc) => form.go(Step::Ways),
            _ if form.sending => {}
            // The one that was drawn as marked, also if it is not in the list by now.
            (Step::Other, KeyCode::Enter) => {
                if let Some(other) = form.at {
                    self.take_way(&mut form, Way::WaitFor(other));
                }
            }
            (_, KeyCode::Down) => self.step_behind(&mut form, 1),
            (_, KeyCode::Up) => self.step_behind(&mut form, -1),
            (Step::Other, _) => {
                let before = form.find.text().to_owned();
                form.find.key(key);
                if before != form.find.text() {
                    form.typed();
                }
            }
            _ if !is_plain => {}
            (Step::DropAll, KeyCode::Enter) => self.take_way(&mut form, Way::DropAll),
            (_, KeyCode::Char('j')) => self.step_behind(&mut form, 1),
            (_, KeyCode::Char('k')) => self.step_behind(&mut form, -1),
            (Step::Ways, KeyCode::Char('x')) => self.take_way(&mut form, Way::DoNotWait),
            (Step::Ways, KeyCode::Char('w')) => form.go(Step::Other),
            (Step::Ways, KeyCode::Char('D')) => form.go(Step::DropAll),
            _ => {}
        }
        self.behind = Some(form);
    }

    /// Asks the daemon to take `way` for exactly the tasks that the dialog shows.
    fn take_way(&mut self, form: &mut BehindForm, way: Way) {
        if !form.is_shown {
            return;
        }
        if let Err(error) = self.ensure_same_version() {
            form.error = Some(error);
            return;
        }
        form.error = None;
        form.sending = true;
        if let Some(space) = self.spaces.by_project_mut(&form.project) {
            space.behind_asked.insert(form.id, false);
        }
        let request = Request::PlanBehind {
            project: form.project.clone(),
            task: form.id,
            way: Some(way),
            seen: Some(form.behind.clone()),
        };
        let about = AboutBehind {
            project: form.project.clone(),
            id: form.id,
            wants: Wants::Take(form.number, way),
        };
        self.asks.push(Ask::daemon(request, Then::Behind(about)));
    }

    /// The open tasks that those of `form` can wait for instead and that match what the user
    /// looks for, the newest first. One that is stuck does not help: whatever waits for it is
    /// stuck too, and if it is one of them, they would wait for each other in a circle.
    pub(crate) fn others_to_wait_for(&self, form: &BehindForm) -> Vec<&Task> {
        let space = self.spaces.by_project(&form.project);
        let tasks = space.into_iter().flat_map(|space| space.live.tasks());
        let is_offered = |task: &&Task| !task.state.is_closed() && task.stuck_behind().is_empty();
        matching(tasks.filter(is_offered), form.find.text())
    }

    /// The marked one of these tasks.
    pub(crate) fn marked_behind(&self, form: &BehindForm) -> Option<TaskId> {
        let mut ids = self.others_to_wait_for(form).into_iter().map(|it| it.id);
        let first = ids.next();
        form.at.filter(|&at| ids.any(|id| id == at)).or(first)
    }

    /// Moves the mark in the list of the dialog, or the list if it has none. It stops at the
    /// ends.
    fn step_behind(&self, form: &mut BehindForm, steps: isize) {
        if form.step != Step::Other {
            // Drawing it stops it at its end.
            form.first = form.first.saturating_add_signed(steps);
            return;
        }
        let marked = self.marked_behind(form);
        let tasks = self.others_to_wait_for(form);
        let at = tasks.iter().position(|task| Some(task.id) == marked);
        let at = at.unwrap_or(0).saturating_add_signed(steps);
        let last = tasks.len().saturating_sub(1);
        form.at = tasks.get(at.min(last)).map(|task| task.id);
    }

    /// The wheel moves in the list of the dialog as the arrows do.
    pub(crate) fn scroll_behind(&mut self, steps: isize) {
        if let Some(mut form) = self.behind.take_if(|form| !form.sending) {
            self.step_behind(&mut form, steps);
            self.behind = Some(form);
        }
    }

    /// A click on another task marks it.
    pub(crate) fn mark_behind(&mut self, task: TaskId) {
        if let Some(form) = self.behind.as_mut().filter(|form| !form.sending) {
            form.at = Some(task);
        }
    }

    pub(crate) fn paste_behind(&mut self, pasted: &str) {
        let form = self.behind.as_mut();
        if let Some(form) = form.filter(|form| form.has_field() && !form.sending) {
            form.find.insert(pasted);
            form.typed();
        }
    }
}

/// Whether what waits for `task` waits for something that will not come.
fn is_given_up(task: &Task) -> bool {
    matches!(task.state, TaskState::Dropped | TaskState::Cleaned)
}

/// What is said after `way` was taken for these `tasks` behind the task `id`.
fn said(id: TaskId, way: Way, tasks: &str, keys: &Keys) -> String {
    match way {
        Way::DoNotWait => format!("Took task {id} away from {tasks}."),
        Way::WaitFor(other) => format!("Made {tasks} wait for task {other}."),
        Way::DropAll => format!("Dropped {tasks}. {}", fill(keys, SHOWS_CLOSED)),
    }
}
