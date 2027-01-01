//! Every decision about a task is asked first, in a dialog that says what it does.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString, Window,
    div, prelude::*, px,
};
use nook_app_model::TaskKey;
use nook_app_model::action::Do;
use nook_app_model::ask::Answer;
use nook_app_model::clean::one_line;
use nook_app_model::dialog::{Given, Question};
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::review::{Reason, Review};

use super::talk;
use super::task::is_path;
use crate::keys;
use crate::nook::{Nook, ask, said};
use crate::shell::{self, close, say, warn};
use crate::ui::button::{button, switch};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::mark::dot;
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

/// For as long as this, a dialog takes no enter: it was meant for what was there before, as when
/// somebody goes through the reasons in a hurry.
const NOT_READ_YET: Duration = Duration::from_millis(400);

/// Opens the dialog for `by`, or the conversation if there is one. The `details` are those that the
/// person sees, if they see any.
pub fn start(
    key: &TaskKey,
    by: Do,
    details: Option<Arc<TaskDetails>>,
    window: &mut Window,
    cx: &mut App,
) {
    let snapshot = Arc::clone(Nook::read(cx).snapshot());
    let Some(task) = snapshot.task(key) else {
        return;
    };
    if let Some(why) = by.why_not(task) {
        return warn(why, window, cx);
    }
    if by == Do::Talk && task.has_open_talk() {
        return talk::open(key.clone(), window, cx);
    }
    let key = key.clone();
    let view = cx.new(|cx| Asking::new(key, by, details, window, cx));
    shell::open(view, window, cx);
}

/// Rejects with what the person wrote beside the evidence, where they saw what it is about.
pub fn reject<V: 'static>(
    key: &TaskKey,
    details: Arc<TaskDetails>,
    reason: String,
    then: impl FnOnce(&mut V, bool, &mut Window, &mut Context<V>) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let key = key.clone();
    let task = Nook::read(cx).snapshot().task(&key).cloned();
    ask(
        move |machine| {
            let Some(task) = task else {
                return Ok("The task is gone.".to_owned());
            };
            let question = machine.question(&key, &task, &details, 0, Do::Reject)?;
            let given = Given {
                text: reason,
                ..Given::default()
            };
            machine.perform(&key, &question, &given)
        },
        |view, answer, window, cx| {
            let is_done = answer.is_ok();
            tell(answer, window, cx);
            then(view, is_done, window, cx);
        },
        window,
        cx,
    );
}

fn tell(answer: Answer<String>, window: &mut Window, cx: &mut App) {
    match answer {
        Ok(done) => say(done, window, cx),
        Err(failure) => warn(said(&failure), window, cx),
    }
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
            "The task has no pull request and no issue on GitHub.",
            window,
            cx,
        ),
    }
}

/// The question, once the daemon has said what would happen.
struct Asked {
    question: Question,
    chosen: Vec<usize>,
    field: Option<Entity<Field>>,
}

struct Asking {
    key: TaskKey,
    by: Do,
    title: SharedString,
    focus: FocusHandle,
    cancel: FocusHandle,
    does: FocusHandle,
    /// When the question was drawn first.
    drawn: Option<Instant>,
    asked: Option<Asked>,
    /// What an approval is about, and whether it was looked at.
    reasons: Vec<(Reason, bool)>,
    problem: Option<SharedString>,
    is_sent: bool,
}

impl Asking {
    fn new(
        key: TaskKey,
        by: Do,
        details: Option<Arc<TaskDetails>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = Nook::read(cx).snapshot().task(&key).cloned();
        let title = task
            .as_ref()
            .map_or_else(String::new, |task| one_line(&task.title()));
        let asking = Self {
            key: key.clone(),
            by,
            title: title.into(),
            focus: cx.focus_handle(),
            cancel: cx.focus_handle(),
            does: cx.focus_handle(),
            drawn: None,
            asked: None,
            reasons: Vec::new(),
            problem: None,
            is_sent: false,
        };
        let Some(task) = task else {
            return asking;
        };
        let seen = {
            let nook = Nook::read(cx);
            let review = details.as_ref().map(|details| Review::of(&task, details));
            review.map(|review| {
                let is_seen = |reason: &Reason| nook.has_seen(&key, &review, reason);
                let seen = review.reasons.iter().map(is_seen).collect::<Vec<_>>();
                (review, seen)
            })
        };
        ask(
            move |machine| {
                let details = match details {
                    Some(details) => details,
                    None => Arc::new(machine.details(&key)?),
                };
                Ok((key, task, details))
            },
            move |asking: &mut Self, answer, window, cx| match answer {
                Ok((key, task, details)) => {
                    let (review, seen) = seen.unwrap_or_else(|| {
                        let review = Review::of(&task, &details);
                        let nook = Nook::read(cx);
                        let seen = { review.reasons.iter() }
                            .map(|reason| nook.has_seen(&key, &review, reason))
                            .collect();
                        (review, seen)
                    });
                    let left = seen.iter().filter(|seen| !**seen).count();
                    if by == Do::Approve {
                        asking.reasons = review.reasons.into_iter().zip(seen).collect();
                    }
                    ask(
                        move |machine| machine.question(&key, &task, &details, left, by),
                        Self::take,
                        window,
                        cx,
                    );
                }
                Err(failure) => asking.fail(said(&failure), cx),
            },
            window,
            cx,
        );
        asking
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.problem = Some(why.into());
        self.is_sent = false;
        cx.notify();
    }

