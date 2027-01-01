//! The sidebar: what needs the person everywhere, the projects and groups, and a few ways on.

use gpui::{
    App, Bounds, Context, Div, FontWeight, Hsla, IntoElement, Pixels, SharedString, Stateful,
    Window, canvas, div, point, prelude::*, px,
};
use nook_app_model::card::Mark;
use nook_app_model::nook_protocol::project::group::GroupId;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::{ProjectView, Scope, Snapshot};

use super::{closed, project, usage};
use crate::keys;
use crate::nook::Nook;
use crate::shell::{self, Shell};
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, words};

pub(crate) const WIDTH: f32 = 232.;

/// The places in the order of the sidebar. A group stands where its first project would.
#[must_use]
pub fn scopes(snapshot: &Snapshot, is_folded: impl Fn(&GroupId) -> bool) -> Vec<Scope> {
    let mut scopes = vec![Scope::All];
    let mut shown: Vec<&GroupId> = Vec::new();
    for project in &snapshot.projects {
        let Some(group) = &project.group else {
            scopes.push(Scope::Project(project.key.project.clone()));
            continue;
        };
        if shown.contains(&group) {
            continue;
        }
        shown.push(group);
        scopes.push(Scope::Group(group.clone()));
        if !is_folded(group) {
            let members = snapshot
                .projects
                .iter()
                .filter(|it| it.group.as_ref() == Some(group));
            scopes.extend(members.map(|it| Scope::Project(it.key.project.clone())));
        }
    }
    scopes
}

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
        let scopes = scopes(&snapshot, |group| self.is_folded(group));
        let mut rows = scopes
            .into_iter()
            .map(|scope| self.place(scope, &snapshot, cx));
        let all = rows.next();
        let rows: Vec<_> = rows.collect();
        let closed = self.board(&snapshot).closed;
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
                        medium("Projects", 12.5, theme.muted)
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
            .child(
                side_row("closed", "Closed tasks", cx)
                    .child(mono(
                        if closed == 0 {
                            String::new()
                        } else {
                            closed.to_string()
                        },
                        12.,
                        theme.muted,
                    ))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        closed::open(shell.scope().clone(), window, cx);
                    })),
            )
            .child(
                side_row("more", "More", cx)
                    .relative()
                    .child(where_it_is)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(keys::ShowMenu), cx)),
            )
            .child(usage::row(cx))
    }

    fn place(&self, scope: Scope, snapshot: &Snapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let is_here = *self.scope() == scope;
        let here = |project: &&ProjectView| match &scope {
            Scope::All => true,
            Scope::Group(id) => project.group.as_ref() == Some(id),
            Scope::Project(name) => project.key.project == *name,
        };
        let projects = || snapshot.projects.iter().filter(here);
        let needs_you: usize = projects().map(ProjectView::needs_you).sum();
        let (is_busy, is_member, stop) = match &scope {
            Scope::All => (false, false, None),
            Scope::Group(id) => (self.is_folded(id) && projects().any(is_busy), false, None),
            Scope::Project(_) => {
                let project = projects().next();
                let stop = project.and_then(ProjectView::stop);
                let stop = stop.map(|stop| match Nook::read(cx).now().clock(stop.at) {
                    Some(at) => format!("Stopped {at}"),
                    None => "Stopped".to_owned(),
                });
                (
                    project.is_some_and(is_busy),
                    project.is_some_and(|it| it.group.is_some()),
                    stop,
                )
            }
        };
        let name = shell::name_of(&scope, snapshot);
        let hovered = theme.pick.opacity(0.55);
        let fold = match &scope {
            Scope::Group(id) => {
                let (id, is_folded) = (id.clone(), self.is_folded(id));
                Some(
                    div()
                        .id("fold")
                        .absolute()
                        .left(px(4.))
                        .top(px(7.))
                        .size(px(20.))
                        .child(chevron(is_folded, theme.muted))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            cx.stop_propagation();
                            shell.fold(&id, cx);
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
            .aria_label(SharedString::from(format!("{name}, {needs_you} need you")))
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
            .children(fold)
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

fn add(cx: &Context<Shell>) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (hovered, color) = (theme.pick.opacity(0.55), theme.muted);
    div()
        .id("add-project")
        .role(gpui::Role::Button)
        .aria_label("Add a project")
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
