//! Every decision about a task is asked first, in a dialog that says what it does.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString,
    WeakEntity, Window, div, prelude::*, px,
};
use nook_app_model::TaskKey;
use nook_app_model::action::Do;
use nook_app_model::ask::{Answer, Failure};
use nook_app_model::clean::one_line;
use nook_app_model::dialog::{Choice, Given, Picked, Question};
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::review::{Review, Thing};
use nook_words::say;

use super::sending::{Sending, Sends};
use super::talk;
use super::task::{Asker, TaskWindow, Turn, is_path, next_task_switch};
use crate::keys;
use crate::nook::{Nook, Rejection, ask, order, said};
use crate::shell::{self, close, close_then, give_keys, warn};
use crate::told::Told;
use crate::ui::button::{button, switch};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::mark::dot;
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

fn gone() -> &'static str {
    say!("The task is not there anymore.")
}

/// Opens the dialog for `by`, or the conversation if there is one. `from` is the window of the task,
/// if that asks.
pub fn start(key: &TaskKey, by: Do, from: Option<Asker>, window: &mut Window, cx: &mut App) {
    let snapshot = Arc::clone(Nook::read(cx).snapshot());
    let Some(task) = snapshot.task(key) else {
        return;
    };
    let by = by.or_release(task);
    if let Some(why) = by.why_not(task) {
        return warn(why, window, cx);
    }
    if by == Do::Talk && task.has_open_talk() {
        return talk::open(key.clone(), window, cx);
    }
    if by == Do::Reject && from.is_none() && Nook::read(cx).has_written(key) {
        // There the person reads what goes to the agent, and sends it.
        return super::task::open(key.clone(), window, cx);
    }
    let key = key.clone();
    let view = cx.new(|cx| Asking::new(key, by, from, window, cx));
    shell::open_to_write(view, Asking::has_text, window, cx);
}

/// Rejects with what the person wrote beside the evidence, where they saw what it is about.
pub fn reject(
    sent: Rejection,
    details: Arc<TaskDetails>,
    window: &mut Window,
    cx: &mut Context<TaskWindow>,
) {
    let nook = Nook::of(cx);
    let (key, notes, text) = (sent.task.clone(), sent.notes.clone(), sent.text.clone());
    let Some(task) = nook.read(cx).snapshot().task(&key).cloned() else {
        return warn(gone(), window, cx);
    };
    if !nook.update(cx, |nook, cx| nook.begin_rejection(&key, cx)) {
        return;
    }
    let turn = Turn::of(cx.weak_entity(), &key, cx);
    order(
        move |machine| {
            for note in &notes {
                note.send(machine)?;
            }
            let mut question = machine.question(&key, &task, &details, 0, Do::Reject)?;
            if let Some(field) = &mut question.field {
                // The notes say why, and the daemon knows all of them.
                field.is_needed = false;
            }
            let given = Given {
                text,
                ..Given::default()
            };
            machine.perform(&key, &question, &given)
        },
        move |_, answer, mut window, cx| {
            let is_done = answer.is_ok();
            nook.update(cx, |nook, cx| nook.end_rejection(&sent, is_done, cx));
            let told = match answer {
                Ok(done) => Told::done(done),
                Err(failure) => Told::failed(
                    say!("Task {id} is not rejected.", id = sent.task.task),
                    &failure,
                ),
            };
            told.tell(window.as_deref_mut(), cx);
            if let Some(window) = window.filter(|_| is_done) {
                turn.end(window, cx);
            }
        },
        window,
        cx,
    );
}

/// The pull request, or else the issue.
pub fn open_on_github(key: &TaskKey, window: &mut Window, cx: &mut App) {
    let snapshot = Arc::clone(Nook::read(cx).snapshot());
    let task = snapshot.task(key);
    let page = task.and_then(|task| {
        let pull_request = task.pull_request.as_ref().map(|open| &open.url);
        pull_request
            .or_else(|| task.issue.as_ref().map(|issue| &issue.url))
            .cloned()
    });
    match page.filter(|url| url.starts_with("https://github.com/")) {
        Some(url) => cx.open_url(&url),
        None => warn(
            say!("The task has no pull request and no issue on GitHub."),
            window,
            cx,
        ),
    }
}

/// The question, once the daemon has said what would happen.
pub(super) struct Asked {
    question: Question,
    /// One for each choice of the question.
    pub(super) made: Vec<Made>,
    field: Option<Entity<Field>>,
}

/// What the person made of a choice.
pub(super) struct Made {
    pub(super) picked: Picked,
    /// The keys of the button that shows the other options, and of each option.
    change: FocusHandle,
    options: Vec<FocusHandle>,
}

