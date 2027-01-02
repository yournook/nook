//! A task in its window: what to look at, and what to do about it.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Pixels, Render, ScrollHandle,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use nook_app_model::action::Do;
use nook_app_model::clean::one_line;
use nook_app_model::details::{Item, Look, Section, sections};
use nook_app_model::nook_protocol::commits::TaskCommit;
use nook_app_model::nook_protocol::open_terminal;
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::notes::Notes;
use nook_app_model::review::{Attempt, Lead, Reason, Review, has_news};
use nook_app_model::{Scope, Snapshot, TaskKey};
use nook_words::say;

use super::sending::Drawn;
use super::{decide, issues, talk};
use crate::keys;
use crate::nook::{Nook, Rejection, ask, said};
use crate::shell::{self, Shell, next_waiting, waiting_after};
use crate::ui::button::switch;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{cross, sheet};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::{Toggle, toggle};
use crate::ui::words::{line, mono, words};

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

/// The window of a task that asks to do something about it.
pub struct Asker {
    pub window: WeakEntity<TaskWindow>,
    /// Those that the person sees, if they see any.
    pub details: Option<Arc<TaskDetails>>,
}

/// A decision that the person made in the window of a task, which ends their turn.
pub(super) struct Turn {
    window: WeakEntity<TaskWindow>,
    task: TaskKey,
    /// What needed the person after the task, as it was then: the task leaves that row.
    after: Vec<TaskKey>,
    /// What the person had done and written by then.
    touches: u64,
    draft: String,
    /// The state that they decided about.
    state_event: Option<u64>,
}

impl Turn {
    pub fn of(window: WeakEntity<TaskWindow>, task: &TaskKey, cx: &App) -> Self {
        Self {
            window,
            task: task.clone(),
            after: waiting_after(task, cx),
            touches: shell::touches(cx),
            draft: Nook::read(cx).draft(task).to_owned(),
            state_event: { Nook::read(cx).snapshot().task(task) }.map(|task| task.state_event),
        }
    }

    /// Once it is sent and done, without a dialog.
    pub fn end(self, window: &mut Window, cx: &mut App) {
        self.leave(
            |shell, turn| !shell.went_on(turn.touches, false),
            window,
            cx,
        );
    }

    /// Once its dialog is closed. If that `was_in_front` until then, what the person did was there.
    pub fn end_with_dialog(self, was_in_front: bool, window: &mut Window, cx: &mut App) {
        let may =
            move |shell: &Shell, turn: &Self| was_in_front || !shell.went_on(turn.touches, true);
        self.leave(may, window, cx);
    }

    /// Closes the window, or goes on in it to the next task, unless the person went on to something
    /// else by now, or does something in it.
    fn leave(
        self,
        may: impl FnOnce(&Shell, &Self) -> bool + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(state_event) = self.state_event {
            Nook::of(cx).update(cx, |nook, _| nook.note_done(&self.task, state_event));
        }
        shell::with(window, cx, move |shell, window, cx| {
            let Some(view) = shell.front::<TaskWindow>() else {
                return;
            };
            if view.downgrade() != self.window || view.read(cx).key != self.task {
                return;
            }
            let draft = Nook::read(cx).draft(&self.task);
            let writes_more = !draft.is_empty() && draft != self.draft;
            if writes_more || !may(shell, &self) {
                return;
            }
            match self.next(cx) {
                Some(next) => view.update(cx, |view, cx| view.go_to(next, window, cx)),
                None => shell.close_top(window, cx),
            }
            shell.hush(cx);
        });
    }

    fn next(&self, cx: &App) -> Option<TaskKey> {
        let nook = Nook::read(cx);
        if !nook.opens_next_task() {
            return None;
        }
        let waiting = nook.left_to_decide();
        let mut still = self.after.iter().filter(|key| waiting.contains(key));
        let next = still.next();
        next.or_else(|| waiting.iter().find(|key| **key != self.task))
            .cloned()
    }
}

