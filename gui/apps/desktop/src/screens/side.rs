//! The sidebar: what needs the person everywhere, the projects and groups, and a few ways on.

use gpui::{
    App, Bounds, Context, Div, FontWeight, Hsla, IntoElement, Pixels, SharedString, Stateful,
    Window, canvas, div, point, prelude::*, px,
};
use nook_app_model::card::Mark;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::{ProjectView, Scope, Snapshot};
use nook_words::say;

use super::{connect, project, usage};
use crate::keys;
use crate::machines;
use crate::nook::Nook;
use crate::shell::places::Listed;
use crate::shell::{self, Shell};
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, words};
use crate::updates::Updates;

pub(crate) const WIDTH: f32 = 232.;
/// How high the name of a place is, with the room around it.
const ROW: f32 = 34.;

fn is_busy(project: &ProjectView) -> bool {
    project.tasks().any(Task::takes_slot)
}

impl Shell {
    pub(crate) fn sidebar(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let snapshot = Nook::read(cx).snapshot().clone();
        let mut rows =
            { self.listed(&snapshot).into_iter() }.map(|listed| self.place(listed, &snapshot, cx));
        let all = rows.next();
        let rows: Vec<_> = rows.collect();
        let shell = cx.entity();
        let note = move |bounds: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
            shell.update(cx, |shell, _| shell.more = bounds.origin);
        };
        let where_it_is = canvas(note, |_, (), _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        div()
            .key_context("Places")
            .track_focus(&self.places.keys)
            .on_action(cx.listener(|it, _: &keys::First, window, cx| {
                it.end_place(false, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::Last, window, cx| {
                it.end_place(true, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::GoToBoard, window, cx| {
                it.go_to(it.scope().clone(), window, cx);
            }))
            .on_action(|_: &keys::AddProject, window, cx| project::add(window, cx))
            .on_action(cx.listener(|it, _: &keys::StopProject, window, cx| {
                if let Scope::Project(name) = it.scope() {
                    let key = { Nook::read(cx).snapshot().project(name) }.map(|it| it.key.clone());
                    if let Some(key) = key {
                        project::stop_or_start(&key, window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|it, _: &keys::Fold, window, cx| {
                let snapshot = Nook::read(cx).snapshot();
                let group = match it.scope() {
                    Scope::Group(id) => Some(id.clone()),
                    Scope::Project(name) => {
                        { snapshot.project(name) }.and_then(|it| it.group.clone())
                    }
                    Scope::All => None,
                };
                if let Some(group) = group {
                    it.fold(&group, window, cx);
                }
            }))
            .flex()
            .flex_col()
            .flex_none()
            .w(px(WIDTH))
            .px(px(10.))
            // Above it are the buttons of the window.
            .pt(px(52.))
            .pb(px(18.))
            .children(all)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .pl(px(12.))
                    .pr(px(6.))
                    .mt(px(14.))
                    .mb(px(6.))
                    .child(
                        medium(say!("Projects"), 12.5, theme.muted)
                            .font(fonts::sans(FontWeight::SEMIBOLD)),
                    )
                    .child(add(cx)),
            )
            .child(
                div()
                    .id("projects")
                    .track_scroll(&self.side_scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .children(rows),
            )
            .children(machine_rows(cx))
            .child(
                side_row("more", say!("More"), cx)
                    .relative()
                    .child(where_it_is)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(keys::ShowMenu), cx)),
            )
            .child(usage::row(cx))
            .children(new_version(cx))
    }

    fn place(&self, listed: Listed, snapshot: &Snapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        let Listed {
            scope,
            number,
            is_member,
        } = listed;
        let number = number.filter(|_| self.has_numbers());
        let theme = cx.theme().clone();
        let is_here = *self.scope() == scope;
        let here = |project: &&ProjectView| match &scope {
            Scope::All => true,
            Scope::Group(id) => project.group.as_ref() == Some(id),
            Scope::Project(name) => project.key.project == *name,
        };
        let projects = || snapshot.projects.iter().filter(here);
        let needs_you: usize = projects().map(ProjectView::needs_you).sum();
        let (is_busy, stop) = match &scope {
            Scope::All => (false, None),
            Scope::Group(id) => {
                let is_folded = self.is_folded(id, snapshot);
                (is_folded && projects().any(is_busy), None)
            }
            Scope::Project(_) => {
                let project = projects().next();
                let stop = project.and_then(ProjectView::stop);
                let stop = stop.map(|stop| match Nook::read(cx).now().clock(stop.at) {
                    Some(at) => say!("Stopped {at}", at),
                    None => say!("Stopped").to_owned(),
                });
                (project.is_some_and(is_busy), stop)
            }
        };
        let name = shell::name_of(&scope, snapshot);
        let hovered = theme.pick.opacity(0.55);
        let fold = match &scope {
            Scope::Group(id) if number.is_none() => {
                let (id, is_folded) = (id.clone(), self.is_folded(id, snapshot));
                Some(
                    div()
                        .id("fold")
                        .absolute()
                        .left(px(4.))
                        .top(px(7.))
                        .size(px(20.))
                        .child(chevron(is_folded, theme.muted))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            cx.stop_propagation();
                            shell.fold(&id, window, cx);
                        })),
                )
            }
            _ => None,
        };
        let id = SharedString::from(match &scope {
            Scope::All => "all".to_owned(),
            Scope::Group(id) => format!("group {id}"),
            Scope::Project(name) => format!("project {name}"),
        });
        let inset = match (&scope, is_member) {
            (Scope::All, _) => 12.,
            (_, true) => 40.,
            _ => 26.,
        };
        let menu_of = match &scope {
            Scope::Project(name) => snapshot.project(name).map(|project| project.key.clone()),
            _ => None,
        };
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(say!(
                one "{name}, {count} needs you",
                many "{name}, {count} need you",
                count = needs_you,
                name
            )))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .pl(px(inset))
            .pr(px(12.))
            .py(px(7.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_here, |it| it.bg(theme.pick))
            .when(!is_here, |it| it.hover(move |style| style.bg(hovered)))
            .when(is_here && self.is_choosing_place(), |it| {
                // Inside, because what scrolls is cut at its edge.
                let ring = div().absolute().inset_0().rounded(px(8.));
                it.child(ring.border_2().border_color(theme.blue))
            })
            .children(fold)
            .children(number.map(|number| {
                { div().absolute().left_0().top_0() }
                    .flex()
                    .items_center()
                    .justify_center()
                    .pr(px(if inset < 20. { 3. } else { 0. }))
                    .w(px(inset))
                    .h(px(ROW))
                    .child(mono(number.to_string(), 11.5, theme.muted))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(medium(name, 14., theme.ink).truncate().flex_1())
                    .when(is_busy, |it| {
                        it.child(sign(Mark::Turns, theme.blue, px(11.)))
                    })
                    .when(needs_you > 0, |it| {
                        it.child(
                            mono(needs_you.to_string(), 12.5, theme.yellow)
                                .font(fonts::mono(FontWeight::BOLD)),
                        )
                    }),
            )
            .children(stop.map(|stop| line(stop, 12., theme.yellow)))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.go_to(scope.clone(), window, cx);
            }))
            .when_some(menu_of, |it, key| {
                it.on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
                    project::open_menu(&key, event.position, window, cx);
                })
            })
    }
}

