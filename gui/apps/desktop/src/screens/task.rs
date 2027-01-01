//! A task in its window: what to look at, and what to do about it.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Pixels, Render, ScrollHandle,
    Subscription, Window, div, prelude::*, px,
};
use nook_app_model::action::Do;
use nook_app_model::clean::one_line;
use nook_app_model::details::{Item, Look, Section, sections};
use nook_app_model::nook_protocol::commits::TaskCommit;
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::notes::Notes;
use nook_app_model::review::{Lead, Reason, Review, has_news};
use nook_app_model::{Scope, TaskKey};

use super::{decide, issues};
use crate::keys;
use crate::nook::{Nook, ask, said};
use crate::shell::{self, next_waiting};
use crate::ui::button::switch;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{cross, sheet};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, mono, strong, words};

mod acts;
pub mod evidence;
mod list;
mod review;
pub mod sources;

use evidence::{Shown, Viewer, ViewerEvent};
pub(super) use list::where_it_stands;
pub(super) use review::is_path;

const WIDTH: f32 = 1080.;
const HEIGHT: f32 = 760.;
/// Left above and below it, so that the board stays in sight.
const AROUND: f32 = 88.;

/// For a task, and for a conversation about it.
#[must_use]
pub fn window_size(window: &Window) -> (Pixels, Pixels) {
    let size = window.viewport_size();
    (
        px(WIDTH).min(size.width - px(40.)),
        (size.height - px(AROUND)).min(px(HEIGHT)),
    )
}

pub fn open(key: TaskKey, window: &mut Window, cx: &mut App) {
    shell::with(window, cx, move |shell, window, cx| {
        let names_project = !matches!(shell.scope(), Scope::Project(_));
        let view = cx.new(|cx| TaskWindow::new(key, names_project, window, cx));
        shell::open(view, window, cx);
    });
}

/// Everything that was read of the task, and what follows from it.
struct Read {
    /// As it was then.
    task: Task,
    details: Arc<TaskDetails>,
    commits: Vec<TaskCommit>,
    review: Review,
    sections: Vec<Section>,
}

impl Read {
    fn new(task: Task, details: Arc<TaskDetails>, commits: Vec<TaskCommit>) -> Self {
        let review = Review::of(&task, &details);
        let sections = sections(&task, &details, &commits);
        Self {
            task,
            details,
            commits,
            review,
            sections,
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something of its own"
)]
pub struct TaskWindow {
    key: TaskKey,
    focus: FocusHandle,
    read: Option<Read>,
    /// Something happened while it was being read.
    is_stale: bool,
    is_reading: bool,
    failure: Option<String>,
    /// The reason that is shown, if one is.
    reason: Option<usize>,
    /// Another thing that is shown.
    look: Option<Look>,
    shows_seldom: bool,
    /// What is behind it shows several projects.
    names_project: bool,
    viewer: Entity<Viewer>,
    /// What should change.
    field: Entity<Field>,
    list: ScrollHandle,
    is_sent: bool,
    _subscriptions: [Subscription; 3],
}

impl TaskWindow {
    fn new(key: TaskKey, names_project: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let viewer = cx.new(|cx| Viewer::new(key.clone(), window, cx));
        let field = cx.new(|cx| Field::new("Say what should change", cx).rows(1, 6));
        let subscriptions = [
            cx.observe_in(&Nook::of(cx), window, |view, _, window, cx| {
                view.follow(window, cx);
            }),
            cx.subscribe_in(&viewer, window, |view, _, event, window, cx| match event {
                ViewerEvent::Shown(shown) => view.note_seen(shown, cx),
                ViewerEvent::Next(reason) => view.show_reason(*reason, window, cx),
            }),
            cx.subscribe_in(&field, window, |view, _, event, window, cx| {
                if matches!(event, FieldEvent::Submitted) {
                    view.reject(window, cx);
                }
            }),
        ];
        let mut view = Self {
            key,
            focus: cx.focus_handle(),
            read: None,
            is_stale: false,
            is_reading: false,
            failure: None,
            reason: None,
            look: None,
            shows_seldom: false,
            names_project,
            viewer,
            field,
            list: ScrollHandle::new(),
            is_sent: false,
            _subscriptions: subscriptions,
        };
        view.load(window, cx);
        view
    }