/// What happens to the window after a decision, the same for every task until the app quits.
pub(super) fn next_task_switch(cx: &App) -> Toggle {
    let is_on = Nook::read(cx).opens_next_task();
    toggle(
        "next-task",
        say!("Open the next task"),
        is_on,
        |is_on, _, cx| {
            Nook::of(cx).update(cx, |nook, cx| nook.open_next_task(is_on, cx));
        },
    )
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

/// Why the details could not be read.
struct Failed {
    why: String,
    /// With anything newer than this, they are read again.
    snapshot: Arc<Snapshot>,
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

pub struct TaskWindow {
    key: TaskKey,
    focus: FocusHandle,
    read: Option<Read>,
    /// Something happened while it was being read.
    is_stale: bool,
    /// The task whose details are on their way.
    reading: Option<TaskKey>,
    failure: Option<Failed>,
    /// The reason that is shown, if one is.
    reason: Option<usize>,
    /// Another thing that is shown.
    look: Option<Look>,
    /// Its name. A text that is read again is another one with the same name.
    look_name: String,
    shows_seldom: bool,
    /// What is behind it shows several projects.
    names_project: bool,
    viewer: Entity<Viewer>,
    /// What should change.
    field: Entity<Field>,
    /// The same, as it was kept last. Another window of the task can have changed or sent it.
    kept: String,
    /// What was read of the task.
    drawn: Drawn,
    list: ScrollHandle,
    _subscriptions: [Subscription; 4],
}

impl TaskWindow {
    /// More about the `reason`, as of now.
    fn says(&self, reason: &Reason, cx: &App) -> Option<String> {
        match self.task(cx) {
            Some(task) => reason.says_now(task, Nook::read(cx).now()),
            None => reason.says.clone(),
        }
    }

    /// On a line of the diff.
    #[must_use]
    pub fn is_writing_note(&self, cx: &App) -> bool {
        self.viewer.read(cx).is_writing(cx)
    }

    fn new(key: TaskKey, names_project: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let viewer = cx.new(|cx| Viewer::new(key.clone(), window, cx));
        let draft = Nook::read(cx).draft(&key).to_owned();
        let field = cx.new(|cx| {
            let mut field = Field::new(|| say!("Say what should change"), cx).rows(1, 6);
            field.set_text(draft.as_str(), cx);
            field
        });
        let subscriptions = [
            cx.observe_in(&Nook::of(cx), window, |view, _, window, cx| {
                view.follow(window, cx);
            }),
            cx.subscribe_in(&viewer, window, |view, _, event, window, cx| match event {
                ViewerEvent::Shown(shown, attempt) => view.note_seen(shown, attempt, window, cx),
                ViewerEvent::Next(reason) => view.show_reason(*reason, window, cx),
            }),
            cx.subscribe_in(&field, window, |view, _, event, window, cx| match event {
                FieldEvent::Submitted => view.reject(window, cx),
                FieldEvent::Changed => view.keep_text(cx),
            }),
            cx.observe_window_activation(window, |view, _, cx| {
                view.viewer.update(cx, Viewer::tell_again);
            }),
        ];
        let mut view = Self {
            key,
            focus: cx.focus_handle(),
            read: None,
            is_stale: false,
            reading: None,
            failure: None,
            reason: None,
            look: None,
            look_name: String::new(),
            shows_seldom: false,
            names_project,
            viewer,
            field,
            kept: draft,
            drawn: Drawn::default(),
            list: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        view.load(window, cx);
        view
    }

    fn task<'a>(&self, cx: &'a App) -> Option<&'a Task> {
        Nook::read(cx).snapshot().task(&self.key)
    }

    fn keep_text(&mut self, cx: &mut Context<Self>) {
        self.field.read(cx).text().clone_into(&mut self.kept);
        // Before the details are read, there is no field on the screen.
        if let Some(attempt) = self.attempt() {
            Nook::of(cx).update(cx, |nook, cx| {
                nook.keep_draft(&self.key, &attempt, &self.kept, cx);
            });
        }
    }

    fn follow_text(&mut self, cx: &mut Context<Self>) {
        let draft = Nook::read(cx).draft(&self.key);
        if self.kept != draft {
            draft.clone_into(&mut self.kept);
            let text = self.kept.as_str();
            self.field.update(cx, |field, cx| field.set_text(text, cx));
        }
    }

    /// Reads the details again once something happened to the task, or after a failure.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.follow_text(cx);
        self.viewer.update(cx, Viewer::follow_notes);
        let Some(task) = self.task(cx).cloned() else {
            return;
        };
        if let Some(read) = &mut self.read
            && has_news(&read.task, &task)
        {
            read.review = Review::of(&task, &read.details);
            read.task = task;
            self.is_stale = true;
        }
        let snapshot = Nook::read(cx).snapshot();
        let can_be_read =
            |failed: &Failed| snapshot.link.is_online() && !Arc::ptr_eq(snapshot, &failed.snapshot);
        if self.is_stale || self.failure.as_ref().is_some_and(can_be_read) {
            self.load(window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.as_ref() == Some(&self.key) {
            return;
        }
        let Some(task) = self.task(cx).cloned() else {
            return;
        };
        let key = self.key.clone();
        self.reading = Some(key.clone());
        self.is_stale = false;
        let snapshot = Arc::clone(Nook::read(cx).snapshot());
        let of = key.clone();
        ask(
            move |machine| {
                let details = machine.details(&of)?;
                // A task without a branch has none to read.
                let commits = machine.commits(&of).unwrap_or_default();
                Ok(Read::new(task, Arc::new(details), commits))
            },
            move |view: &mut Self, answer, window, cx| {
                // That of another task is not waited for.
                if view.key != key {
                    return;
                }
                view.reading = None;
                match answer {
                    Ok(read) => view.take(read, window, cx),
                    Err(failure) => {
                        let why = said(&failure);
                        view.failure = Some(Failed { why, snapshot });
                    }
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
        let (attempt, takes_notes) = (Attempt::of(&read.details), read.review.has(Do::Reject));
        let same = id.and_then(|id| read.review.reasons.iter().position(|it| it.id == id));
        let has_reasons = !read.review.reasons.is_empty();
        self.read = Some(read);
        self.viewer
            .update(cx, |viewer, cx| viewer.follow(attempt, takes_notes, cx));
        match (same, self.same_look()) {
            (Some(at), _) => self.show_reason(at, window, cx),
            (None, Some(look)) => self.show_look(look, window, cx),
            (None, None) if has_reasons => {
                let first = self.next_unseen(cx).unwrap_or(0);
                self.show_reason(first, window, cx);
            }
            (None, None) => {
                (self.reason, self.look) = (None, None);
                if let Some(look) = self.first_look() {
                    self.show_look(look, window, cx);
                }
            }
        }
    }

    /// What was shown, as it is among what was read now.
    fn same_look(&self) -> Option<Look> {
        let before = self.look.as_ref()?;
        let sections = self.read.as_ref()?.sections.iter();
        let mut items = sections.flat_map(|section| &section.items);
        let same = items.find(|item| match (&item.look, before) {
            (Look::Log { step: now, .. }, Look::Log { step, .. }) => now == step,
            (Look::File { path: now, .. }, Look::File { path, .. }) => now == path,
            (Look::Text(_), Look::Text(_)) => item.name == self.look_name,
            (now, before) => now == before,
        });
        same.map(|item| item.look.clone())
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
        let Some((name, shown)) = self.shown_of(&look) else {
            return;
        };
        self.reason = None;
        (self.look, self.look_name) = (Some(look), name);
        self.viewer
            .update(cx, |viewer, cx| viewer.show(shown, window, cx));
        cx.notify();
    }

    fn item_of(&self, look: &Look) -> Option<&Item> {
        let read = self.read.as_ref()?;
        let mut items = read.sections.iter().flat_map(|section| &section.items);
        items.find(|item| item.look == *look)
    }

    fn shown_of(&self, look: &Look) -> Option<(String, Shown)> {
        let item = self.item_of(look)?;
        let has_failed =
            { item.mark }.is_some_and(|(_, tone)| tone == nook_app_model::card::Tone::Stopped);
        let shown = match look {
            Look::Text(text) => Shown::Text {
                title: item.name.clone(),
                text: text.clone(),
            },
            Look::Log { step, grows } => Shown::Log {
                step: step.clone(),
                title: say!("Log of {name}", name = item.name),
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
        };
        Some((item.name.clone(), shown))
    }

    /// The evidence of the reason is on the screen now. It counts once the person looks at the app,
    /// and only if the reason is of the same attempt.
    fn note_seen(
        &mut self,
        shown: &Shown,
        attempt: &Attempt,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((read, at)) = self.read.as_ref().zip(self.reason) else {
            return;
        };
        let Some(reason) = read.review.reasons.get(at) else {
            return;
        };
        let is_it = reason.evidence.first().map(Shown::from).as_ref() == Some(shown);
        if is_it && Attempt::of(&read.details) == *attempt && window.is_window_active() {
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
        self.keep_text(cx);
        self.key = key;
        self.follow_text(cx);
        (self.read, self.reason, self.look) = (None, None, None);
        self.drawn = Drawn::default();
        (self.failure, self.shows_seldom) = (None, false);
        (self.reading, self.is_stale) = (None, false);
        window.focus(&self.focus, cx);
        self.load(window, cx);
        cx.notify();
    }

    fn next_task(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        match next_waiting(Some(&self.key), by, cx) {
            Some(key) if key != self.key => self.go_to(key, window, cx),
            _ => shell::say(say!("Nothing else needs you."), window, cx),
        }
    }

    fn act(&mut self, by: Do, window: &mut Window, cx: &mut Context<Self>) {
        if by == Do::Reject {
            // A note that is still open belongs to it.
            self.viewer
                .update(cx, |viewer, cx| viewer.finish_note(true, window, cx));
        }
        let written = self.rejection(cx).filter(|_| by == Do::Reject);
        if let Some(written) = written.filter(|it| !it.reason().is_empty()) {
            if written.text.trim().is_empty() || self.is_review(cx) {
                return self.reject(window, cx);
            }
            // Only there can the person read what they would send.
            Self::change_view(cx);
            return window.focus(&self.field.focus_handle(cx), cx);
        }
        let asker = Asker {
            window: cx.weak_entity(),
            details: self.read.as_ref().map(|read| Arc::clone(&read.details)),
        };
        decide::start(&self.key, by, Some(asker), window, cx);
    }

    fn attempt(&self) -> Option<Attempt> {
        Some(Attempt::of(&self.read.as_ref()?.details))
    }

    fn notes<'a>(&self, cx: &'a App) -> Option<&'a Notes> {
        Nook::read(cx).notes(&self.key, &self.attempt()?)
    }

    /// Everything that the person wrote about what is shown.
    fn rejection(&self, cx: &App) -> Option<Rejection> {
        Some(Rejection {
            task: self.key.clone(),
            attempt: self.attempt()?,
            notes: self.notes(cx).cloned().unwrap_or_default(),
            text: self.field.read(cx).text().to_owned(),
        })
    }

    fn is_rejected(&self, cx: &App) -> bool {
        Nook::read(cx).is_rejected(&self.key)
    }

    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A note that is still open belongs to it.
        self.viewer
            .update(cx, |viewer, cx| viewer.finish_note(true, window, cx));
        let Some((sent, read)) = self.rejection(cx).zip(self.read.as_ref()) else {
            return;
        };
        if sent.reason().is_empty() {
            return self.act(Do::Reject, window, cx);
        }
        let details = Arc::clone(&read.details);
        decide::reject(sent, details, window, cx);
    }

    /// Does what the button that stands out says.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.drawn.takes_enter(cx) {
            return;
        }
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
            let mut parts = { project.filter(|_| self.names_project) }
                .map_or_else(Vec::new, |project| vec![project.label.clone()]);
            parts.push(say!("Task {id}", id = task.id));
            if task.runs > 1 {
                parts.push(say!("run {number}", number = task.runs));
            }
            parts.push(nook_app_model::card::Card::of(task, nook.now()).age);
            let diff = self
                .read
                .as_ref()
                .and_then(|read| read.details.diff.as_ref());
            match diff.map_or(0, |diff| diff.files.len()) {
                0 => {}
                files => {
                    parts.push(say!(one "{count} file", many "{count} files", count = files));
                }
            }
            parts.join(" · ")
        });
        let waiting = snapshot.waiting();
        let place = waiting.iter().position(|key| *key == self.key);
        let next = match (place, waiting.len()) {
            (_, 0) | (Some(_), 1) => None,
            (Some(at), count) => Some(say!(
                "{place} of {total}, next task ›",
                place = at + 1,
                total = count
            )),
            (None, count) => Some(say!(
                one "{count} needs you, next task ›",
                many "{count} need you, next task ›",
                count = count
            )),
        };
        let view = cx.entity().downgrade();
        let views = (!self.reasons().is_empty()).then(|| {
            let shown = usize::from(!self.is_review(cx));
            switch(
                "view",
                [say!("Review"), say!("All details")],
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
        let of = self.key.clone();
        let terminal = task.filter(|task| task.why_no_terminal().is_none());
        let terminal = terminal.map(|_| {
            div()
                .id("terminal")
                .flex_none()
                .cursor_pointer()
                .child(
                    words(open_terminal::open(), 12.5, muted).hover(move |it| it.text_color(ink)),
                )
                .on_click(move |_, window, cx| talk::open_terminal_of_task(&of, window, cx))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .h(px(48.))
            .pl(px(20.))
            .pr(px(12.))
            .child(words(title, 16., theme.ink).truncate())
            .children(about.map(|about| mono(about, 11.5, theme.muted).flex_none()))
            .child(div().flex_1())
            .children(terminal)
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
        if self.read.is_some() {
            self.drawn.draw(cx);
        }
        let body = match (&self.failure, &self.read) {
            (Some(failed), None) => says(&failed.why, theme.red).into_any_element(),
            (None, None) if self.task(cx).is_none() => {
                says(say!("The task is not there anymore."), theme.muted).into_any_element()
            }
            (None, None) => says(say!("Reading…"), theme.dim).into_any_element(),
            _ if self.is_review(cx) => self.review(cx).into_any_element(),
            _ => self.everything(cx).into_any_element(),
        };
        let old = self.failure.as_ref().filter(|_| self.read.is_some());
        let old = old.map(|failed| say!("What is below is from before. {why}", why = failed.why));
        let key = self.key.clone();
        let (on_github, in_worktree) = (self.key.clone(), self.key.clone());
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
            .on_action(move |_: &keys::OpenTerminalOfTask, window, cx| {
                talk::open_terminal_of_task(&in_worktree, window, cx);
            })
            .on_action(move |_: &keys::OpenOnGitHub, window, cx| {
                decide::open_on_github(&on_github, window, cx);
            })
            .child(self.head(cx))
            .children(old.map(|says| words(says, 13., theme.red).px(px(20.)).pb(px(10.))))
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

#[cfg(test)]
mod tests;
