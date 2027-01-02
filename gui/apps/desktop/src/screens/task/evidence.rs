//! What shows a reason, or anything else of a task: changes, a log, or a text. It is read from the
//! daemon when it is shown.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, Focusable as _, FontWeight, Pixels,
    Render, RenderOnce, SharedString, Task, Window, div, prelude::*, px,
};
use nook_app_model::TaskKey;
use nook_app_model::card::Mark;
use nook_app_model::clean::one_line;
use nook_app_model::diff::Patch;
use nook_app_model::log::GrowingLog;
use nook_app_model::nook_client::history::{Part, Room, of_task};
use nook_app_model::nook_protocol::timeline::Timeline;
use nook_app_model::notes::LinePlace;
use nook_app_model::review::{Attempt, Evidence};
use nook_words::say;

use super::review::is_path;
use super::sources::{Diff, Kind, Text};
use crate::nook::{Nook, ask, said};
use crate::ui::button::{button, switch};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::fonts;
use crate::ui::lines::{Lines, LinesEvent, Source};
use crate::ui::mark::{dot, sign};
use crate::ui::scrollbar::Tick;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, mono, strong, words};
use crate::written::{self, Notes, Written};

/// How often a log that still grows is read again.
const GROWS: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Text {
        title: String,
        text: String,
    },
    Log {
        step: String,
        title: String,
        has_failed: bool,
        grows: bool,
    },
    File {
        path: String,
        line: Option<u32>,
    },
    Files {
        paths: Vec<String>,
    },
    Changes,
    Commit {
        hash: String,
        title: String,
    },
    History,
    Page {
        url: String,
    },
}

impl From<&Evidence> for Shown {
    fn from(evidence: &Evidence) -> Self {
        match evidence {
            Evidence::File { path, line } => Self::File {
                path: path.clone(),
                line: *line,
            },
            Evidence::Files { paths } => Self::Files {
                paths: paths.clone(),
            },
            Evidence::Changes => Self::Changes,
            Evidence::Log { step, name } => Self::Log {
                step: step.clone(),
                title: say!("Log of {name}", name),
                // It is there because it says what is wrong.
                has_failed: true,
                grows: false,
            },
            Evidence::Text { title, text } => Self::Text {
                title: title.clone(),
                text: text.clone(),
            },
            Evidence::Page { url } => Self::Page { url: url.clone() },
        }
    }
}

impl Shown {
    fn title(&self) -> String {
        match self {
            Self::Text { title, .. } | Self::Log { title, .. } | Self::Commit { title, .. } => {
                title.clone()
            }
            Self::File { path, .. } => one_line(path),
            Self::Files { paths } => one_line(&paths.join(", ")),
            Self::Changes => say!("All changes").to_owned(),
            Self::History => say!("History").to_owned(),
            Self::Page { .. } => say!("On GitHub").to_owned(),
        }
    }
}

enum Content {
    Reading,
    Failed(SharedString),
    Patch(Arc<Patch>),
    Log(Log),
    Lines,
    Page(String),
}

#[derive(Default)]
struct Log {
    /// `None` while more of it is being read.
    read: Option<GrowingLog>,
    /// Whether its failures are marked. `None` until it was drawn once.
    marks: Option<bool>,
}

/// What is being written on a line.
struct Writing {
    attempt: Attempt,
    place: LinePlace,
    row: usize,
    field: Entity<Field>,
}

pub enum ViewerEvent {
    /// It is on the screen now, as it is in this attempt.
    Shown(Shown, Attempt),
    /// The person goes on to this thing.
    Next(usize),
    /// They go to the line of a reason, which this evidence of the same thing shows.
    Line(usize),
}

/// What the evidence is for.
#[derive(Clone, Debug)]
pub struct About {
    pub whys: Vec<Why>,
    /// Which file, gate, or branch it is.
    pub name: Option<String>,
    pub is_bad: bool,
}