    fn task<'a>(&self, cx: &'a App) -> Option<&'a Task> {
        Nook::read(cx).snapshot().task(&self.key)
    }

    /// Reads the details again once something happened to the task.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task(cx).cloned() else {
            return;
        };
        let Some(read) = &mut self.read else {
            return cx.notify();
        };
        if has_news(&read.task, &task) {
            read.review = Review::of(&task, &read.details);
            read.task = task;
            self.is_stale = true;
            self.load(window, cx);
        }
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_reading {
            return;
        }
        let Some(task) = self.task(cx).cloned() else {
            return;
        };
        self.is_reading = true;
        self.is_stale = false;
        let key = self.key.clone();
        ask(
            move |machine| {
                let details = machine.details(&key)?;
                // A task without a branch has none to read.
                let commits = machine.commits(&key).unwrap_or_default();
                Ok((key, Read::new(task, Arc::new(details), commits)))
            },
            |view: &mut Self, answer, window, cx| {
                view.is_reading = false;
                match answer {
                    Ok((key, read)) if key == view.key => view.take(read, window, cx),
                    Ok(_) => view.load(window, cx),
                    Err(failure) => view.failure = Some(said(&failure)),
                }
                if view.is_stale {
                    view.load(window, cx);
                }
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn take(&mut self, mut read: Read, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = None;
        // It can have gone on while the details were on their way.
        if let Some(task) = self.task(cx).filter(|task| has_news(&read.task, task)) {
            read = Read::new(task.clone(), Arc::clone(&read.details), read.commits);
            self.is_stale = true;
        }
        let before = self.read.take();
        let id = before.as_ref().zip(self.reason);
        let id = id.and_then(|(read, at)| Some(read.review.reasons.get(at)?.id.clone()));
        let run = read.review.run;
        let notes_of = read.review.has(Do::Reject).then_some(run);
        let same = id.and_then(|id| read.review.reasons.iter().position(|it| it.id == id));
        let has_reasons = !read.review.reasons.is_empty();
        self.read = Some(read);
        self.viewer
            .update(cx, |viewer, cx| viewer.take_notes_of(notes_of, cx));
        match (same, self.look.is_some()) {
            (Some(at), _) => self.show_reason(at, window, cx),
            (None, true) => {}
            (None, false) if has_reasons => {
                let first = self.next_unseen(cx).unwrap_or(0);
                self.show_reason(first, window, cx);
            }
            (None, false) => {
                self.reason = None;
                if let Some(look) = self.first_look() {
                    self.show_look(look, window, cx);
                }
            }
        }
    }

    /// For a task without a reason: what its agent or its gate writes now, or else what it changed.
    fn first_look(&self) -> Option<Look> {
        let read = self.read.as_ref()?;
        let looks = || {
            read.sections
                .iter()
                .flat_map(|section| &section.items)
                .map(|it| &it.look)
        };
        let grows = looks().rfind(|look| matches!(look, Look::Log { grows: true, .. }));
        let changes = || looks().find(|look| matches!(look, Look::Changes | Look::File { .. }));
        grows.or_else(changes).or_else(|| looks().next()).cloned()
    }

    fn next_unseen(&self, cx: &App) -> Option<usize> {
        let review = &self.read.as_ref()?.review;
        let nook = Nook::read(cx);
        review.next_unseen(self.reason, |reason| {
            nook.has_seen(&self.key, review, reason)
        })
    }

    fn reasons(&self) -> &[Reason] {
        self.read.as_ref().map_or(&[], |read| &read.review.reasons)
    }

    fn show_reason(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reason) = self.reasons().get(at) else {
            return;
        };
        let shown = reason.evidence.first().map(Shown::from);
        self.reason = Some(at);
        self.look = None;
        if let Some(shown) = shown {
            self.viewer
                .update(cx, |viewer, cx| viewer.show(shown, window, cx));
        }
        cx.notify();
    }

    fn show_look(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_of(&look) else {
            return;
        };
        self.reason = None;
        self.look = Some(look);
        self.viewer
            .update(cx, |viewer, cx| viewer.show(shown, window, cx));
        cx.notify();
    }

    fn item_of(&self, look: &Look) -> Option<&Item> {
        let read = self.read.as_ref()?;
        let mut items = read.sections.iter().flat_map(|section| &section.items);
        items.find(|item| item.look == *look)
    }

    fn shown_of(&self, look: &Look) -> Option<Shown> {
        let item = self.item_of(look)?;
        let has_failed =
            { item.mark }.is_some_and(|(_, tone)| tone == nook_app_model::card::Tone::Stopped);
        Some(match look {
            Look::Text(text) => Shown::Text {
                title: item.name.clone(),
                text: text.clone(),
            },
            Look::Log { step, grows } => Shown::Log {
                step: step.clone(),
                title: format!("Log of {}", item.name),
                has_failed,
                grows: *grows,
            },
            Look::File { path, .. } => Shown::File {
                path: path.clone(),
                line: None,
            },
            Look::Changes => Shown::Changes,
            Look::Commit { hash } => Shown::Commit {
                hash: hash.clone(),
                title: item.name.clone(),
            },
            Look::History => Shown::History,
        })
    }

    /// The evidence of the reason is on the screen now.
    fn note_seen(&mut self, shown: &Shown, cx: &mut Context<Self>) {
        let Some((read, at)) = self.read.as_ref().zip(self.reason) else {
            return;
        };
        let Some(reason) = read.review.reasons.get(at) else {
            return;
        };
        if reason.evidence.first().map(Shown::from).as_ref() == Some(shown) {
            Nook::of(cx).update(cx, |nook, cx| {
                nook.note_seen(&self.key, &read.review, reason, cx);
            });
        }
    }

    fn go_to(&mut self, key: TaskKey, window: &mut Window, cx: &mut Context<Self>) {
        let to = key.clone();
        shell::with(window, cx, move |shell, window, cx| {
            shell.show(&to, window, cx);
        });
        self.viewer
            .update(cx, |viewer, cx| viewer.go_to(key.clone(), cx));
        self.field.update(cx, |field, cx| field.set_text("", cx));
        self.key = key;
        (self.read, self.reason, self.look) = (None, None, None);
        (self.failure, self.shows_seldom) = (None, false);
        window.focus(&self.focus, cx);
        self.load(window, cx);
        cx.notify();
    }

    fn next_task(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        match next_waiting(Some(&self.key), by, cx) {
            Some(key) if key != self.key => self.go_to(key, window, cx),
            _ => shell::say("Nothing else needs you.", window, cx),
        }
    }

    fn act(&mut self, by: Do, window: &mut Window, cx: &mut Context<Self>) {
        if by == Do::Reject && !self.what_is_wrong(cx).is_empty() {
            return self.reject(window, cx);
        }
        let details = self.read.as_ref().map(|read| Arc::clone(&read.details));
        decide::start(&self.key, by, details, window, cx);
    }

    fn notes<'a>(&self, cx: &'a App) -> Option<&'a Notes> {
        Nook::read(cx).notes(&self.key, self.read.as_ref()?.review.run)
    }

    /// The notes on lines, and what was written below them.
    fn what_is_wrong(&self, cx: &App) -> String {
        let notes = self.notes(cx).map_or_else(String::new, Notes::reason);
        let text = self.field.read(cx).text().trim();
        let parts = [notes.as_str(), text]
            .into_iter()
            .filter(|part| !part.is_empty());
        parts.collect::<Vec<_>>().join("\n")
    }

    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.what_is_wrong(cx);
        let Some(read) = self.read.as_ref().filter(|_| !self.is_sent) else {
            return;
        };
        if reason.is_empty() {
            return self.act(Do::Reject, window, cx);
        }
        let run = read.review.run;
        let details = Arc::clone(&read.details);
        self.is_sent = true;
        decide::reject(
            &self.key,
            details,
            reason,
            move |view: &mut Self, is_done, _, cx| {
                view.is_sent = false;
                // Otherwise, nothing of what was written is lost.
                if is_done {
                    view.field.update(cx, |field, cx| field.set_text("", cx));
                    let key = view.key.clone();
                    Nook::of(cx).update(cx, |nook, cx| {
                        nook.change_notes(&key, run, Notes::clear, cx);
                    });
                }
                cx.notify();
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Does what the button that stands out says.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(read), notes) = (&self.read, self.notes(cx).cloned().unwrap_or_default()) else {
            return;
        };
        let nook = Nook::read(cx);
        let is_seen = |reason: &Reason| nook.has_seen(&self.key, &read.review, reason);
        match read.review.lead(self.reason, &notes, is_seen) {
            Some(Lead::Reject { .. }) => self.reject(window, cx),
            Some(Lead::Next { reason }) => self.show_reason(reason, window, cx),
            Some(Lead::Do(step)) => {
                if let Some(by) = step.by {
                    self.act(by, window, cx);
                }
            }
            None => {}
        }
    }

    fn step_reason(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(count) = isize::try_from(self.reasons().len()) else {
            return;
        };
        if count > 0 {
            let at = self
                .reason
                .map_or(0, |at| at.cast_signed() + by)
                .rem_euclid(count);
            self.show_reason(at.cast_unsigned(), window, cx);
        }
    }

    fn scroll(&mut self, rows: f32, cx: &mut Context<Self>) {
        self.viewer
            .update(cx, |viewer, cx| viewer.scroll_by(px(rows * 20.), cx));
    }

    /// The reasons stand beside each other with their evidence, unless everything is shown.
    fn is_review(&self, cx: &App) -> bool {
        !Nook::read(cx).shows_all_details() && !self.reasons().is_empty()
    }

    fn change_view(cx: &mut Context<Self>) {
        Nook::of(cx).update(cx, |nook, cx| {
            let shows_all = !nook.shows_all_details();
            nook.show_all_details(shows_all, cx);
        });
        cx.notify();
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let nook = Nook::read(cx);
        let snapshot = nook.snapshot();
        let task = self.task(cx);
        let title = task.map_or_else(String::new, |task| one_line(&task.title()));
        let about = task.map(|task| {
            let project = snapshot.project(&self.key.project);
            let mut parts = vec![match project.filter(|_| self.names_project) {
                Some(project) => format!("{} · Task {}", project.label, task.id),
                None => format!("Task {}", task.id),
            }];
            if task.runs > 1 {
                parts.push(format!("run {}", task.runs));
            }
            parts.push(nook_app_model::card::Card::of(task, nook.now()).age);
            let diff = self
                .read
                .as_ref()
                .and_then(|read| read.details.diff.as_ref());
            match diff.map_or(0, |diff| diff.files.len()) {
                0 => {}
                1 => parts.push("1 file".to_owned()),
                files => parts.push(format!("{files} files")),
            }
            parts.join(" · ")
        });
        let waiting = snapshot.waiting();
        let place = waiting.iter().position(|key| *key == self.key);
        let next = match (place, waiting.len()) {
            (_, 0) | (Some(_), 1) => None,
            (Some(at), count) => Some(format!("{} of {count}, next task ›", at + 1)),
            (None, count) => Some(format!("{count} need you, next task ›")),
        };
        let view = cx.entity().downgrade();
        let views = (!self.reasons().is_empty()).then(|| {
            let shown = usize::from(!self.is_review(cx));
            switch(
                "view",
                ["Review", "All details"],
                shown,
                move |to, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if usize::from(!view.is_review(cx)) != to {
                            Self::change_view(cx);
                        }
                    });
                },
            )
        });
        let (muted, ink) = (theme.muted, theme.ink);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .h(px(48.))
            .pl(px(20.))
            .pr(px(12.))
            .child(strong(title, 16., theme.ink).truncate())
            .children(about.map(|about| mono(about, 11.5, theme.muted).flex_none()))
            .child(div().flex_1())
            .children(next.map(|next| {
                div()
                    .id("next-task")
                    .flex_none()
                    .cursor_pointer()
                    .child(words(next, 12.5, muted).hover(move |style| style.text_color(ink)))
                    .on_click(cx.listener(|view, _, window, cx| view.next_task(1, window, cx)))
            }))
            .children(views)
            .child(cross(cx))
    }
}

