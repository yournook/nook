//! The four columns of a project or a group, and what needs the person everywhere.

use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Div, Focusable as _, FontWeight, Hsla, IntoElement, PathBuilder, Pixels,
    SharedString, Stateful, Window, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::*, px, size,
};
use nook_app_model::card::{Card, Mark};
use nook_app_model::clean::one_line;
use nook_app_model::nook_client::text::behind;
use nook_app_model::nook_client::ui_settings::KeyAction;
use nook_app_model::nook_client::update::Version;
use nook_app_model::nook_protocol::board::{Board, Group};
use nook_app_model::{Link, Older, Scope, Snapshot, Spot};
use nook_words::say;

use super::card::CardFace;
use super::{issues, new_task, new_version, project, talk};
use crate::keys;
use crate::machines;
use crate::nook::Nook;
use crate::settings::in_use;
use crate::shell::{Shell, name_of};
use crate::ui::button::{Button, button, width_of};
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::scrollbar::scrollbar;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, told, words};
use crate::updates::Updates;

/// How wide the columns are beside each other.
const WIDTHS: [f32; 4] = [20., 26., 32., 22.];
/// An empty queue folds to its heading, and most of its width goes to what needs the person.
const WIDTHS_WITHOUT_QUEUE: [f32; 4] = [0., 29., 45., 26.];
/// The stages of a card have room, and in a column without cards the heading.
const NARROWEST: f32 = 200.;
const NARROWEST_WITHOUT_CARDS: f32 = 150.;
const FIND_WIDTH: f32 = 220.;
/// Its text and its key have room.
const FIND_NARROWEST: f32 = 150.;

/// Between the parts of the head.
const GAP: f32 = 12.;

/// How wide `Closed tasks` is in the chosen language. If it took more than is counted here, it
/// would come and go without an end.
fn closed_width(window: &Window) -> Pixels {
    width_of(say!("Closed tasks"), window).ceil() + px(4.)
}

/// Whether the head has room for `Closed tasks` too, without taking any from the search. The `room`
/// is what the search has, next to it if `is_there`.
fn has_room_for_closed(room: Pixels, closed: Pixels, is_there: bool) -> bool {
    let closed = closed + px(GAP);
    let taken = if is_there { closed } else { px(0.) };
    room + taken >= px(FIND_WIDTH) + closed
}

/// `None` if there is only room for an icon. While it `is_used`, other things make room.
fn find_width(room: Pixels, is_used: bool) -> Option<Pixels> {
    let narrowest = px(FIND_NARROWEST);
    (is_used || room >= narrowest).then(|| room.clamp(narrowest, px(FIND_WIDTH)))
}

fn lens(color: Hsla) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
        let ring = Bounds::new(at(0., 0.), size(px(10.), px(10.)));
        window.paint_quad(
            fill(ring, gpui::transparent_black())
                .corner_radii(px(5.))
                .border_widths(px(1.5))
                .border_color(color),
        );
        let mut handle = PathBuilder::stroke(px(1.5));
        handle.move_to(at(8.5, 8.5));
        handle.line_to(at(12.5, 12.5));
        if let Ok(handle) = handle.build() {
            window.paint_path(handle, color);
        }
    };
    canvas(|_, _, _| {}, paint).size(px(13.))
}

/// One with ctrl is known from other programs. Nobody can change the last one.
fn key_to_find(cx: &App) -> String {
    let keys = in_use(cx).keys().of(KeyAction::Find);
    let with_ctrl = keys.iter().find(|keys| keys.first.ctrl);
    let key = with_ctrl.or_else(|| keys.first());
    key.map_or_else(|| "cmd+f".to_owned(), ToString::to_string)
}