#[derive(Clone, Debug)]
pub struct Why {
    pub title: String,
    pub says: Option<String>,
    /// Only if the reasons are about more than one.
    pub line: Option<u32>,
    pub evidence: usize,
}

/// What to look at after this.
#[derive(Clone, Debug)]
pub struct Next {
    pub thing: usize,
    pub title: String,
    pub about: Option<String>,
}

pub struct Viewer {
    task: TaskKey,
    /// What is shown is of this one. `None` until the task was read.
    attempt: Option<Attempt>,
    shown: Option<Shown>,
    content: Content,
    lines: Entity<Lines>,
    count: usize,
    /// The first line that says what is wrong.
    marked: Option<usize>,
    /// The line that it is about was on the screen.
    is_shown: bool,
    is_split: bool,
    /// The task can be rejected, so its lines can have notes.
    takes_notes: bool,
    writing: Option<Writing>,
    /// Those that are drawn.
    pub(super) notes: Notes,
    about: Option<About>,
    next: Option<Next>,
    /// Answers to an earlier question are not shown.
    asked: u64,
    grows: Option<Task<()>>,
}

impl EventEmitter<ViewerEvent> for Viewer {}

impl Viewer {
    pub fn new(task: TaskKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lines = cx.new(|cx| Lines::new(Rc::new(Text::prose("")), cx));
        cx.subscribe_in(&lines, window, |viewer, _, event, window, cx| match event {
            LinesEvent::Note(row) => viewer.write_on(*row, window, cx),
            LinesEvent::Shown => viewer.tell(cx),
        })
        .detach();
        cx.on_release(Self::keep_note).detach();
        Self {
            task,
            attempt: None,
            shown: None,
            content: Content::Reading,
            lines,
            count: 0,
            marked: None,
            is_shown: false,
            is_split: false,
            takes_notes: false,
            writing: None,
            notes: Notes::new(),
            about: None,
            next: None,
            asked: 0,
            grows: None,
        }
    }

    #[must_use]
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    #[must_use]
    pub fn lines(&self) -> &Entity<Lines> {
        &self.lines
    }

    /// What stands over and under the evidence. Called before each frame.
    pub fn surround(&mut self, about: Option<About>, next: Option<Next>) {
        (self.about, self.next) = (about, next);
    }

    /// What was read of the task is of this `attempt`. Nothing of another one stays on the screen.
    pub fn follow(&mut self, attempt: Attempt, takes_notes: bool, cx: &mut Context<Self>) {
        if self.attempt.as_ref() != Some(&attempt) {
            self.empty(cx);
            self.attempt = Some(attempt);
        }
        if self.takes_notes != takes_notes {
            self.keep_note(cx);
            self.takes_notes = takes_notes;
            self.draw_patch(false, cx);
        }
    }

    /// Shows something of another task.
    pub fn go_to(&mut self, task: TaskKey, cx: &mut Context<Self>) {
        self.empty(cx);
        self.task = task;
        self.attempt = None;
    }

    fn empty(&mut self, cx: &mut Context<Self>) {
        self.keep_note(cx);
        // What is on its way is not shown either.
        self.asked += 1;
        self.grows = None;
        self.shown = None;
        self.content = Content::Reading;
        self.set_lines(Rc::new(Text::prose("")), None, cx);
        self.await_line(None, cx);
    }