impl Focusable for TaskWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TaskWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (width, height) = window_size(window);
        let body = match (&self.failure, &self.read) {
            (Some(why), None) => says(why, theme.red).into_any_element(),
            (None, None) if self.task(cx).is_none() => {
                says("The task is not there anymore.", theme.muted).into_any_element()
            }
            (None, None) => says("Reading…", theme.dim).into_any_element(),
            _ if self.is_review(cx) => self.review(cx).into_any_element(),
            _ => self.everything(cx).into_any_element(),
        };
        let key = self.key.clone();
        let on_github = self.key.clone();
        sheet(cx)
            .id("task")
            .key_context("Task")
            .track_focus(&self.focus)
            .w(width)
            .h(height)
            .on_action(cx.listener(|view, _: &keys::NextReason, window, cx| {
                view.step_reason(1, window, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::PreviousReason, window, cx| {
                view.step_reason(-1, window, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::NextWaiting, window, cx| {
                view.next_task(1, window, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::PreviousWaiting, window, cx| {
                view.next_task(-1, window, cx);
            }))
            .on_action(cx.listener(|_, _: &keys::ChangeView, _, cx| Self::change_view(cx)))
            .on_action(cx.listener(|view, _: &keys::ChangeSides, _, cx| {
                view.viewer.update(cx, Viewer::change_sides);
            }))
            .on_action(cx.listener(|view, _: &keys::Up, window, cx| view.step_item(-1, window, cx)))
            .on_action(
                cx.listener(|view, _: &keys::Down, window, cx| view.step_item(1, window, cx)),
            )
            .on_action(cx.listener(|view, _: &keys::PageUp, _, cx| view.scroll(-15., cx)))
            .on_action(cx.listener(|view, _: &keys::PageDown, _, cx| view.scroll(15., cx)))
            .on_action(cx.listener(|view, _: &keys::First, _, cx| view.scroll(-1e6, cx)))
            .on_action(cx.listener(|view, _: &keys::Last, _, cx| view.scroll(1e6, cx)))
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| view.go_on(window, cx)))
            .on_action(cx.listener(|view, act: &keys::Act, window, cx| view.act(act.0, window, cx)))
            .on_action(cx.listener(|view, _: &keys::Close, window, cx| {
                // First what is being written, and then the window.
                let is_writing = view
                    .viewer
                    .update(cx, |viewer, cx| viewer.finish_note(false, window, cx));
                if is_writing || view.field.focus_handle(cx).is_focused(window) {
                    window.focus(&view.focus, cx);
                } else {
                    shell::close(window, cx);
                }
            }))
            .on_action(move |_: &keys::ReadIssue, window, cx| {
                issues::read_of_task(&key, window, cx);
            })
            .on_action(move |_: &keys::OpenOnGitHub, window, cx| {
                decide::open_on_github(&on_github, window, cx);
            })
            .child(self.head(cx))
            .child(body)
    }
}

fn says(text: &str, color: gpui::Hsla) -> gpui::Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p(px(40.))
        .child(line(text.to_owned(), 15., color).whitespace_normal())
}