impl Shell {
    /// Takes the room that the head has left: as a field, and if that is too narrow as an icon.
    fn find(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let has_words = !self.find.read(cx).text().is_empty();
        let has_keys = self.find.focus_handle(cx).is_focused(window);
        let is_used = has_words || has_keys;
        let content = if let Some(width) = find_width(self.find_room, is_used) {
            let empty = div()
                .id("empty-find")
                .role(gpui::Role::Button)
                .aria_label(say!("Show every task"))
                .flex_none()
                .px(px(4.))
                .text_size(px(13.))
                .text_color(theme.ink)
                .cursor_pointer()
                .child("×")
                .on_click(cx.listener(|shell, _, _, cx| {
                    // The click on the field gives it the keys.
                    cx.stop_propagation();
                    shell.empty_find(cx);
                }));
            let key = mono(key_to_find(cx), 11., theme.dim).flex_none();
            div()
                .id("find")
                .key_context("Find")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .w(width)
                .h(px(30.))
                .pl(px(10.))
                .pr(px(if has_words { 4. } else { 10. }))
                .rounded(px(8.))
                .border_1()
                .border_color(if has_words {
                    theme.yellow_line
                } else if has_keys {
                    theme.frame
                } else {
                    gpui::transparent_black()
                })
                .bg(if has_words { theme.marked } else { theme.card })
                .child(div().flex_1().min_w_0().child(self.find.clone()))
                .children((!is_used).then_some(key))
                .children(has_words.then_some(empty))
                // Also beside the text.
                .on_click(cx.listener(|shell, _, window, cx| shell.open_find(window, cx)))
        } else {
            let hovered = theme.card_hover;
            div()
                .id("open-find")
                .role(gpui::Role::Button)
                .aria_label(say!("Find a task"))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(30.))
                .rounded(px(8.))
                .bg(theme.card)
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(lens(theme.body))
                .on_click(cx.listener(|shell, _, window, cx| shell.open_find(window, cx)))
        };
        let shell = cx.entity().downgrade();
        let note = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let shell = shell.clone();
            let closed = closed_width(window);
            // Not while it is drawn.
            cx.defer(move |cx| {
                let _ = shell.update(cx, |shell, cx| {
                    let room = bounds.size.width;
                    let shows = has_room_for_closed(room, closed, shell.shows_closed);
                    // Another language changes only the second one.
                    if (shell.find_room, shell.shows_closed) != (room, shows) {
                        (shell.find_room, shell.shows_closed) = (room, shows);
                        cx.notify();
                    }
                });
            });
        };
        let room = canvas(note, |_, (), _, _| {}).absolute().size_full();
        let narrowest = if is_used { FIND_NARROWEST } else { 30. };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w(px(narrowest))
            .justify_end()
            .child(room)
            .child(content)
    }

    pub(crate) fn head(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let snapshot = Nook::read(cx).snapshot().clone();
        let about = match self.scope() {
            Scope::All | Scope::Project(_) => None,
            Scope::Group(id) => { snapshot.groups.iter().find(|group| group.id == *id) }
                .map(|group| say!("group of {number}", number = group.projects.len())),
        };
        let needs_you = (*self.scope() == Scope::All).then(|| snapshot.needs_you());
        let lead = self.leads(&snapshot).map(|of| {
            button(
                "lead",
                say!("Lead of {name}", name = name_of(self.scope(), &snapshot)),
            )
            .height(px(30.))
            .quiet()
            .on_click(move |_, window, cx| talk::open_lead(of.clone(), window, cx))
        });
        let closed = self.shows_closed.then(|| {
            let closed = button("closed", say!("Closed tasks"))
                .height(px(30.))
                .quiet()
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(keys::ShowClosed), cx);
                });
            { div().flex().flex_none().justify_center() }
                .w(closed_width(window))
                .child(closed)
        });
        let new = self.project(&snapshot).map(|project| {
            let key = project.key.clone();
            button("new", say!("New task"))
                .height(px(30.))
                .on_click(move |_, window, cx| new_task::open(key.clone(), window, cx))
        });
        div()
            .id("head")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .h(px(44.))
            // Without the sidebar, the buttons of the window are there.
            .pl(px(if self.hides_sidebar { 86. } else { 34. }))
            .pr(px(12.))
            .child(strong(name_of(self.scope(), &snapshot), 18., theme.ink).truncate())
            .children((!machines::is_here(cx)).then(|| {
                let on = say!("on {name}", name = machines::name_of(&snapshot.machine, cx));
                words(on, 12.5, theme.muted).flex_none()
            }))
            .children(needs_you.filter(|count| *count > 0).map(|count| {
                mono(count.to_string(), 13., theme.yellow).font(fonts::mono(FontWeight::BOLD))
            }))
            .children(about.map(|about| words(about, 12.5, theme.muted).flex_none()))
            .child(self.find(window, cx))
            .children(closed)
            .children(lead.map(|lead| div().flex_none().px(px(8.)).child(lead)))
            .children(new)
    }

    pub(crate) fn columns(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let snapshot = Nook::read(cx).snapshot().clone();
        let board = self.board(&snapshot);
        let content = if snapshot.projects.is_empty() {
            Self::without_projects(&snapshot, cx).into_any_element()
        } else if *self.scope() == Scope::All {
            if board.column(Group::NeedsYou).is_empty() {
                nothing(say!("Nothing needs you."), cx).into_any_element()
            } else {
                let cards = self.cards(Group::NeedsYou, &board, &snapshot, window, cx);
                let cards = div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(860.))
                    .child(cards);
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(20.))
                    .child(cards)
                    .into_any_element()
            }
        } else if board.is_empty() {
            let has_closed = board.closed > 0;
            let says = if has_closed {
                say!("No open tasks.")
            } else {
                say!("No tasks yet.")
            };
            let key = self.project(&snapshot).map(|project| project.key.clone());
            nothing(says, cx)
                .children(key.map(|key| {
                    button("first", say!("New task"))
                        .main(true)
                        .on_click(move |_, window, cx| new_task::open(key.clone(), window, cx))
                }))
                .into_any_element()
        } else {
            let has_queue = !board.column(Group::Queued).is_empty();
            let widths = if has_queue {
                WIDTHS
            } else {
                WIDTHS_WITHOUT_QUEUE
            };
            let columns = Group::COLUMNS
                .into_iter()
                .zip(widths)
                .map(|(group, width)| {
                    let narrowest = if board.column(group).is_empty() {
                        NARROWEST_WITHOUT_CARDS
                    } else {
                        NARROWEST
                    };
                    let column = div().flex().flex_col().min_h_0();
                    let column = if width > 0. {
                        column
                            .min_w(px(narrowest))
                            .flex_basis(px(0.))
                            .flex_grow_1()
                            .map(|mut it| {
                                it.style().flex_grow = Some(width);
                                it
                            })
                    } else {
                        column.flex_none()
                    };
                    column
                        .child(self.heading(group, &board, &snapshot, cx))
                        .child(self.cards(group, &board, &snapshot, window, cx))
                });
            let columns: Vec<_> = columns.collect();
            div()
                .id("columns")
                .track_scroll(&self.across)
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(20.))
                .px(px(20.))
                .when(!snapshot.link.is_online(), |it| it.opacity(0.6))
                .children(columns)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .pt(px(10.))
            // The keys are in the sidebar then.
            .when(self.is_choosing_place(), |it| it.opacity(0.55))
            .children(self.notices(&snapshot, cx))
            .child(content)
    }

    /// Before the first project.
    fn without_projects(snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        if let Some(misfit) = Misfit::of(&snapshot.link, cx) {
            return nothing("", cx)
                .px(px(40.))
                .child(
                    told(&misfit.says, 16., cx.theme().body)
                        .max_w(px(560.))
                        .text_center(),
                )
                .children(misfit.button.map(|it| it.main(true)));
        }
        match snapshot.link {
            Link::Online => nothing(say!("No projects yet."), cx).child(
                button("add-first", say!("Add a project"))
                    .main(true)
                    .on_click(|_, window, cx| project::add(window, cx)),
            ),
            Link::Connecting => nothing("", cx),
            _ => nothing(say!("No connection to nook."), cx),
        }
    }

    fn heading(
        &self,
        group: Group,
        board: &Board<Spot>,
        snapshot: &Snapshot,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let count = board.column(group).len();
        let (ink, color) = match group {
            Group::Queued => (theme.muted, theme.muted),
            Group::Working => (theme.ink, theme.blue),
            Group::NeedsYou => (theme.ink, theme.yellow),
            Group::Ready => (theme.ink, theme.green),
        };
        let color = if count == 0 { theme.muted } else { color };
        // A conversation has no slot, so the number in front is of those that have one.
        let slots = (group == Group::Working)
            .then(|| self.slots(snapshot))
            .flatten();
        let number = slots.map_or(count, |_| board.running);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .px(px(14.))
            .pb(px(10.))
            .h(px(31.))
            .child(medium(group.title(), 16.5, ink).flex_none())
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(5.))
                    .child(
                        mono(number.to_string(), 12.5, color).font(fonts::mono(FontWeight::BOLD)),
                    )
                    .children(
                        slots.map(|slots| {
                            mono(say!("of {total}", total = slots), 12.5, theme.muted)
                        }),
                    ),
            )
    }

    /// How many tasks can run at the same time here, if every project says it.
    fn slots(&self, snapshot: &Snapshot) -> Option<usize> {
        let here = { snapshot.projects.iter() }.filter(|project| match self.scope() {
            Scope::Project(name) => project.key.project == *name,
            Scope::Group(id) => project.group.as_ref() == Some(id),
            Scope::All => true,
        });
        here.map(|project| project.slots()?.max_parallel.map(usize::from))
            .sum()
    }

    fn cards(
        &self,
        group: Group,
        board: &Board<Spot>,
        snapshot: &Snapshot,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let scroll = &self.columns[group.column()];
        let searched = self.searched(cx);
        let names_projects = !matches!(self.scope(), Scope::Project(_));
        let cards: Vec<Stateful<Div>> = { board.column(group).iter() }
            .filter_map(|&spot| {
                let (project, task) = snapshot.at(spot)?;
                let key = snapshot.key(spot)?;
                let card = Card::of(task, Nook::read(cx).now());
                let is_chosen = self.chosen() == Some(&key);
                let is_faded = { searched.as_ref() }
                    .is_some_and(|words| !card.title.to_lowercase().contains(words.as_str()));
                let (usual, hovered) = if is_chosen {
                    (theme.chosen, theme.chosen)
                } else {
                    (theme.card, theme.card_hover)
                };
                let name: SharedString = say!(
                    "Task {id}: {title}. {reason}",
                    id = card.task,
                    title = card.title,
                    reason = card.reason
                )
                .into();
                Some(
                    div()
                        .id(SharedString::from(format!("{}/{}", key.project, key.task)))
                        .role(gpui::Role::Button)
                        .aria_label(name)
                        .flex_none()
                        .px(px(14.))
                        .pt(px(12.))
                        .pb(px(11.))
                        .rounded(px(10.))
                        .bg(usual)
                        .cursor_pointer()
                        .hover(move |style| style.bg(hovered))
                        .when(is_faded, |it| it.opacity(0.32))
                        .child(CardFace {
                            card,
                            project: names_projects.then(|| project.label.clone().into()),
                        })
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.open_card(key.clone(), window, cx);
                        })),
                )
            })
            .collect();
        let is_empty = cards.is_empty();
        let has_more = !is_empty && scroll.max_offset().y + scroll.offset().y > px(1.);
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .id(group.title())
                    .track_scroll(scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .pb(px(14.))
                    .children(cards),
            )
            // Where there are more cards than are shown, the edge fades.
            .when(has_more, |it| {
                it.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(36.))
                        .bg(linear_gradient(
                            0.,
                            linear_color_stop(theme.panel, 0.),
                            linear_color_stop(theme.panel.opacity(0.), 1.),
                        )),
                )
            })
            // An empty column would have one from top to bottom, for its margin.
            .children((!is_empty).then(|| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(-12.))
                    .w(px(12.))
                    .child(scrollbar(
                        SharedString::from(format!("scrollbar of {}", group.title())),
                        scroll,
                        Rc::from([]),
                    ))
            }))
    }

    /// What is wrong, or waits, in one row above the board for each.
    fn notices(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = cx.theme().clone();
        let mut rows = Vec::new();
        let row = |mark, color, text: String| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .mx(px(20.))
                .mb(px(12.))
                .pl(px(14.))
                .pr(px(10.))
                .min_h(px(44.))
                .rounded(px(9.))
                .bg(theme.card)
                .child(sign(mark, color, px(13.)))
                .child(line(text, 13., theme.body).flex_1())
        };
        if let Some(misfit) = Misfit::of(&snapshot.link, cx) {
            // Without projects, it has the place of the board.
            if !snapshot.projects.is_empty() {
                let text = say!("{says} What you see can be old.", says = misfit.says);
                let update = misfit.button.map(|it| it.height(px(28.)));
                rows.push(row(Mark::Broken, theme.red, text).children(update));
            }
        } else if let Some(says) = snapshot.link.says() {
            let again = button(
                "again",
                if snapshot.link == Link::NotRunning && machines::is_here(cx) {
                    say!("Start it")
                } else {
                    say!("Try now")
                },
            )
            .height(px(28.))
            .on_click(|_, window, cx| connect_again(window, cx));
            let text = if snapshot.projects.is_empty() {
                says
            } else {
                say!("{says} What you see can be old.", says)
            };
            rows.push(row(Mark::Broken, theme.red, text).child(again));
        }
        let Some(project) = self
            .project(snapshot)
            .filter(|_| *self.scope() != Scope::All)
        else {
            return rows;
        };
        if let Some(refused) = &project.refused {
            rows.push(row(Mark::Broken, theme.red, refused.clone()));
        }
        if let Some(stop) = project.stop() {
            let key = project.key.clone();
            let text = project::stopped(&project.label, stop, Nook::read(cx).now());
            let start = button("start", say!("Start"))
                .height(px(28.))
                .on_click(cx.listener(move |_, _, window, cx| {
                    project::start(key.clone(), window, cx);
                }));
            rows.push(row(Mark::Asks, theme.yellow, text).child(start));
        }
        if let Some(base) = project.base()
            && let Some(text) = behind(base, Nook::read(cx).now().at)
        {
            let key = project.key.clone();
            let update = base.can_update().then(|| {
                button("update-base", one_line(&base.update()))
                    .height(px(28.))
                    .on_click(move |_, window, cx| project::update_base(&key, window, cx))
            });
            rows.push(row(Mark::Open, theme.muted, one_line(&text)).children(update));
        }
        if let Some(text) = issues::waiting(project) {
            let key = project.key.clone();
            let look = button("waiting-issues", say!("Look"))
                .height(px(28.))
                .on_click(move |_, window, cx| issues::open(key.clone(), window, cx));
            rows.push(row(Mark::Asks, theme.yellow, text).child(look));
        }
        rows
    }
}