    /// Reads it unless it is shown already.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        let is_same = match (&self.shown, &shown) {
            // Whether it grows is another thing once its step has ended.
            (Some(Shown::Log { step: now, .. }), Shown::Log { step, .. }) => now == step,
            (now, new) => now.as_ref() == Some(new),
        };
        if !is_same || matches!(self.content, Content::Failed(_)) {
            self.keep_note(cx);
            self.shown = Some(shown);
            return self.read(window, cx);
        }
        let marks = match &shown {
            Shown::Log { has_failed, .. } => Some(*has_failed),
            _ => None,
        };
        self.shown = Some(shown);
        match &self.content {
            Content::Reading => {}
            Content::Log(log) => {
                // Otherwise the failure is looked for first.
                if log.marks == marks {
                    self.tell_again(cx);
                }
                self.read_log(window, cx);
            }
            // It can be for another reason now.
            _ => self.tell_again(cx),
        }
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        self.asked += 1;
        self.grows = None;
        self.content = Content::Reading;
        self.await_line(None, cx);
        let key = self.task.clone();
        match shown {
            Shown::Text { text, .. } => {
                self.content = Content::Lines;
                self.set_lines(Rc::new(Text::prose(&text)), None, cx);
            }
            Shown::Page { url } => {
                self.content = Content::Page(url);
                self.tell(cx);
            }
            Shown::File { path, .. } => {
                self.ask(
                    move |machine| machine.file(&key, &path),
                    Self::take_patch,
                    window,
                    cx,
                );
            }
            Shown::Files { paths } => {
                self.ask(
                    move |machine| machine.files(&key, &paths),
                    Self::take_patch,
                    window,
                    cx,
                );
            }
            Shown::Changes => {
                self.ask(
                    move |machine| machine.diff(&key),
                    Self::take_patch,
                    window,
                    cx,
                );
            }
            Shown::Commit { hash, .. } => {
                let read = move |machine: &nook_app_model::Machine| machine.commit(&key, &hash);
                self.ask(read, Self::take_patch, window, cx);
            }
            Shown::History => {
                let read = move |machine: &nook_app_model::Machine| machine.history(&key);
                self.ask(
                    read,
                    |viewer, history, _, cx| viewer.take_history(&history, cx),
                    window,
                    cx,
                );
            }
            Shown::Log { step, .. } => {
                self.content = Content::Log(Log {
                    read: Some(GrowingLog::new(&step)),
                    marks: None,
                });
                self.read_log(window, cx);
            }
        }
        cx.notify();
    }

    fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&nook_app_model::Machine) -> nook_app_model::ask::Answer<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let asked = self.asked;
        ask(
            work,
            move |viewer: &mut Self, answer, window, cx| {
                if viewer.asked != asked {
                    return;
                }
                match answer {
                    Ok(answer) => then(viewer, answer, window, cx),
                    Err(failure) => viewer.content = Content::Failed(said(&failure).into()),
                }
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn await_line(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        self.is_shown = false;
        self.lines
            .update(cx, |lines, cx| lines.await_line(line, cx));
    }

    /// Says that it is on the screen, and of which attempt.
    fn tell(&mut self, cx: &mut Context<Self>) {
        self.is_shown = true;
        if let Some((shown, attempt)) = self.shown.clone().zip(self.attempt.clone()) {
            cx.emit(ViewerEvent::Shown(shown, attempt));
        }
    }

    /// As [`Self::tell`], for somebody who did not look before.
    pub fn tell_again(&mut self, cx: &mut Context<Self>) {
        if self.is_shown {
            self.tell(cx);
        }
    }

    /// Whose notes are on the lines that are shown. Those of a single commit have other numbers.
    fn notes_of(&self) -> Option<&Attempt> {
        let is_whole = !matches!(self.shown, Some(Shown::Commit { .. }));
        let attempt = self.attempt.as_ref();
        attempt.filter(|_| self.takes_notes && is_whole)
    }

    fn notes_now(&self, cx: &App) -> Notes {
        let of = self.notes_of();
        of.map_or_else(Notes::new, |of| Nook::read(cx).notes(&self.task, of))
    }

    /// Another window of the task can have written or sent some, and so can another device.
    pub fn follow_notes(&mut self, cx: &mut Context<Self>) {
        if self.notes_now(cx) != self.notes {
            self.draw_patch(false, cx);
        }
    }

    fn take_patch(&mut self, patch: Patch, _: &mut Window, cx: &mut Context<Self>) {
        self.content = Content::Patch(Arc::new(patch));
        self.draw_patch(true, cx);
    }

    fn take_history(&mut self, history: &Timeline, cx: &mut Context<Self>) {
        let room = Room {
            columns: None,
            is_narrow: false,
        };
        let lines = of_task(self.task.task, history, Nook::read(cx).now(), room);
        let lines = lines.into_iter().map(|line| {
            let kind = match line.part {
                Part::Heading => Kind::Heading,
                Part::Entry(_) | Part::Told => Kind::Output,
            };
            let text = format!(
                "{}{}",
                " ".repeat(if line.part == Part::Told {
                    line.indent
                } else {
                    0
                }),
                line.text
            );
            (text.into(), kind)
        });
        self.content = Content::Lines;
        self.set_lines(Rc::new(Text::of(lines.collect())), None, cx);
    }

    fn set_lines(&mut self, source: Rc<dyn Source>, marked: Option<usize>, cx: &mut Context<Self>) {
        self.count = source.count();
        self.marked = marked;
        let count = self.count.max(1);
        let color = cx.theme().yellow_line;
        #[expect(clippy::cast_precision_loss, reason = "a place on the screen")]
        let ticks: Vec<Tick> = { marked.into_iter() }
            .map(|at| Tick {
                at: at as f32 / count as f32,
                color,
            })
            .collect();
        self.lines.update(cx, |lines, cx| {
            lines.show(source, cx);
            lines.set_ticks(ticks, cx);
            if let Some(marked) = marked {
                lines.scroll_to(marked, cx);
            }
        });
        self.await_line(Some(marked.unwrap_or(0)), cx);
    }

    /// From its start, or with the same lines at the same place.
    fn draw_patch(&mut self, is_new: bool, cx: &mut Context<Self>) {
        let Content::Patch(patch) = &self.content else {
            return;
        };
        let place = match &self.shown {
            Some(Shown::File {
                path,
                line: Some(line),
            }) => Some((path.as_str(), *line)),
            _ => None,
        };
        let mut diff = Diff::new(Arc::clone(patch), self.is_split, place);
        let notes = self.notes_now(cx);
        if self.notes_of().is_some() {
            diff.takes_notes = true;
            let places = Diff::new(Arc::clone(patch), self.is_split, None);
            let writing = self.writing.as_ref().map(|it| (it.row, it.field.clone()));
            let notes = notes.clone();
            let viewer = cx.entity().downgrade();
            diff.below = Box::new(move |row| {
                let writes = writing.as_ref().filter(|(at, _)| *at == row);
                let field = writes.map(|(_, field)| field.clone());
                let text = written::on(&notes, &places.place(row)?);
                let text = text.map(|text| SharedString::from(text.to_owned()));
                if field.is_none() && text.is_none() {
                    return None;
                }
                let (viewer, again) = (viewer.clone(), viewer.clone());
                let edit = move |window: &mut Window, cx: &mut App| {
                    let _ = viewer.update(cx, |viewer, cx| viewer.write_on(row, window, cx));
                };
                let finish = move |keeps: bool, window: &mut Window, cx: &mut App| {
                    let _ = again.update(cx, |viewer, cx| viewer.finish_note(keeps, window, cx));
                };
                Some(
                    NoteBox {
                        text,
                        field,
                        edit: Rc::new(edit),
                        finish: Rc::new(finish),
                    }
                    .into_any_element(),
                )
            });
        }
        let marked = (!diff.marked.is_empty()).then_some(diff.marked.start);
        self.notes = notes;
        if is_new {
            self.set_lines(Rc::new(diff), marked, cx);
        } else {
            let count = diff.count();
            self.lines
                .update(cx, |lines, cx| lines.update(Rc::new(diff), 0..count, cx));
        }
    }

    fn write_on(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.as_ref().is_some_and(|it| it.row == row) {
            return;
        }
        self.keep_note(cx);
        let (Content::Patch(patch), Some(attempt)) = (&self.content, self.notes_of().cloned())
        else {
            return;
        };
        let diff = Diff::new(Arc::clone(patch), self.is_split, None);
        let Some(place) = diff.place(row) else {
            return;
        };
        let text = written::on(&self.notes_now(cx), &place).map(str::to_owned);
        let field = cx.new(|cx| {
            let mut field = Field::new(|| say!("What should change here?"), cx).rows(2, 10);
            field.set_text(text.unwrap_or_default(), cx);
            field
        });
        cx.subscribe_in(&field, window, |viewer, _, event, window, cx| match event {
            FieldEvent::Submitted => {
                viewer.finish_note(true, window, cx);
            }
            // The line can be higher now.
            FieldEvent::Changed => viewer.draw_patch(false, cx),
        })
        .detach();
        window.focus(&field.focus_handle(cx), cx);
        self.writing = Some(Writing {
            attempt,
            place,
            row,
            field,
        });
        self.draw_patch(false, cx);
        cx.notify();
    }

    #[must_use]
    pub fn is_writing(&self, cx: &App) -> bool {
        let text = |it: &Writing| !it.field.read(cx).text().trim().is_empty();
        self.writing.as_ref().is_some_and(text)
    }

    /// Before something else takes the place of the note that is open.
    fn keep_note(&mut self, cx: &mut App) {
        if let Some(writing) = self.writing.take() {
            let note = Written {
                task: self.task.clone(),
                attempt: writing.attempt,
                place: writing.place,
                text: writing.field.read(cx).text().to_owned(),
            };
            Nook::of(cx).update(cx, |nook, cx| nook.write_note(note, cx));
        }
    }

    /// Returns whether a note was being written.
    pub fn finish_note(
        &mut self,
        keeps: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.writing.is_none() {
            return false;
        }
        if keeps {
            self.keep_note(cx);
        }
        self.writing = None;
        window.focus(&self.lines.focus_handle(cx), cx);
        self.draw_patch(false, cx);
        cx.notify();
        true
    }

    /// Goes on with what is there already, and again and again while the log grows.
    fn read_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (
            Some(Shown::Log {
                has_failed, grows, ..
            }),
            Content::Log(log),
        ) = (&self.shown, &mut self.content)
        else {
            return;
        };
        let (marks, before, grew) = (*has_failed, log.marks, *grows);
        // If it is on its way, that goes on with it.
        let Some(mut read) = log.read.take() else {
            return;
        };
        self.grows = None;
        let key = self.task.clone();
        self.ask(
            move |machine| {
                let is_new = read.read(machine, &key)?;
                let text = (is_new || before != Some(marks)).then(|| Text::log(&read, marks));
                Ok((read, text))
            },
            move |viewer, (read, text), window, cx| {
                viewer.content = Content::Log(Log {
                    read: Some(read),
                    marks: Some(marks),
                });
                if let Some(text) = text {
                    // Once it has failed, that is what it is about.
                    viewer.draw_log(text, before != Some(marks), cx);
                }
                match viewer.shown {
                    Some(Shown::Log { has_failed, .. }) if has_failed != marks => {
                        viewer.read_log(window, cx);
                    }
                    // The step has ended since, and can have written more before that.
                    Some(Shown::Log { grows: false, .. }) if grew => viewer.read_log(window, cx),
                    Some(Shown::Log { grows: true, .. }) => {
                        viewer.grows = Some(cx.spawn_in(window, async move |viewer, cx| {
                            cx.background_executor().timer(GROWS).await;
                            let _ = viewer.update_in(cx, Self::read_log);
                        }));
                    }
                    _ => {}
                }
            },
            window,
            cx,
        );
    }

    fn draw_log(&mut self, text: Text, is_first: bool, cx: &mut Context<Self>) {
        let marked = text.marked();
        if is_first {
            let last = text.count();
            self.set_lines(Rc::new(text), marked, cx);
            // The end says how it went.
            if marked.is_none() && last > 0 {
                self.lines.update(cx, Lines::scroll_to_end);
                self.await_line(Some(last - 1), cx);
            }
            return;
        }
        (self.count, self.marked) = (text.count(), marked);
        let count = self.count;
        self.lines.update(cx, |lines, cx| {
            let was_at_end = lines.is_at_end();
            lines.update(Rc::new(text), 0..count, cx);
            if was_at_end {
                lines.scroll_to_end(cx);
            }
        });
    }

    pub fn set_split(&mut self, is_split: bool, cx: &mut Context<Self>) {
        if self.is_split != is_split {
            self.keep_note(cx);
            self.is_split = is_split;
            self.draw_patch(true, cx);
            cx.notify();
        }
    }

    pub fn change_sides(&mut self, cx: &mut Context<Self>) {
        self.set_split(!self.is_split, cx);
    }

    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.lines
            .update(cx, |lines, cx| lines.scroll_by(distance, cx));
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = self.shown.as_ref().map_or_else(String::new, Shown::title);
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        let view = cx.entity().downgrade();
        let sides = matches!(&self.content, Content::Patch(_)).then(|| {
            let chosen = usize::from(self.is_split);
            let sides = switch(
                "sides",
                [say!("Lines"), say!("Side by side")],
                chosen,
                move |to, _, cx| {
                    let _ = view.update(cx, |viewer, cx| viewer.set_split(to == 1, cx));
                },
            );
            let ground = if theme.is_dark {
                theme.surface
            } else {
                theme.panel
            };
            div().rounded(px(7.)).p(px(1.)).bg(ground).child(sides)
        });
        let is_log = matches!(self.content, Content::Log(_));
        let has_failed = matches!(
            self.shown,
            Some(Shown::Log {
                has_failed: true,
                ..
            })
        );
        let whys = self
            .about
            .as_ref()
            .map(|about| Self::whys(about, &title, cx));
        let next = self.next.clone().map(|next| {
            let hovered = theme.card_hover;
            let thing = next.thing;
            div()
                .id("next-thing")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .h(px(42.))
                .px(px(16.))
                .rounded(px(10.))
                .bg(ground)
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(words(say!("Next to look at"), 12.5, theme.muted).flex_none())
                .child(dot(theme.yellow_line, false))
                .child(strong(next.title, 13., theme.ink).flex_none())
                .children(next.about.map(|about| {
                    if is_path(&about) {
                        mono(about, 11.5, theme.muted).truncate()
                    } else {
                        line(about, 12.5, theme.muted)
                    }
                }))
                .child(div().flex_1())
                .child(words("›", 13., theme.ink).flex_none())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ViewerEvent::Next(thing))))
        });
        let changed = match (&self.shown, &self.content) {
            (Some(Shown::File { .. }), Content::Patch(patch)) => patch.files.first(),
            _ => None,
        };
        let changed = changed.map(|file| {
            div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .child(mono(format!("+{}", file.added), 11.5, theme.green))
                .child(mono(format!("−{}", file.removed), 11.5, theme.red))
        });
        let failure = self.marked.filter(|_| is_log).map(|at| {
            button("failure", say!("First failure"))
                .height(px(21.))
                .quiet()
                .on_click(cx.listener(move |viewer, _, _, cx| {
                    viewer.lines.update(cx, |lines, cx| lines.scroll_to(at, cx));
                }))
        });
        let count = match self.count {
            _ if matches!(
                self.content,
                Content::Reading
                    | Content::Failed(_)
                    | Content::Page(_)
                    | Content::Log(Log { marks: None, .. })
            ) =>
            {
                None
            }
            count => Some(say!(one "{count} line", many "{count} lines", count = count)),
        };
        let says = |text: SharedString, color| {
            div()
                .p(px(18.))
                .child(words(text, 13.5, color))
                .into_any_element()
        };
        let content = match &self.content {
            Content::Reading | Content::Log(Log { marks: None, .. }) => {
                says(say!("Reading…").into(), theme.dim)
            }
            Content::Failed(why) => says(why.clone(), theme.red),
            Content::Page(url) => {
                let to = url.clone();
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(12.))
                    .p(px(18.))
                    .child(mono(one_line(url), 12.5, theme.body).whitespace_normal())
                    .child(
                        button("page", say!("Open on GitHub"))
                            .on_click(move |_, _, cx| cx.open_url(&to)),
                    )
                    .into_any_element()
            }
            Content::Patch(_) if self.count == 0 => {
                says(say!("Nothing changed.").into(), theme.dim)
            }
            Content::Log(_) | Content::Lines if self.count == 0 => {
                says(say!("There is nothing in it.").into(), theme.dim)
            }
            _ => self.lines.clone().into_any_element(),
        };
        let card = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(ground)
            .children(whys)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(36.))
                    .px(px(16.))
                    .children(has_failed.then(|| sign(Mark::Bad, theme.red, px(11.))))
                    .child(line(title, 11.5, theme.body).font(fonts::mono(FontWeight::MEDIUM)))
                    .children(changed)
                    .child(div().flex_1())
                    .children(sides)
                    .children(failure)
                    .children(count.map(|count| mono(count, 11., theme.muted).flex_none())),
            )
            .child(div().flex_1().min_h_0().child(content));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(px(14.))
            .child(card)
            .children(next)
    }
}