    fn take(&mut self, answer: Answer<Question>, window: &mut Window, cx: &mut Context<Self>) {
        let question = match answer {
            Ok(question) => question,
            Err(failure) => return self.fail(said(&failure), cx),
        };
        let field = question.field.as_ref().map(|asked| {
            let (text, is_one_line) = (asked.text.clone(), asked.is_one_line);
            let rows = if asked.is_needed { 3 } else { 1 };
            let field = cx.new(|cx| {
                let field = Field::new("", cx);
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
                FieldEvent::Changed => asking.problem = None,
            })
            .detach();
            field
        });
        // What cannot be taken back is not what enter does at first.
        if self.by == Do::Merge || self.by.is_harsh() {
            window.focus(&self.cancel, cx);
        } else if let Some(field) = &field {
            window.focus(&field.focus_handle(cx), cx);
        }
        let chosen = question
            .choices
            .iter()
            .map(|choice| choice.chosen)
            .collect();
        self.asked = Some(Asked {
            question,
            chosen,
            field,
        });
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !is_read(self.drawn, cx.background_executor().now()) {
            return;
        }
        if self.cancel.is_focused(window) {
            close(window, cx);
        } else {
            self.perform(window, cx);
        }
    }

    /// The keys go to the field, to `Cancel`, and to the button that does it, in a circle.
    fn step(&self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.asked.as_ref().and_then(|asked| asked.field.as_ref());
        let field = field.map(|field| field.focus_handle(cx));
        let parts: Vec<_> = field
            .into_iter()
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

    fn perform(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asked) = self.asked.as_ref().filter(|_| !self.is_sent) else {
            return;
        };
        let question = asked.question.clone();
        let text = asked
            .field
            .as_ref()
            .map(|field| field.read(cx).text().to_owned());
        let given = Given {
            text: text.unwrap_or_default(),
            chosen: asked.chosen.clone(),
        };
        self.is_sent = true;
        self.problem = None;
        let (key, by) = (self.key.clone(), self.by);
        ask(
            move |machine| machine.perform(&key, &question, &given),
            move |asking: &mut Self, answer, window, cx| match answer {
                Ok(done) => {
                    close(window, cx);
                    if by == Do::Talk {
                        talk::open(asking.key.clone(), window, cx);
                    } else {
                        say(done, window, cx);
                    }
                }
                Err(failure) => asking.fail(said(&failure), cx),
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn reasons(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rows = self.reasons.iter().map(move |(reason, is_seen)| {
            let about = reason.about.clone().or_else(|| reason.says.clone());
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
                .child(strong(reason.title.clone(), 14., theme.ink).flex_none())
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
            if self.problem.is_none() {
                dialog = dialog.child(words("Asking nook what this would do…", 14., theme.muted));
            }
            dialog.problem.clone_from(&self.problem);
            dialog.buttons = vec![cancel()];
            return div()
                .track_focus(&self.focus)
                .key_context("Dialog")
                .child(dialog.build(cx));
        };
        let now = cx.background_executor().now();
        self.drawn.get_or_insert(now);
        let question = &asked.question;
        let mut dialog = Dialog::new(question.title.clone())
            .child(strong(self.title.clone(), 14., theme.ink).line_clamp(2));
        if !self.reasons.is_empty() {
            dialog = dialog.child(self.reasons(cx));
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
        for (at, choice) in question.choices.iter().enumerate() {
            let view = cx.entity().downgrade();
            let names = choice.options.iter().map(|option| one_line(option));
            let chosen = asked.chosen.get(at).copied().unwrap_or(choice.chosen);
            let choose = switch("choice", names, chosen, move |to, _, cx| {
                let _ = view.update(cx, |asking, cx| {
                    let chosen = asking
                        .asked
                        .as_mut()
                        .and_then(|asked| asked.chosen.get_mut(at));
                    if let Some(chosen) = chosen {
                        *chosen = to;
                        cx.notify();
                    }
                });
            });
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
        dialog.problem.clone_from(&self.problem);
        let is_harsh = self.by.is_harsh();
        let does = button("do", question.button.clone())
            .main(!is_harsh)
            .harsh(is_harsh);
        let does = does
            .focus(&self.does)
            .disabled(self.is_sent)
            .on_click(cx.listener(|asking, _, window, cx| {
                asking.perform(window, cx);
            }));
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

fn is_read(drawn: Option<Instant>, now: Instant) -> bool {
    drawn.is_some_and(|drawn| now.saturating_duration_since(drawn) >= NOT_READ_YET)
}

/// Closes what is in front without doing anything.
#[must_use]
pub fn cancel() -> crate::ui::button::Button {
    button("cancel", "Cancel").on_click(|_, window, cx| close(window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_takes_no_enter_before_it_can_be_read() {
        let now = Instant::now();
        assert!(!is_read(None, now));
        assert!(!is_read(Some(now), now));
        assert!(!is_read(Some(now), now + Duration::from_millis(150)));
        assert!(is_read(Some(now), now + NOT_READ_YET));
    }
}