fn side_row(id: &'static str, name: &'static str, cx: &Context<Shell>) -> Stateful<Div> {
    let theme = cx.theme();
    let (hovered, ink) = (theme.pick.opacity(0.55), theme.ink);
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(name)
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .h(px(33.))
        .px(px(12.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(move |style| style.bg(hovered).text_color(ink))
        .child(words(name, 13.5, theme.body))
}

/// This Mac and those that it is paired with. None without another one.
fn machine_rows(cx: &Context<Shell>) -> Option<Div> {
    let all = machines::all(cx);
    if all.len() < 2 {
        return None;
    }
    let theme = cx.theme();
    let shown = Nook::read(cx).snapshot().machine.clone();
    let rows = all.into_iter().enumerate().map(|(at, machine)| {
        let is_shown = machine.id == shown;
        let (to, menu_of) = (machine.id.clone(), machine.clone());
        let name = SharedString::from(machine.name);
        let hovered = theme.pick.opacity(0.55);
        div()
            .id(("machine", at))
            .role(gpui::Role::Button)
            .aria_label(name.clone())
            .flex_none()
            .pl(px(26.))
            .pr(px(12.))
            .py(px(7.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_shown, |it| it.bg(theme.pick))
            .when(!is_shown, |it| it.hover(move |style| style.bg(hovered)))
            .child(medium(name, 14., theme.ink).truncate())
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.turn_to_machine(&to, window, cx);
            }))
            .when(menu_of.computer.is_some(), |it| {
                it.on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
                    connect::open_menu(&menu_of, event.position, window, cx);
                })
            })
    });
    let title = medium(say!("Machines"), 12.5, theme.muted);
    let title = title.font(fonts::sans(FontWeight::SEMIBOLD));
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .my(px(10.))
            .child(div().pl(px(12.)).mb(px(4.)).child(title))
            .children(rows),
    )
}

/// That there is a newer version, in one quiet line.
fn new_version(cx: &Context<Shell>) -> Option<Stateful<Div>> {
    let text = SharedString::from(Updates::of(cx).read(cx).line()?.text());
    let theme = cx.theme();
    let hovered = theme.pick.opacity(0.55);
    let row = div()
        .id("new-version")
        .role(gpui::Role::Button)
        .aria_label(text.clone())
        .flex_none()
        .px(px(12.))
        .py(px(7.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(move |style| style.bg(hovered))
        .child(words(text, 12.5, theme.blue))
        .on_click(|_, window, cx| super::new_version::open(window, cx));
    Some(row)
}

fn add(cx: &Context<Shell>) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (hovered, color) = (theme.pick.opacity(0.55), theme.muted);
    div()
        .id("add-project")
        .role(gpui::Role::Button)
        .aria_label(say!("Add a project"))
        .size(px(26.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hovered))
        .child(strokes(
            &[&[(8.5, 13.), (17.5, 13.)], &[(13., 8.5), (13., 17.5)]],
            color,
        ))
        .on_click(|_, window, cx| project::add(window, cx))
}

fn chevron(is_folded: bool, color: Hsla) -> impl IntoElement {
    if is_folded {
        strokes(&[&[(8.5, 7.), (11.5, 10.), (8.5, 13.)]], color)
    } else {
        strokes(&[&[(7., 8.5), (10., 11.5), (13., 8.5)]], color)
    }
}

/// A drawing of thin lines, each through its points.
fn strokes(lines: &[&[(f32, f32)]], color: Hsla) -> impl IntoElement + use<> {
    let lines: Vec<Vec<(f32, f32)>> = lines.iter().map(|line| line.to_vec()).collect();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            for line in &lines {
                let mut path = gpui::PathBuilder::stroke(px(1.4));
                for (at, &(x, y)) in line.iter().enumerate() {
                    let place = bounds.origin + point(px(x), px(y));
                    if at == 0 {
                        path.move_to(place);
                    } else {
                        path.line_to(place);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size_full()
}
