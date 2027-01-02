//! Everything that is known of a task: a list at the left, and what was chosen of it at the right.

use gpui::{App, Context, Div, SharedString, Stateful, Window, div, prelude::*, px};
use nook_app_model::card::{Tone, stages, standing};
use nook_app_model::details::{Item, Look, Section};
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::status::Status;
use nook_words::say;

use super::TaskWindow;
use super::evidence::{About, Next, Why};
use super::review::is_path;
use crate::nook::Nook;
use crate::screens::card;
use crate::ui::mark::{dot, sign};
use crate::ui::scrollbar::scrollbar;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

/// The stages with what comes next, and under them the status.
pub fn where_it_stands(task: &Task, status: Status, cx: &App) -> [Div; 2] {
    let theme = cx.theme();
    let color = theme.of_tone(status.tone);
    let pull_request = task.pull_request.as_ref().map(|open| open.number);
    let track = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(18.))
        .pt(px(4.))
        .child(card::stages(&stages(task), pull_request, 13., cx))
        .child(line(status.next, 14., theme.muted));
    let status = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .pt(px(12.))
        .pb(px(16.))
        .child(sign(status.mark, color, px(13.)))
        .child(strong(status.name, 14.5, color).flex_none())
        .child(line(status.more, 14.5, theme.body));
    [track, status]
}