/// This app and the daemon do not understand each other.
struct Misfit {
    says: String,
    /// `None` if there is nothing to do but to wait.
    button: Option<Button>,
}

impl Misfit {
    /// Also `None` in a build for developers, which cannot do anything about it.
    fn of(link: &Link, cx: &App) -> Option<Self> {
        let Link::OtherVersion { older, .. } = link else {
            return None;
        };
        if !machines::is_here(cx) {
            // An update here changes nothing there.
            return None;
        }
        let updates = Updates::of(cx).read(cx);
        let (says, label) = { updates.can_update() }.then(|| misfit(*older, updates.waits()))?;
        let button = label.map(|label| {
            button("update-to-fit", label).on_click(|_, window, cx| new_version::update(window, cx))
        });
        Some(Self { says, button })
    }
}

/// What it says, and what its button does. The daemon `waits` for its tasks before it is this
/// version.
fn misfit(older: Older, waits: Option<Version>) -> (String, Option<&'static str>) {
    match (older, waits) {
        (Older::App, _) => (
            say!("This app is older than nook on this computer, so they do not understand each other.")
                .to_owned(),
            Some(say!("Update this app")),
        ),
        (Older::Nook, None) => (
            say!("nook on this computer is older than this app, so they do not understand each other.")
                .to_owned(),
            Some(say!("Update nook", as "on a button")),
        ),
        (Older::Nook, Some(version)) => (
            say!(
                "The daemon is still the version before, because a task or a lead is active. It changes to nook {version} when nothing is active anymore.",
                version
            ),
            None,
        ),
    }
}