impl Made {
    /// What can have the keys now.
    fn parts(&self) -> &[FocusHandle] {
        if self.picked.is_open {
            &self.options
        } else {
            std::slice::from_ref(&self.change)
        }
    }
}

pub(crate) struct Asking {
    pub(super) key: TaskKey,
    pub(crate) by: Do,
    /// The window of the task, if that asks and the person is done with the task then.
    pub(super) from: Option<WeakEntity<TaskWindow>>,
    title: SharedString,
    focus: FocusHandle,
    cancel: FocusHandle,
    does: FocusHandle,
    pub(super) asked: Option<Asked>,
    /// What an approval is about, and whether it was looked at.
    things: Vec<(Thing, bool)>,
    /// For the next question, because the task has gone on since the last one.
    written: Option<String>,
    pub(super) sending: Sending,
}

impl Sends for Asking {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }

    /// The same is asked about the task as it is now, if that is still possible.
    fn failed(&mut self, failure: &Failure, window: &mut Window, cx: &mut Context<Self>) {
        if !failure.asks_anew() {
            return;
        }
        let asked = self.asked.take();
        let field = asked.and_then(|asked| asked.field.zip(asked.question.field));
        let written = field.map(|(field, asked)| (field.read(cx).text().to_owned(), asked.text));
        self.written = written.and_then(|(now, first)| (now != first).then_some(now));
        let why_not = {
            let task = Nook::read(cx).snapshot().task(&self.key);
            task.map_or_else(|| Some(gone().to_owned()), |task| self.by.why_not(task))
        };
        self.sending = Sending::default();
        self.sending.problem = Some(why_not.clone().unwrap_or_else(|| said(failure)).into());
        give_keys(&cx.weak_entity(), self.focus.clone(), window, cx);
        if why_not.is_none() {
            self.ask(None, window, cx);
        }
    }
}

impl Asking {
    fn new(
        key: TaskKey,
        by: Do,
        from: Option<Asker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (from, details) = from.map_or((None, None), |it| (Some(it.window), it.details));
        let title = Nook::read(cx)
            .snapshot()
            .task(&key)
            .map_or_else(String::new, |task| one_line(&task.title()));
        let mut asking = Self {
            key,
            by,
            from: from.filter(|_| by.ends_turn()),
            title: title.into(),
            focus: cx.focus_handle(),
            cancel: cx.focus_handle(),
            does: cx.focus_handle(),
            asked: None,
            things: Vec::new(),
            written: None,
            sending: Sending::default(),
        };
        asking.ask(details, window, cx);
        asking
    }

