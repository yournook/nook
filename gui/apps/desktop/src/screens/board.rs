//! The four columns of a project or a group, and what needs the person everywhere.

use std::rc::Rc;

use gpui::{
    Context, Div, FontWeight, IntoElement, SharedString, Stateful, Window, div, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use nook_app_model::card::{Card, Mark};
use nook_app_model::nook_protocol::board::{Board, Group};
use nook_app_model::{Link, Scope, Snapshot, Spot};

use super::card::CardFace;
use super::{issues, new_task, project, talk};
use crate::nook::{Nook, ask, said};
use crate::shell::{self, Shell, name_of};
use crate::ui::button::button;
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::scrollbar::scrollbar;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

/// How wide the columns are beside each other.
const WIDTHS: [f32; 4] = [20., 26., 32., 22.];
/// An empty queue folds to its heading, and most of its width goes to what needs the person.
const WIDTHS_WITHOUT_QUEUE: [f32; 4] = [0., 29., 45., 26.];
/// The stages of a card have room, and in a column without cards the heading.
const NARROWEST: f32 = 200.;
const NARROWEST_WITHOUT_CARDS: f32 = 150.;

impl Shell {
    pub(crate) fn head(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let snapshot = Nook::read(cx).snapshot().clone();
        let about = match self.scope() {
            Scope::All | Scope::Project(_) => None,
            Scope::Group(id) => { snapshot.groups.iter().find(|group| group.id == *id) }
                .map(|group| format!("group of {}", group.projects.len())),
        };
        let needs_you = (*self.scope() == Scope::All).then(|| snapshot.needs_you());
        let lead = self.leads(&snapshot).map(|of| {
            button(
                "lead",
                format!("Lead of {}", name_of(self.scope(), &snapshot)),
            )
            .height(px(30.))
            .quiet()
            .on_click(move |_, window, cx| talk::open_lead(of.clone(), window, cx))
        });
        let new = self.project(&snapshot).map(|project| {
            let key = project.key.clone();
            button("new", "New task")
                .height(px(30.))
                .on_click(move |_, window, cx| new_task::open(key.clone(), window, cx))
        });
        div()
            .id("head")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(44.))
            .pl(px(34.))
            .pr(px(12.))
            .child(strong(name_of(self.scope(), &snapshot), 18., theme.ink).truncate())
            .children(needs_you.filter(|count| *count > 0).map(|count| {
                mono(count.to_string(), 13., theme.yellow).font(fonts::mono(FontWeight::BOLD))
            }))
            .children(about.map(|about| words(about, 12.5, theme.muted).flex_none()))
            .child(div().flex_1())
            .children(self.find.clone().map(|field| {
                div()
                    .w(px(240.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .bg(theme.card)
                    .child(field)
            }))
            .children(lead.map(|lead| div().px(px(8.)).child(lead)))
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
                nothing("Nothing needs you.", cx).into_any_element()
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
                "No open tasks."
            } else {
                "No tasks yet."
            };
            let key = self.project(&snapshot).map(|project| project.key.clone());
            nothing(says, cx)
                .children(key.map(|key| {
                    button("first", "New task")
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
            .children(self.notices(&snapshot, cx))
            .child(content)
    }

    /// Before the first project.
    fn without_projects(snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        match snapshot.link {
            Link::Online => nothing("No projects yet.", cx).child(
                button("add-first", "Add a project")
                    .main(true)
                    .on_click(|_, window, cx| project::add(window, cx)),
            ),
            Link::Connecting => nothing("", cx),
            _ => nothing("No connection to nook.", cx),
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
                    .children(slots.map(|slots| mono(format!("of {slots}"), 12.5, theme.muted))),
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
        let searched = self
            .find
            .as_ref()
            .map(|field| field.read(cx).text().to_lowercase());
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
                let name: SharedString =
                    format!("Task {}: {}. {}", card.task, card.title, card.reason).into();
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
                            shell.choose(key.clone(), cx);
                            super::task::open(key.clone(), window, cx);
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
        if let Some(says) = snapshot.link.says() {
            let again = button(
                "again",
                if snapshot.link == Link::NotRunning {
                    "Start it"
                } else {
                    "Try now"
                },
            )
            .height(px(28.))
            .on_click(|_, window, cx| connect_again(window, cx));
            let text = if snapshot.projects.is_empty() {
                says
            } else {
                format!("{says} What you see can be old.")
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
            let start = button("start", "Start")
                .height(px(28.))
                .on_click(cx.listener(move |_, _, window, cx| {
                    let key = key.clone();
                    ask(
                        move |machine| machine.start_project(&key),
                        |_, answer, window, cx| {
                            if let Err(failure) = answer {
                                shell::warn(said(&failure), window, cx);
                            }
                        },
                        window,
                        cx,
                    );
                }));
            rows.push(row(Mark::Asks, theme.yellow, text).child(start));
        }
        if let Some(text) = issues::waiting(project) {
            let key = project.key.clone();
            let look = button("waiting-issues", "Look")
                .height(px(28.))
                .on_click(move |_, window, cx| issues::open(key.clone(), window, cx));
            rows.push(row(Mark::Asks, theme.yellow, text).child(look));
        }
        rows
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