fn connect_again(_: &mut Window, cx: &mut gpui::App) {
    Nook::read(cx).machine().connect_again();
}

fn nothing(says: &'static str, cx: &Context<Shell>) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(16.))
        .child(words(says, 19.5, theme.dim))
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::fake::{Fake, window};
    use crate::updates::tests::Here;

    #[test]
    fn closed_tasks_go_into_the_menu_before_the_search_gets_narrower() {
        let closed = 100.;
        let all = FIND_WIDTH + closed + GAP;
        // It stays where it is although it changes the room itself.
        for (room, is_there, has_room) in [
            (all, false, true),
            (FIND_WIDTH, true, true),
            (all - 1., false, false),
            (FIND_WIDTH - 1., true, false),
        ] {
            assert_eq!(
                has_room_for_closed(px(room), px(closed), is_there),
                has_room,
                "{room}"
            );
        }
    }

    #[test]
    fn the_search_gets_narrower_and_then_it_is_an_icon_until_it_is_used() {
        let width = |room, is_used| find_width(px(room), is_used).map(f32::from);
        assert_eq!(width(600., false), Some(220.));
        assert_eq!(width(180., false), Some(180.));
        assert_eq!(width(149., false), None);
        assert_eq!(width(149., true), Some(150.));
    }

    #[test]
    fn an_app_and_a_daemon_that_do_not_fit_say_which_is_older_and_what_helps() {
        let version = "99.0.0".parse().ok();
        for (older, waits, begins, button) in [
            (
                Older::App,
                None,
                "This app is older",
                Some("Update this app"),
            ),
            (
                Older::App,
                version,
                "This app is older",
                Some("Update this app"),
            ),
            (
                Older::Nook,
                None,
                "nook on this computer is older",
                Some("Update nook"),
            ),
            (Older::Nook, version, "The daemon is still", None),
        ] {
            let (says, label) = misfit(older, waits);
            assert!(says.starts_with(begins), "{says}");
            assert_eq!(label, button);
        }
    }
    #[gpui::test]
    fn only_an_app_that_can_be_updated_offers_it(cx: &mut TestAppContext) {
        let (_shell, _files, cx) = window(&Fake::new(), cx);
        let has_button = |link: &Link, cx: &mut VisualTestContext| {
            cx.update(|_, cx| Misfit::of(link, cx).map(|it| it.button.is_some()))
        };
        let misfits = Link::OtherVersion {
            older: Older::App,
            says: "Another version".to_owned(),
        };
        assert_eq!(has_button(&misfits, cx), None);
        let _here = Here::start(cx);
        assert_eq!(has_button(&misfits, cx), Some(true));
        assert_eq!(has_button(&Link::Online, cx), None);
    }
}