impl Viewer {
    /// The head of the card: every reason to look at what is below.
    fn whys(about: &About, title: &str, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let color = if about.is_bad {
            theme.red
        } else {
            theme.yellow
        };
        let whys = about.whys.iter().enumerate().map(|(at, why)| {
            let to_line = why.line.map(|number| {
                let evidence = why.evidence;
                div()
                    .id(("line-of-reason", at))
                    .role(gpui::Role::Button)
                    .flex_none()
                    .cursor_pointer()
                    .child(mono(say!("line {number}", number), 12., theme.blue))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ViewerEvent::Line(evidence));
                    }))
            });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .child(strong(why.title.clone(), 15., color).truncate())
                        .children(to_line),
                )
                .children(
                    { why.says.clone() }.map(|says| words(says, 13.5, theme.ink).line_clamp(3)),
                )
        });
        // Otherwise the line above the evidence has it.
        let name = about.name.as_ref().filter(|name| !title.contains(*name));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .px(px(16.))
            .pt(px(12.))
            .children(whys.collect::<Vec<_>>())
            .children(name.map(|name| mono(name.clone(), 12.5, theme.body).truncate()))
    }
}

type Edit = Rc<dyn Fn(&mut Window, &mut App)>;
type Finish = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// A note under its line, or the field for it.
#[derive(IntoElement)]
struct NoteBox {
    text: Option<SharedString>,
    field: Option<Entity<Field>>,
    edit: Edit,
    finish: Finish,
}

impl RenderOnce for NoteBox {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let box_ = div()
            .id("note")
            .mx(px(16.))
            .my(px(6.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(if theme.is_dark {
                theme.chosen
            } else {
                theme.panel
            })
            .border_l(px(3.))
            .border_color(theme.yellow_line)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let Some(field) = self.field else {
            let edit = self.edit;
            return box_
                .cursor_pointer()
                .children(self.text.map(|text| words(text, 13., theme.ink)))
                .on_click(move |_, window, cx| edit(window, cx));
        };
        let (keep, leave) = (Rc::clone(&self.finish), self.finish);
        box_.flex().flex_col().gap(px(8.)).child(field).child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    button("leave", say!("Cancel"))
                        .height(px(26.))
                        .on_click(move |_, window, cx| leave(false, window, cx)),
                )
                .child(
                    button("keep", say!("Keep the note"))
                        .height(px(26.))
                        .main(true)
                        .on_click(move |_, window, cx| keep(true, window, cx)),
                ),
        )
    }
}

#[cfg(test)]
mod tests;
