//! The tasks that are over: merged, cleaned, or dropped.

use gpui::{
    App, AppContext as _, Context, FocusHandle, Focusable, FontWeight, Render, ScrollHandle,
    SharedString, Window, div, prelude::*, px,
};
use nook_app_model::card::Card;
use nook_app_model::clean::sentence;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::{ProjectView, Scope, Snapshot, TaskKey};
use nook_words::say;

use super::{decide, issues, task};
use crate::keys;
use crate::nook::Nook;
use crate::shell::{self, close};
use crate::ui::button::button;
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::sheet::{cross, sheet};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, mono, strong, words};

pub fn open(scope: Scope, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Closed {
        scope,
        at: 0,
        focus: cx.focus_handle(),
        scroll: ScrollHandle::new(),
    });
    shell::open(view, window, cx);
}

/// The last one first.
#[must_use]
pub fn closed<'a>(snapshot: &'a Snapshot, scope: &Scope) -> Vec<(&'a ProjectView, &'a Task)> {
    let here = snapshot.projects.iter().filter(|project| match scope {
        Scope::Project(name) => project.key.project == *name,
        Scope::Group(group) => project.group.as_ref() == Some(group),
        Scope::All => true,
    });
    let tasks = here.flat_map(|project| project.tasks().map(move |task| (project, task)));
    let mut closed: Vec<_> = tasks.filter(|(_, task)| task.state.is_closed()).collect();
    closed.sort_by_key(|(_, task)| std::cmp::Reverse(task.state_since));
    closed
}

struct Closed {
    scope: Scope,
    at: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Closed {
    fn keys(&self, cx: &App) -> Vec<TaskKey> {
        let snapshot = Nook::read(cx).snapshot();
        let all = closed(snapshot, &self.scope).into_iter();
        all.map(|(project, task)| project.key.task(task.id))
            .collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.keys(cx).len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by).min(last);
        self.scroll.scroll_to_item(self.at);
        cx.notify();
    }

    fn open_task(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.keys(cx).get(self.at) {
            task::open(key.clone(), window, cx);
        }
    }
}

impl Focusable for Closed {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Closed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let nook = Nook::read(cx);
        let tasks = closed(nook.snapshot(), &self.scope);
        let count = tasks.len();
        let title = nook.snapshot().closed_title(&self.scope);
        let names_project = !matches!(self.scope, Scope::Project(_));
        let rows: Vec<_> = tasks
            .into_iter()
            .enumerate()
            .map(|(at, (project, task))| {
                let card = Card::of(task, nook.now());
                let color = theme.of_tone(card.tone);
                let state = sentence(task.state.words());
                let is_chosen = at == self.at;
                let hovered = theme.card_hover.opacity(0.5);
                let says = match card.pull_request {
                    Some(number) => format!("{} #{number}", say!("PR")),
                    None => card.reason,
                };
                div()
                    .id(("closed", at))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(card.title.clone()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(is_chosen, |it| it.bg(theme.card_hover))
                    .when(!is_chosen, |it| it.hover(move |style| style.bg(hovered)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(34.))
                            .child(sign(card.mark, color, px(12.))),
                    )
                    .child(
                        mono(card.task.to_string(), 11.5, theme.muted)
                            .flex_none()
                            .w(px(42.)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_1()
                            .min_w_0()
                            .pr(px(16.))
                            .child(words(card.title, 14., theme.ink).truncate())
                            .children(names_project.then(|| {
                                line(project.label.clone(), 12.5, theme.muted).flex_none()
                            })),
                    )
                    .child(
                        mono(state, 11.5, color)
                            .font(fonts::mono(FontWeight::BOLD))
                            .flex_none()
                            .w(px(82.)),
                    )
                    .child(line(says, 13., theme.muted).flex_none().w(px(361.)))
                    .child(mono(card.age, 11.5, theme.muted).flex_none().w(px(40.)))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.at = at;
                        view.open_task(window, cx);
                        cx.notify();
                    }))
            })
            .collect();
        let about = match count {
            0 => say!("No task is closed yet."),
            _ => say!("Their worktrees are gone. A dropped task can run again from its branch."),
        };
        sheet(cx)
            .key_context("Closed")
            .track_focus(&self.focus)
            .w(px(1080.))
            .max_h(px(712.))
            .on_action(cx.listener(|view, _: &keys::Up, _, cx| view.step(-1, cx)))
            .on_action(cx.listener(|view, _: &keys::Down, _, cx| view.step(1, cx)))
            .on_action(cx.listener(|view, _: &keys::First, _, cx| view.step(isize::MIN, cx)))
            .on_action(cx.listener(|view, _: &keys::Last, _, cx| view.step(isize::MAX, cx)))
            .on_action(cx.listener(|view, _: &keys::PageUp, _, cx| view.step(-3, cx)))
            .on_action(cx.listener(|view, _: &keys::PageDown, _, cx| view.step(3, cx)))
            .on_action(
                cx.listener(|view, _: &keys::Confirm, window, cx| view.open_task(window, cx)),
            )
            .on_action(cx.listener(|view, act: &keys::Act, window, cx| {
                if let Some(key) = view.keys(cx).get(view.at) {
                    decide::start(key, act.0, None, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &keys::ReadIssue, window, cx| {
                if let Some(key) = view.keys(cx).get(view.at) {
                    issues::read_of_task(key, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &keys::OpenOnGitHub, window, cx| {
                if let Some(key) = view.keys(cx).get(view.at) {
                    decide::open_on_github(key, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .h(px(48.))
                    .pl(px(20.))
                    .pr(px(12.))
                    .child(strong(title, 16., theme.ink).truncate())
                    .child(mono(count.to_string(), 11.5, theme.muted))
                    .child(div().flex_1())
                    .child(cross(cx)),
            )
            .child(
                words(about, 14., theme.muted)
                    .flex_none()
                    .px(px(30.))
                    .pt(px(4.))
                    .pb(px(22.)),
            )
            .child(
                div()
                    .id("closed-tasks")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .flex_initial()
                    .min_h_0()
                    .px(px(24.))
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(20.))
                    .h(px(60.))
                    .pt(px(18.))
                    .px(px(22.))
                    .child(
                        button("back", say!("Back to the board"))
                            .quiet()
                            .on_click(|_, window, cx| close(window, cx)),
                    )
                    .when(count > 0, |it| {
                        it.child(button("open", say!("Open")).quiet().on_click(
                            cx.listener(|view, _, window, cx| view.open_task(window, cx)),
                        ))
                    }),
            )
    }
}