impl TaskWindow {
    pub(super) fn everything(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let stands = self.task(cx).map(|task| {
            let read = self
                .read
                .as_ref()
                .map(|read| (&*read.details, &read.review));
            let left = read.map_or(0, |(_, review)| review.left(task));
            let now = Nook::read(cx).now();
            where_it_stands(task, Status::of(task, read, left, now), cx)
        });
        self.surround(true, cx);
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        let list = div()
            .relative()
            .flex()
            .flex_none()
            .w(px(380.))
            .rounded(px(10.))
            .overflow_hidden()
            .bg(ground)
            .child(
                div()
                    .id("items")
                    .track_scroll(&self.list)
                    .overflow_y_scroll()
                    .size_full()
                    .px(px(8.))
                    .py(px(10.))
                    .children(self.things_to_look_at(cx))
                    .children(self.sections(cx)),
            )
            .child(scrollbar(
                "items-scrollbar",
                &self.list,
                std::rc::Rc::from([]),
            ));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(24.))
            .children(stands.into_iter().flatten())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(18.))
                    .child(list)
                    .child(div().flex_1().min_w_0().child(self.viewer.clone())),
            )
            .child(self.acts_with_captions(cx))
    }

    /// Says over the evidence what it is for, and below it what comes next, if `has_next`.
    pub(super) fn surround(&self, has_next: bool, cx: &mut Context<Self>) {
        let is_bad = { self.task(cx) }.is_some_and(|task| standing(task).1 == Tone::Stopped);
        let thing = self.thing.and_then(|at| self.things().get(at));
        let about = thing.map(|thing| {
            let whys = thing.whys.iter().map(|why| Why {
                title: why.title.clone(),
                says: self.says(why, cx),
                line: why.line.filter(|_| thing.has_lines()),
                evidence: why.evidence,
            });
            About {
                whys: whys.collect(),
                name: thing.about.clone(),
                is_bad,
            }
        });
        let next = { self.next_unseen(cx) }.filter(|at| has_next && Some(*at) != self.thing);
        let next = next.and_then(|at| {
            let thing = self.things().get(at)?;
            let (title, about) = (thing.title(), thing.about.clone());
            Some(Next {
                thing: at,
                title,
                about,
            })
        });
        self.viewer
            .update(cx, |viewer, _| viewer.surround(about, next));
    }

    fn things_to_look_at(&self, cx: &mut Context<Self>) -> Option<Div> {
        let theme = cx.theme().clone();
        let review = &self.read.as_ref()?.review;
        if review.things.is_empty() {
            return None;
        }
        let seen = review.seen(self.task(cx)?);
        let is_stop = { self.task(cx) }.is_some_and(|task| standing(task).1 == Tone::Stopped);
        let count = seen.iter().filter(|seen| **seen).count();
        let meter = seen.iter().map(|is_seen| {
            let color = if *is_seen {
                theme.yellow_line
            } else {
                theme.line
            };
            div().w(px(14.)).h(px(5.)).rounded(px(2.5)).bg(color)
        });
        let meter = div()
            .flex()
            .items_center()
            .gap(px(3.))
            .children(meter.collect::<Vec<_>>());
        let rows = review
            .things
            .iter()
            .zip(&seen)
            .enumerate()
            .map(|(at, (thing, is_seen))| {
                let is_shown = self.thing == Some(at);
                let about = thing.about.clone().map(|about| {
                    if is_path(&about) {
                        mono(about, 11.5, theme.muted).truncate()
                    } else {
                        line(about, 12.5, theme.muted)
                    }
                });
                let color = if *is_seen && !is_shown {
                    theme.line
                } else {
                    theme.yellow_line
                };
                // What it is about says more.
                let says = thing.whys.first().filter(|_| thing.about.is_none());
                let says = says.and_then(|why| self.says(why, cx));
                let name = if is_stop { theme.red } else { theme.ink };
                row(("thing", at), is_shown, cx)
                    .items_start()
                    .py(px(6.))
                    .child(div().pt(px(6.)).child(dot(color, *is_seen || is_shown)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .min_w_0()
                                    .child(
                                        strong(thing.title(), 13., name)
                                            .flex_none()
                                            .max_w_full()
                                            .truncate(),
                                    )
                                    .children(says.map(|says| line(says, 13., theme.body))),
                            )
                            .children(about),
                    )
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.show_thing(at, window, cx)),
                    )
            });
        let rows: Vec<_> = rows.collect();
        let heading = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .h(px(30.))
            .child(strong(say!("Look at"), 13., theme.yellow).flex_none())
            .child(meter)
            .child(words(
                say!("{seen} of {total}", seen = count, total = seen.len()),
                12.5,
                theme.muted,
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .pb(px(10.))
                .child(heading)
                .children(rows),
        )
    }

    fn sections(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = cx.theme().clone();
        let Some(read) = &self.read else {
            return Vec::new();
        };
        let (seldom, often): (Vec<&Section>, Vec<&Section>) =
            read.sections.iter().partition(|section| section.is_seldom);
        let mut all: Vec<Div> = Vec::new();
        let mut at = 0;
        let mut draw = |section: &Section, cx: &mut Context<Self>| {
            let items = section.items.iter().map(|item| {
                at += 1;
                self.item(at, item, cx)
            });
            let items: Vec<_> = items.collect();
            let heading = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .h(px(30.))
                .child(strong(section.title.clone(), 13., theme.ink).flex_none())
                .children(section.sub.clone().map(|sub| line(sub, 12.5, theme.muted)));
            div()
                .flex()
                .flex_col()
                .pb(px(10.))
                .child(heading)
                .children(items)
        };
        for section in often {
            all.push(draw(section, cx));
        }
        if self.shows_seldom {
            for section in seldom {
                all.push(draw(section, cx));
            }
        } else if !seldom.is_empty() {
            let names = seldom.iter().map(|section| section.title.to_lowercase());
            let names = nook_app_model::clean::sentence(&nook_words::list(names));
            let more = row("seldom", false, cx)
                .child(medium(say!("More"), 13., theme.ink).flex_none())
                .child(line(names, 12.5, theme.muted))
                .on_click(cx.listener(|view, _, _, cx| {
                    view.shows_seldom = true;
                    cx.notify();
                }));
            all.push(div().child(more));
        }
        all
    }

    fn item(&self, at: usize, item: &Item, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let is_shown = self.look.as_ref() == Some(&item.look);
        let name = if let Look::File { path, is_new, .. } = &item.look {
            let path = nook_app_model::clean::one_line(path);
            let cut = path.rfind('/').map_or(0, |at| at + 1);
            let (dir, file) = path.split_at(cut);
            let letter = if *is_new {
                ("A", theme.green)
            } else {
                ("M", theme.blue)
            };
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.))
                .child(mono(letter.0, 11.5, letter.1).flex_none())
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .child(mono(dir.to_owned(), 12., theme.dim).truncate())
                        .child(mono(file.to_owned(), 12., theme.ink).flex_none()),
                )
        } else {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.))
                // Some of the rest is always there.
                .child(
                    line(item.name.clone(), 13., theme.body)
                        .max_w(gpui::relative(0.78))
                        .flex_none(),
                )
                .children(
                    item.more
                        .clone()
                        .map(|more| line(more, 12.5, theme.muted).flex_1()),
                )
        };
        let counts = match &item.look {
            Look::File {
                added: Some(added),
                removed: Some(removed),
                ..
            } => Some(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(mono(format!("+{added}"), 11.5, theme.green))
                    .child(mono(format!("−{removed}"), 11.5, theme.red)),
            ),
            _ => { item.right.clone() }.map(|right| mono(right, 11.5, theme.muted).flex_none()),
        };
        let look = item.look.clone();
        let settle = item.note.as_ref();
        let settle = settle.map(|it| Self::settle_button(it.number, !it.is_settled, cx));
        row(("item", at), is_shown, cx)
            .aria_label(SharedString::from(item.name.clone()))
            .children(
                item.mark
                    .map(|(mark, tone)| sign(mark, theme.of_tone(tone), px(12.))),
            )
            .child(name)
            .children(counts)
            .children(settle)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.show_look(look.clone(), window, cx);
            }))
    }

    /// The next thing of the list, or in the review the next lines of the evidence.
    pub(super) fn step_item(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_review(cx) {
            return self.scroll(if by < 0 { -3. } else { 3. }, cx);
        }
        let Some(read) = &self.read else {
            return;
        };
        let things = read.review.things.len();
        let sections =
            { read.sections.iter() }.filter(|section| !section.is_seldom || self.shows_seldom);
        let looks: Vec<&Look> = sections
            .flat_map(|it| &it.items)
            .map(|it| &it.look)
            .collect();
        let at = self.thing.or_else(|| {
            let look = self.look.as_ref()?;
            Some(things + looks.iter().position(|it| *it == look)?)
        });
        let last = (things + looks.len()).saturating_sub(1);
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        match to.checked_sub(things).and_then(|at| looks.get(at)) {
            Some(look) => {
                let look = (*look).clone();
                self.show_look(look, window, cx);
            }
            None => self.show_thing(to, window, cx),
        }
    }
}

fn row(id: impl Into<gpui::ElementId>, is_shown: bool, cx: &Context<TaskWindow>) -> Stateful<Div> {
    let theme = cx.theme();
    let (chosen, hovered) = if theme.is_dark {
        (theme.chosen, theme.chosen.opacity(0.5))
    } else {
        (theme.card_hover, theme.card_hover.opacity(0.6))
    };
    div()
        .id(id)
        .role(gpui::Role::Button)
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(28.))
        .px(px(10.))
        .rounded(px(8.))
        .cursor_pointer()
        .when(is_shown, |it| it.bg(chosen))
        .when(!is_shown, |it| it.hover(move |style| style.bg(hovered)))
}
