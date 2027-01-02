//! The issues of a project on GitHub, for a new task, and those that nook left out.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString, Window,
    div, prelude::*, px,
};
use nook_app_model::clean::{everything, one_line, sentence};
use nook_app_model::nook_client::unexpected;
use nook_app_model::nook_protocol::issue::Issue;
use nook_app_model::nook_protocol::issue::OpenIssues;
use nook_app_model::nook_protocol::issue::agreement::AgreementPlan;
use nook_app_model::nook_protocol::issue::known::LeftOut;
use nook_app_model::nook_protocol::protocol::{Request, Response};
use nook_app_model::{ProjectKey, ProjectView, TaskKey};
use nook_words::{said_by_daemon, say};

use super::decide::cancel;
use super::new_task;
use super::sending::{Sending, Sends};
use crate::keys;
use crate::nook::{Nook, ask, said};
use crate::shell::{self, close, close_view, warn};
use crate::told::Told;
use crate::ui::button::button;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

/// The sentence over the board if issues wait for the person, or cannot be read.
#[must_use]
pub fn waiting(project: &ProjectView) -> Option<String> {
    let issues = project.live.as_ref()?.issues()?;
    if let Some(problem) = issues.problem.as_ref().or(issues.no_tasks.as_ref()) {
        return Some(say!(
            "Issues make no tasks: {problem}.",
            problem = said_by_daemon(&one_line(problem))
        ));
    }
    let waiting = issues
        .left_out
        .iter()
        .filter(|issue| issue.needs_agreement)
        .count();
    match waiting {
        0 => None,
        count => Some(say!(
            one "{count} issue waits for your agreement.",
            many "{count} issues wait for your agreement.",
            count = count
        )),
    }
}

pub fn open(key: ProjectKey, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Issues::new(key, window, cx));
    shell::open(view, window, cx);
}

pub(crate) struct Issues {
    key: ProjectKey,
    find: Entity<Field>,
    open: Option<OpenIssues>,
    problem: Option<SharedString>,
}

impl Issues {
    fn new(key: ProjectKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find =
            cx.new(|cx| Field::new(|| say!("Find an issue by its number, title, or label"), cx));
        cx.subscribe_in(&find, window, |view, _, event, window, cx| match event {
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submitted => {
                let first = view.found(cx).next().cloned();
                if let Some(issue) = first {
                    view.start(issue, window, cx);
                }
            }
        })
        .detach();
        let of = key.clone();
        ask(
            move |machine| machine.issues(&of),
            |view: &mut Self, answer, _, cx| {
                match answer {
                    Ok(open) => view.open = Some(open),
                    Err(failure) => view.problem = Some(said(&failure).into()),
                }
                cx.notify();
            },
            window,
            cx,
        );
        Self {
            key,
            find,
            open: None,
            problem: None,
        }
    }

    fn found<'a>(&'a self, cx: &App) -> impl Iterator<Item = &'a Issue> {
        let words = self.find.read(cx).text().to_lowercase();
        let all = self.open.iter().flat_map(|open| &open.issues);
        let found = all.filter(move |open| {
            let issue = &open.issue;
            let text = format!(
                "#{} {} {}",
                issue.number,
                issue.title,
                open.labels.join(" ")
            );
            text.to_lowercase().contains(&words)
        });
        found.map(|open| &open.issue)
    }

    fn start(&self, issue: Issue, window: &mut Window, cx: &mut Context<Self>) {
        close(window, cx);
        new_task::open_for(self.key.clone(), issue, window, cx);
    }

    fn left_out(&self, cx: &App) -> Vec<LeftOut> {
        let snapshot = Nook::read(cx).snapshot();
        let project = snapshot.project(&self.key.project);
        let live = project.and_then(|project| project.live.as_ref());
        live.and_then(|live| live.issues())
            .map_or_else(Vec::new, |it| it.left_out.clone())
    }
}

impl Focusable for Issues {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.find.focus_handle(cx)
    }
}