    /// The `details` are those that the person has read. Without them, they are read now.
    fn ask(
        &mut self,
        details: Option<Arc<TaskDetails>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (key, by) = (self.key.clone(), self.by);
        let Some(task) = Nook::read(cx).snapshot().task(&key).cloned() else {
            return self.fail(gone().to_owned(), cx);
        };
        let of = key.clone();
        ask(
            move |machine| match details {
                Some(details) => Ok(details),
                None => machine.details(&of).map(Arc::new),
            },
            move |asking: &mut Self, answer, window, cx| {
                let details = match answer {
                    Ok(details) => details,
                    Err(failure) => return asking.fail(said(&failure), cx),
                };
                let review = Review::of(&task, &details);
                let now = Nook::read(cx).snapshot().task(&key).unwrap_or(&task);
                let (seen, left) = (review.seen(now), review.left(now));
                if by == Do::Approve {
                    asking.things = review.things.into_iter().zip(seen).collect();
                }
                ask(
                    move |machine| machine.question(&key, &task, &details, left, by),
                    Self::take,
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.sending.problem = Some(why.into());
        cx.notify();
    }

    fn has_text(&self, cx: &App) -> bool {
        // Between two questions, the text is in none of them.
        self.written.is_some()
            || self.asked.as_ref().is_some_and(|asked| {
                let (now, first) = (asked.field.as_ref(), asked.question.field.as_ref());
                let pair = now.zip(first);
                pair.is_some_and(|(now, first)| now.read(cx).text() != first.text)
            })
    }

    fn take(&mut self, answer: Answer<Question>, window: &mut Window, cx: &mut Context<Self>) {
        let question = match answer {
            Ok(question) => question,
            Err(failure) => return self.fail(said(&failure), cx),
        };
        let field = question.field.as_ref().map(|asked| {
            let text = self.written.take().unwrap_or_else(|| asked.text.clone());
            let is_one_line = asked.is_one_line;
            let rows = if asked.is_needed { 3 } else { 1 };
            let field = cx.new(|cx| {
                let field = Field::new(|| "", cx);
                let mut field = if is_one_line {
                    field
                } else {
                    field.rows(rows, 12)
                };
                field.set_text(text, cx);
                field
            });
            cx.subscribe_in(&field, window, |asking, _, event, window, cx| match event {
                FieldEvent::Submitted => asking.enter(window, cx),
                FieldEvent::Changed => asking.sending.problem = None,
            })
            .detach();
            field
        });
        // What cannot be taken back is not what enter does at first.
        let keys = if self.by == Do::Merge || question.is_harsh() {
            Some(self.cancel.clone())
        } else {
            field.as_ref().map(|field| field.focus_handle(cx))
        };
        if let Some(keys) = keys {
            give_keys(&cx.weak_entity(), keys, window, cx);
        }
        let made = question.choices.iter().map(|choice| Made {
            picked: choice.begin(),
            change: cx.focus_handle(),
            options: choice.options.iter().map(|_| cx.focus_handle()).collect(),
        });
        let made = made.collect();
        self.asked = Some(Asked {
            question,
            made,
            field,
        });
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sending.takes_enter(cx) {
            return;
        }
        if self.cancel.is_focused(window) {
            return close(window, cx);
        }
        let mut made = self.asked.iter().flat_map(|asked| &asked.made).enumerate();
        let focused = made.find_map(|(at, made)| {
            let mut parts = made.parts().iter();
            let option = parts.position(|part| part.is_focused(window))?;
            Some((at, made.picked.is_open.then_some(option)))
        });
        match focused {
            Some((at, Some(option))) => self.pick(at, option, window, cx),
            Some((at, None)) => self.change(at, window, cx),
            None => self.perform(window, cx),
        }
    }

    /// Shows the other options of this choice.
    fn change(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.put(at, Choice::change, window, cx);
    }

    fn pick(&mut self, at: usize, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.put(at, |choice, _| choice.pick(option), window, cx);
    }

    fn put(
        &mut self,
        at: usize,
        put: impl FnOnce(&Choice, Picked) -> Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(asked) = &mut self.asked else {
            return;
        };
        let pair = asked.question.choices.get(at).zip(asked.made.get_mut(at));
        let Some((choice, made)) = pair else {
            return;
        };
        made.picked = put(choice, made.picked);
        // What had the keys can be gone.
        let keys = match made.parts() {
            [only] => only,
            options => &options[made.picked.chosen],
        };
        window.focus(keys, cx);
        cx.notify();
    }

    /// The keys go to the field, to each choice, to `Cancel`, and to the button that does it, in a
    /// circle.
    fn step(&self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.field().map(|field| field.focus_handle(cx));
        let choices = self.asked.iter().flat_map(|asked| &asked.made);
        let choices = choices.flat_map(|made| made.parts().iter().cloned());
        let parts: Vec<_> = field
            .into_iter()
            .chain(choices)
            .chain([self.cancel.clone(), self.does.clone()])
            .collect();
        let at = parts.iter().position(|part| part.is_focused(window));
        let next = match at {
            Some(at) => at.cast_signed() + by,
            None => by.min(0),
        };
        let next = next.rem_euclid(parts.len().cast_signed()).cast_unsigned();
        window.focus(&parts[next], cx);
        cx.notify();
    }

    pub(super) fn field(&self) -> Option<Entity<Field>> {
        self.asked.as_ref()?.field.clone()
    }

    pub(super) fn perform(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asked) = &self.asked else {
            return;
        };
        let question = asked.question.clone();
        let text = asked
            .field
            .as_ref()
            .map(|field| field.read(cx).text().to_owned());
        let given = Given {
            text: text.unwrap_or_default(),
            chosen: asked.made.iter().map(|it| it.picked.chosen).collect(),
        };
        let (key, by) = (self.key.clone(), self.by);
        let to = key.clone();
        let turn = { self.from.clone() }.map(|from| Turn::of(from, &key, cx));
        self.send(
            say!(
                "Not done: {what}.",
                what = question.title.trim_end_matches(['?', '？'])
            ),
            move |machine| machine.perform(&key, &question, &given),
            |done| Told::done(done),
            move |asking, _, window, cx| {
                close_then(asking, window, cx, move |was_in_front, _, window, cx| {
                    if by == Do::Talk && was_in_front {
                        talk::open(to, window, cx);
                    }
                    if let Some(turn) = turn {
                        turn.end_with_dialog(was_in_front, window, cx);
                    }
                });
            },
            window,
            cx,
        );
    }

    fn things(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rows = self.things.iter().map(move |(thing, is_seen)| {
            let about = thing.about.clone();
            let about = about.or_else(|| thing.whys[0].says.clone());
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_w_0()
                .child(dot(
                    if *is_seen {
                        theme.line
                    } else {
                        theme.yellow_line
                    },
                    *is_seen,
                ))
                .child(strong(thing.title(), 14., theme.ink).flex_none())
                .children(about.map(|about| {
                    if is_path(&about) {
                        mono(about, 11.5, theme.muted).truncate()
                    } else {
                        line(about, 13.5, theme.muted)
                    }
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(rows.collect::<Vec<_>>())
    }
}

impl Focusable for Asking {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Asking {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(asked) = &self.asked else {
            let mut dialog = Dialog::new(self.title.clone());
            if self.sending.problem.is_none() {
                dialog = dialog.child(words(
                    say!("Asking nook what this would do…"),
                    14.,
                    theme.muted,
                ));
            }
            dialog.problem.clone_from(&self.sending.problem);
            dialog.buttons = vec![cancel()];
            return div()
                .track_focus(&self.focus)
                .key_context("Dialog")
                .child(dialog.build(cx));
        };
        self.sending.draw(cx);
        let question = &asked.question;
        let mut dialog = Dialog::new(question.title.clone())
            .child(words(self.title.clone(), 14., theme.ink).line_clamp(2));
        if !self.things.is_empty() {
            dialog = dialog.child(self.things(cx));
        }
        if !question.facts.is_empty() {
            let facts = question.facts.iter().map(|fact| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(medium(fact.name.clone(), 12.5, theme.muted))
                    .children(
                        fact.value
                            .lines()
                            .map(|text| words(text.to_owned(), 13.5, theme.ink).min_h(px(6.))),
                    )
            });
            dialog = dialog.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(if theme.is_dark {
                        theme.card_hover
                    } else {
                        theme.card
                    })
                    .children(facts.collect::<Vec<_>>()),
            );
        }
        dialog = dialog
            .children(
                question
                    .warns
                    .iter()
                    .map(|text| strong(text.clone(), 14., theme.ink)),
            )
            .children(
                question
                    .says
                    .iter()
                    .map(|text| words(text.clone(), 14., theme.muted)),
            );
        if let (Some(field), Some(about)) = (&asked.field, &question.field) {
            let is_asked = question
                .says
                .iter()
                .any(|says| says.starts_with(&about.label));
            dialog = dialog.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(4.))
                    // The question above says it already.
                    .children((!is_asked).then(|| label(about.label.clone(), cx)))
                    .child(well(field.clone(), cx)),
            );
        }
        for (at, (choice, made)) in question.choices.iter().zip(&asked.made).enumerate() {
            let view = cx.entity().downgrade();
            let choose = if made.picked.is_open {
                let names = choice.options.iter().map(|option| one_line(option));
                switch(
                    "options",
                    names,
                    made.picked.chosen,
                    move |to, window, cx| {
                        let _ = view.update(cx, |asking, cx| asking.pick(at, to, window, cx));
                    },
                )
                .focus(&made.options)
                .into_any_element()
            } else {
                let change = button("change", say!("Change")).quiet().focus(&made.change);
                let change = change.on_click(cx.listener(move |asking, _, window, cx| {
                    asking.change(at, window, cx);
                }));
                let chosen = one_line(&choice.options[made.picked.chosen]);
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(words(chosen, 13.5, theme.ink))
                    .child(change)
                    .into_any_element()
            };
            dialog = dialog.child(
                div()
                    .id(("choice", at))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(label(choice.label.clone(), cx).flex_none())
                    .child(choose),
            );
        }
        dialog.problem.clone_from(&self.sending.problem);
        let is_harsh = question.is_harsh();
        let does = button("do", question.button.clone())
            .main(!is_harsh)
            .harsh(is_harsh);
        let does = does
            .focus(&self.does)
            .disabled(self.sending.is_sent())
            .on_click(cx.listener(|asking, _, window, cx| {
                asking.perform(window, cx);
            }));
        dialog.left = { self.from.is_some() }.then(|| next_task_switch(cx).into_any_element());
        dialog.buttons = vec![cancel().focus(&self.cancel), does];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|asking, _: &keys::Confirm, window, cx| {
                asking.enter(window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::NextPart, window, cx| it.step(1, window, cx)))
            .on_action(cx.listener(|it, _: &keys::PreviousPart, window, cx| {
                it.step(-1, window, cx);
            }))
            .child(dialog.build(cx))
    }
}

/// Closes what is in front without doing anything.
#[must_use]
pub fn cancel() -> crate::ui::button::Button {
    button("cancel", say!("Cancel")).on_click(|_, window, cx| close(window, cx))
}
