//! What shows a reason, or anything else of a task: changes, a log, or a text. It is read from the
//! daemon when it is shown.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, FontWeight, Pixels,
    Render, RenderOnce, SharedString, Task, Window, div, prelude::*, px,
};
use nook_app_model::TaskKey;
use nook_app_model::card::Mark;
use nook_app_model::clean::one_line;
use nook_app_model::diff::Patch;
use nook_app_model::nook_client::history::{Part, Room, of_task};
use nook_app_model::nook_protocol::task_text::Stream;
use nook_app_model::nook_protocol::timeline::Timeline;
use nook_app_model::review::Evidence;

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
            Evidence::Changes => Self::Changes,
            Evidence::Log { step, name } => Self::Log {
                step: step.clone(),
                title: format!("Log of {name}"),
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
            Self::Changes => "All changes".to_owned(),
            Self::History => "History".to_owned(),
            Self::Page { .. } => "On GitHub".to_owned(),
        }
    }
}

enum Content {
    Reading,
    Failed(SharedString),
    Patch(Arc<Patch>),
    Log { streams: [Vec<u8>; 2] },
    Lines,
    Page(String),
}

/// What is being written on a line.
struct Writing {
    path: String,
    row: usize,
    field: Entity<Field>,
}

pub enum ViewerEvent {
    /// It is on the screen now.
    Shown(Shown),
    /// The person goes on to this reason.
    Next(usize),
}

/// What the evidence is for, if it is not said above it.
#[derive(Clone, Debug)]
pub struct About {
    pub title: String,
    pub says: Option<String>,
    pub is_bad: bool,
}

/// The reason to look at after this one.
#[derive(Clone, Debug)]
pub struct Next {
    pub reason: usize,
    pub title: String,
    pub about: Option<String>,
}