impl Render for Issues {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let left_out = self.left_out(cx);
        let waiting = left_out.iter().enumerate().map(|(at, left)| {
            let (key, number) = (self.key.clone(), left.number);
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(10.))
                .py(px(6.))
                .child(
                    mono(format!("#{number}"), 11.5, theme.muted)
                        .flex_none()
                        .w(px(48.)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(medium(one_line(&left.title), 13.5, theme.ink).truncate())
                        .child(words(
                            format!("{}.", sentence(&one_line(&left.reason))),
                            12.5,
                            theme.muted,
                        )),
                )
                .children(left.needs_agreement.then(|| {
                    button(("read", at), say!("Read it"))
                        .height(px(28.))
                        .on_click(move |_, window, cx| {
                            let view = cx.new(|cx| Agree::new(key.clone(), number, window, cx));
                            shell::open(view, window, cx);
                        })
                }))
        });
        let waiting: Vec<_> = waiting.collect();
        let found: Vec<Issue> = self.found(cx).cloned().collect();
        let is_empty = found.is_empty();
        let rows = found.into_iter().map(|issue| {
            let hovered = theme.card_hover;
            let (number, title) = (issue.number, one_line(&issue.title));
            div()
                .id(("issue", usize::try_from(number).unwrap_or_default()))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(title.clone()))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(
                    mono(format!("#{number}"), 11.5, theme.muted)
                        .flex_none()
                        .w(px(48.)),
                )
                .child(line(title, 13.5, theme.ink))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.start(issue.clone(), window, cx);
                }))
        });
        let rows: Vec<_> = rows.collect();
        let has_more = self.open.as_ref().is_some_and(|open| open.has_more);
        let says = match &self.open {
            None if self.problem.is_none() => Some(say!("Asking GitHub…")),
            Some(_) if is_empty => Some(say!("No open issue fits.")),
            _ => None,
        };
        let name = { Nook::read(cx).snapshot().project(&self.key.project) }
            .map_or_else(String::new, |project| project.label.clone());
        let mut dialog = Dialog::new(say!("Issues")).about(name);
        if !waiting.is_empty() {
            dialog = dialog
                .child(label(say!("Without a task"), cx))
                .children(waiting);
        }
        dialog = dialog
            .child(well(self.find.clone(), cx))
            .children(says.map(|says| words(says, 13.5, theme.muted)))
            .child(div().flex().flex_col().mx(px(-10.)).children(rows))
            .children(has_more.then(|| {
                words(
                    say!("There are more on GitHub than these."),
                    12.5,
                    theme.muted,
                )
            }));
        dialog.problem.clone_from(&self.problem);
        dialog.width = 720.;
        dialog.has_cross = true;
        div().child(dialog.build(cx))
    }
}

/// Shows the text that an agent would get from an issue of somebody else.
struct Agree {
    key: ProjectKey,
    plan: Option<AgreementPlan>,
    sending: Sending,
    focus: FocusHandle,
}

impl Sends for Agree {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl Agree {
    fn new(key: ProjectKey, number: u64, window: &Window, cx: &Context<Self>) -> Self {
        let project = key.project.clone();
        ask(
            move |machine| match machine.request(&Request::PlanAgreement { project, number })? {
                Response::AgreementPlan(plan) => Ok(*plan),
                other => Err(unexpected(other).into()),
            },
            |view: &mut Self, answer, _, cx| {
                match answer {
                    Ok(plan) => view.plan = Some(plan),
                    Err(failure) => view.sending.problem = Some(said(&failure).into()),
                }
                cx.notify();
            },
            window,
            cx,
        );
        Self {
            key,
            plan: None,
            sending: Sending::default(),
            focus: cx.focus_handle(),
        }
    }

    fn agree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = &self.plan else {
            return;
        };
        let (project, issue) = (self.key.project.clone(), plan.issue.clone());
        let number = issue.number;
        self.send(
            say!("You did not agree to issue #{number}.", number),
            move |machine| match machine.request(&Request::AgreeToIssue { project, issue })? {
                Response::AgreementRecorded => Ok(()),
                other => Err(unexpected(other).into()),
            },
            move |()| {
                Told::done(say!(
                    "Agreed to issue #{number}. It gets a task while its text stays so.",
                    number
                ))
            },
            |agree, (), window, cx| close_view(agree, window, cx),
            window,
            cx,
        );
    }
}

impl Focusable for Agree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Agree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut dialog = Dialog::new(say!("Agree to an issue"));
        if let Some(plan) = &self.plan {
            self.sending.draw(cx);
            let is_enough = plan.agreement.is_enough();
            let about = if is_enough {
                say!("Nobody has to agree to it.").to_owned()
            } else {
                say!(
                    "{author} wrote it, who is no member of the repository. An agent would get \
                     this text, so look for what it should not do.",
                    author = one_line(&plan.author)
                )
            };
            dialog = dialog
                .child(words(about, 14., theme.body))
                .child(text_of(&plan.issue, cx));
            let agree = button("agree", say!("Agree"))
                .main(true)
                .disabled(is_enough || self.sending.is_sent());
            let agree = agree.on_click(cx.listener(|view, _, window, cx| view.agree(window, cx)));
            dialog.buttons = vec![cancel(), agree];
        } else {
            let says = { self.sending.problem.is_none() }.then_some(say!("Asking GitHub…"));
            dialog = dialog.children(says.map(|says| words(says, 14., theme.muted)));
            dialog.buttons = vec![cancel()];
        }
        dialog.problem.clone_from(&self.sending.problem);
        dialog.width = 680.;
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| {
                if view.sending.takes_enter(cx) {
                    view.agree(window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}

/// As it was written, without a look of its own, because it comes from anybody.
fn text_of(issue: &Issue, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let body = everything(&issue.body);
    let rows: Vec<_> = { body.lines() }
        .map(|row| words(row.to_owned(), 13.5, theme.body).min_h(px(10.)))
        .collect();
    div()
        .id("issue-text")
        .flex()
        .flex_col()
        .gap(px(4.))
        .max_h(px(420.))
        .overflow_y_scroll()
        .p(px(14.))
        .rounded(px(10.))
        .bg(if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        })
        .child(strong(
            format!("#{} {}", issue.number, one_line(&issue.title)),
            14.,
            theme.ink,
        ))
        .children(rows)
}

/// The issue of the task, as GitHub has it now.
pub fn read_of_task(key: &TaskKey, window: &mut Window, cx: &mut App) {
    let snapshot = Nook::read(cx).snapshot().clone();
    let issue = snapshot.task(key).and_then(|task| task.issue.as_ref());
    let Some(number) = issue.map(|issue| issue.number) else {
        return warn(say!("The task has no issue."), window, cx);
    };
    let key = key.of_project();
    let view = cx.new(|cx| ReadIssue::new(key, number, window, cx));
    shell::open(view, window, cx);
}

struct ReadIssue {
    issue: Option<(Issue, bool)>,
    problem: Option<SharedString>,
    focus: FocusHandle,
}

impl ReadIssue {
    fn new(key: ProjectKey, number: u64, window: &Window, cx: &Context<Self>) -> Self {
        ask(
            move |machine| machine.issue(&key, number),
            |view: &mut Self, answer, _, cx| {
                match answer {
                    Ok(named) => view.issue = Some((named.issue, named.is_closed)),
                    Err(failure) => view.problem = Some(said(&failure).into()),
                }
                cx.notify();
            },
            window,
            cx,
        );
        Self {
            issue: None,
            problem: None,
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for ReadIssue {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ReadIssue {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = match &self.issue {
            Some((_, true)) => say!("Closed on GitHub"),
            _ => "",
        };
        let mut dialog = Dialog::new(say!("The issue")).about(about);
        dialog = match &self.issue {
            Some((issue, _)) => dialog.child(text_of(issue, cx)),
            None if self.problem.is_none() => {
                dialog.child(words(say!("Asking GitHub…"), 14., cx.theme().muted))
            }
            None => dialog,
        };
        if let Some((issue, _)) = &self.issue
            && issue.url.starts_with("https://github.com/")
        {
            let url = issue.url.clone();
            let open = button("github", say!("Open on GitHub"));
            dialog.buttons = vec![open.on_click(move |_, _, cx| cx.open_url(&url))];
        }
        dialog.problem.clone_from(&self.problem);
        dialog.width = 680.;
        dialog.has_cross = true;
        div().track_focus(&self.focus).child(dialog.build(cx))
    }
}