pub struct Viewer {
    task: TaskKey,
    shown: Option<Shown>,
    content: Content,
    lines: Entity<Lines>,
    count: usize,
    /// The first line that says what is wrong.
    marked: Option<usize>,
    is_split: bool,
    /// The run whose lines can have notes, if there is one.
    notes_of: Option<u32>,
    writing: Option<Writing>,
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
        cx.subscribe_in(&lines, window, |viewer, _, event, window, cx| {
            let LinesEvent::Note(row) = event;
            viewer.write_on(*row, window, cx);
        })
        .detach();
        Self {
            task,
            shown: None,
            content: Content::Reading,
            lines,
            count: 0,
            marked: None,
            is_split: false,
            notes_of: None,
            writing: None,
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

    /// Lines of this run can have notes. `None` if the task cannot be rejected.
    pub fn take_notes_of(&mut self, run: Option<u32>, cx: &mut Context<Self>) {
        if self.notes_of != run {
            self.notes_of = run;
            self.writing = None;
            if matches!(self.content, Content::Patch(_)) {
                self.draw_patch(false, cx);
            }
        }
    }

    /// Shows something of another task.
    pub fn go_to(&mut self, task: TaskKey, cx: &mut Context<Self>) {
        self.task = task;
        self.shown = None;
        self.notes_of = None;
        self.set_lines(Rc::new(Text::prose("")), None, cx);
    }

    /// Reads it unless it is shown already.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.as_ref() != Some(&shown) {
            self.shown = Some(shown);
            self.writing = None;
            self.read(window, cx);
        } else if !matches!(self.content, Content::Reading) {
            // It can be for another reason now.
            self.tell(cx);
        }
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        self.asked += 1;
        self.grows = None;
        self.content = Content::Reading;
        let key = self.task.clone();
        match shown {
            Shown::Text { text, .. } => {
                self.content = Content::Lines;
                self.set_lines(Rc::new(Text::prose(&text)), None, cx);
                self.tell(cx);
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
            Shown::Log { .. } => {
                self.content = Content::Log {
                    streams: Default::default(),
                };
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

    fn tell(&self, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.clone() {
            cx.emit(ViewerEvent::Shown(shown));
        }
    }

    fn take_patch(&mut self, patch: Patch, _: &mut Window, cx: &mut Context<Self>) {
        self.content = Content::Patch(Arc::new(patch));
        self.draw_patch(true, cx);
        self.tell(cx);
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
        self.tell(cx);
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
        if let Some(run) = self.notes_of {
            diff.takes_notes = true;
            let places = Diff::new(Arc::clone(patch), self.is_split, None);
            let writing = self.writing.as_ref().map(|it| (it.row, it.field.clone()));
            let task = self.task.clone();
            let notes = Nook::read(cx)
                .notes(&task, run)
                .cloned()
                .unwrap_or_default();
            let viewer = cx.entity().downgrade();
            diff.below = Box::new(move |row| {
                let writes = writing.as_ref().filter(|(at, _)| *at == row);
                let field = writes.map(|(_, field)| field.clone());
                let (file, place) = places.place(row)?;
                let text = notes
                    .on(file, place)
                    .map(|text| SharedString::from(text.to_owned()));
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
        if is_new {
            self.set_lines(Rc::new(diff), marked, cx);
        } else {
            let count = diff.count();
            self.lines
                .update(cx, |lines, cx| lines.update(Rc::new(diff), 0..count, cx));
        }
    }

    fn write_on(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Content::Patch(patch), Some(run)) = (&self.content, self.notes_of) else {
            return;
        };
        let diff = Diff::new(Arc::clone(patch), self.is_split, None);
        let Some((file, place)) = diff.place(row) else {
            return;
        };
        let file = file.to_owned();
        let notes = Nook::read(cx).notes(&self.task, run);
        let text = notes
            .and_then(|notes| notes.on(&file, place))
            .unwrap_or_default()
            .to_owned();
        let field = cx.new(|cx| {
            let mut field = Field::new("What should change here?", cx).rows(2, 10);
            field.set_text(text, cx);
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
            path: file,
            row,
            field,
        });
        self.draw_patch(false, cx);
        cx.notify();
    }

    /// Returns whether a note was being written.
    pub fn finish_note(
        &mut self,
        keeps: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(writing) = self.writing.take() else {
            return false;
        };
        if let (true, Some(run), Content::Patch(patch)) = (keeps, self.notes_of, &self.content) {
            let place = Diff::new(Arc::clone(patch), self.is_split, None);
            if let Some((_, place)) = place.place(writing.row) {
                let text = writing.field.read(cx).text().to_owned();
                let task = self.task.clone();
                Nook::of(cx).update(cx, |nook, cx| {
                    nook.change_notes(
                        &task,
                        run,
                        |notes| notes.write(&writing.path, place, &text),
                        cx,
                    );
                });
            }
        }
        window.focus(&self.lines.focus_handle(cx), cx);
        self.draw_patch(false, cx);
        cx.notify();
        true
    }

    /// Goes on with what is there already, and again and again while the log grows.
    fn read_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(Shown::Log { step, .. }), Content::Log { streams }) =
            (&self.shown, &self.content)
        else {
            return;
        };
        let (key, step) = (self.task.clone(), step.clone());
        let have = streams.each_ref().map(|bytes| bytes.len() as u64);
        self.ask(
            move |machine| {
                Ok([
                    machine.log(&key, &step, Stream::Stdout, have[0])?,
                    machine.log(&key, &step, Stream::Stderr, have[1])?,
                ])
            },
            move |viewer, pieces, window, cx| {
                let Content::Log { streams } = &mut viewer.content else {
                    return;
                };
                let is_first = have == [0, 0];
                let is_new = pieces
                    .iter()
                    .any(|piece| piece.restarts || !piece.bytes.is_empty());
                for (stream, piece) in streams.iter_mut().zip(pieces) {
                    if piece.restarts {
                        stream.clear();
                    }
                    stream.extend(piece.bytes);
                }
                if is_first || is_new {
                    viewer.draw_log(is_first, cx);
                }
                if is_first {
                    viewer.tell(cx);
                }
                let grows = matches!(viewer.shown, Some(Shown::Log { grows: true, .. }));
                viewer.grows = grows.then(|| {
                    cx.spawn_in(window, async move |viewer, cx| {
                        cx.background_executor().timer(GROWS).await;
                        let _ = viewer.update_in(cx, Self::read_log);
                    })
                });
            },
            window,
            cx,
        );
    }

    fn draw_log(&mut self, is_first: bool, cx: &mut Context<Self>) {
        let (Some(Shown::Log { has_failed, .. }), Content::Log { streams }) =
            (&self.shown, &self.content)
        else {
            return;
        };
        let mut bytes = streams[0].clone();
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend(&streams[1]);
        let text = Text::log(&bytes, *has_failed);
        if is_first {
            let (marked, last) = (text.marked(), text.count());
            self.set_lines(Rc::new(text), marked, cx);
            // The end says how it went.
            if marked.is_none() && last > 0 {
                self.lines.update(cx, Lines::scroll_to_end);
            }
            return;
        }
        let was = self.count;
        self.count = text.count();
        let count = self.count;
        self.lines.update(cx, |lines, cx| {
            let was_at_end = lines.is_at_end();
            // The last line can have got longer.
            lines.update(Rc::new(text), was.saturating_sub(1)..count, cx);
            if was_at_end {
                lines.scroll_to_end(cx);
            }
        });
    }

    pub fn set_split(&mut self, is_split: bool, cx: &mut Context<Self>) {
        if self.is_split != is_split {
            self.is_split = is_split;
            self.writing = None;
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
        let view = cx.entity().downgrade();
        let sides = matches!(&self.content, Content::Patch(_)).then(|| {
            let chosen = usize::from(self.is_split);
            let sides = switch(
                "sides",
                ["Lines", "Side by side"],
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
        let is_log = matches!(self.content, Content::Log { .. });
        let has_failed = matches!(
            self.shown,
            Some(Shown::Log {
                has_failed: true,
                ..
            })
        );
        let about = self.about.clone().map(|about| {
            let (ground, color) = if about.is_bad {
                (theme.removed, theme.red)
            } else {
                (theme.marked, theme.yellow)
            };
            div()
                .flex()
                .flex_none()
                .gap(px(9.))
                .mx(px(14.))
                .mt(px(4.))
                .mb(px(6.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(ground)
                .child(strong(about.title, 13., color).flex_none())
                .children(about.says.map(|says| words(says, 13., theme.ink)))
        });
        let next = self.next.clone().map(|next| {
            let hovered = theme.card_hover;
            let reason = next.reason;
            div()
                .id("next-reason")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .h(px(42.))
                .px(px(16.))
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(words("Next to look at", 12.5, theme.muted).flex_none())
                .child(dot(theme.yellow_line, false))
                .child(strong(next.title, 13., theme.ink).flex_none())
                .children(next.about.map(|about| {
                    if is_path(&about) {
                        mono(about, 11.5, theme.muted).truncate()
                    } else {
                        line(about, 12.5, theme.muted)
                    }
                }))
                .child(words("›", 13., theme.ink).flex_none())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ViewerEvent::Next(reason))))
        });
        let failure = self.marked.filter(|_| is_log).map(|at| {
            button("failure", "First failure")
                .height(px(21.))
                .quiet()
                .on_click(cx.listener(move |viewer, _, _, cx| {
                    viewer.lines.update(cx, |lines, cx| lines.scroll_to(at, cx));
                }))
        });
        let count = match self.count {
            _ if matches!(
                self.content,
                Content::Reading | Content::Failed(_) | Content::Page(_)
            ) =>
            {
                None
            }
            1 => Some("1 line".to_owned()),
            count => Some(format!("{count} lines")),
        };
        let says = |text: SharedString, color| {
            div()
                .p(px(18.))
                .child(words(text, 13.5, color))
                .into_any_element()
        };
        let content = match &self.content {
            Content::Reading => says("Reading…".into(), theme.dim),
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
                        button("page", "Open on GitHub").on_click(move |_, _, cx| cx.open_url(&to)),
                    )
                    .into_any_element()
            }
            Content::Patch(_) if self.count == 0 => says("Nothing changed.".into(), theme.dim),
            Content::Log { .. } | Content::Lines if self.count == 0 => {
                says("There is nothing in it.".into(), theme.dim)
            }
            _ => self.lines.clone().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(if theme.is_dark {
                theme.card_hover
            } else {
                theme.card
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(36.))
                    .px(px(16.))
                    .children(has_failed.then(|| sign(Mark::Bad, theme.red, px(11.))))
                    .child(
                        line(title, 11.5, theme.body)
                            .font(fonts::mono(FontWeight::MEDIUM))
                            .flex_1(),
                    )
                    .children(sides)
                    .children(failure)
                    .children(count.map(|count| mono(count, 11., theme.muted).flex_none())),
            )
            .children(about)
            .child(div().flex_1().min_h_0().child(content))
            .children(next)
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
                    button("leave", "Cancel")
                        .height(px(26.))
                        .on_click(move |_, window, cx| leave(false, window, cx)),
                )
                .child(
                    button("keep", "Keep the note")
                        .height(px(26.))
                        .main(true)
                        .on_click(move |_, window, cx| keep(true, window, cx)),
                ),
        )
    }
}
