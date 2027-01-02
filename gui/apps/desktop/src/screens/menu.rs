//! The lists that open beside a button or the pointer.

use gpui::{
    Action, Anchor, App, AppContext as _, Context, FocusHandle, Focusable, Pixels, Point, Render,
    SharedString, Window, anchored, div, prelude::*, px,
};
use nook_app_model::TaskKey;
use nook_app_model::action::possible;
use nook_app_model::clean::one_line;
use nook_app_model::nook_client::update::Version;
use nook_words::{Language, say};

use crate::appearance::Appearance;
use crate::nook::Nook;
use crate::shell::{self, close, warn};
use crate::ui::sheet::lift;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, words};
use crate::{keys, language, menu_bar};

type Does = Box<dyn Fn(&mut Window, &mut App)>;

pub struct Item {
    name: SharedString,
    about: SharedString,
    does: Does,
}

impl Item {
    #[must_use]
    pub fn new(
        name: impl Into<SharedString>,
        about: impl Into<SharedString>,
        does: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            does: Box::new(does),
        }
    }

    /// The same as its key does on the board.
    fn action(name: &'static str, about: impl Into<SharedString>, action: impl Action) -> Self {
        Self::new(name, about, move |window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        })
    }
}

pub struct Menu {
    title: Option<SharedString>,
    items: Vec<Item>,
    at: Option<usize>,
    place: Point<Pixels>,
    /// Which one is at the place.
    corner: Anchor,
    focus: FocusHandle,
}

impl Menu {
    /// What the button `More` lists, over the button. It `has_closed` tasks if they have no room on
    /// the board.
    #[must_use]
    pub fn new(
        chosen: Option<TaskKey>,
        has_closed: bool,
        button: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let everything = move |window: &mut Window, cx: &mut App| {
            let all = cx.new(|cx| Self::everything(chosen.as_ref(), button, cx));
            shell::open_menu(all, window, cx);
        };
        let stays = if menu_bar::keeps(cx) {
            say!("On: it stays there without a window")
        } else {
            say!("Off: it ends with its window")
        };
        let mut items = vec![
            Item::action(
                say!("Devices"),
                say!("Pair a phone or another computer"),
                keys::ShowDevices,
            ),
            Item::action(
                say!("Issues"),
                say!("The open ones on GitHub"),
                keys::ShowIssues,
            ),
            Item::action(
                say!("Usage"),
                say!("How much of your plans is used"),
                keys::ShowUsage,
            ),
            Item::new(
                say!("Appearance"),
                Appearance::chosen(cx).name(),
                move |window, cx| {
                    let chosen = Appearance::chosen(cx);
                    let (title, all) = (say!("Appearance"), Appearance::ALL);
                    let (name, choose) = (Appearance::name, Appearance::choose);
                    let all =
                        cx.new(|cx| Self::choices(title, all, chosen, name, choose, button, cx));
                    shell::open_menu(all, window, cx);
                },
            ),
            Item::new(say!("Keep nook in the menu bar"), stays, |window, cx| {
                if let Err(error) = menu_bar::keep(!menu_bar::keeps(cx), cx) {
                    warn(
                        say!("The next time it is as before: {error}.", error),
                        window,
                        cx,
                    );
                }
            }),
            Item::new(
                say!("Language"),
                language_name(language::chosen(cx)),
                move |window, cx| {
                    let chosen = language::chosen(cx);
                    let all = std::iter::once(None).chain(Language::ALL.map(Some));
                    let (name, choose) = (language_name, language::choose);
                    let title = say!("Language");
                    let all =
                        cx.new(|cx| Self::choices(title, all, chosen, name, choose, button, cx));
                    shell::open_menu(all, window, cx);
                },
            ),
            Item::new(
                say!("Everything you can do"),
                say!("Every action of this screen"),
                everything,
            ),
            Item::action(say!("Help"), say!("Words, marks, and keys"), keys::ShowHelp),
            Item::action(
                say!("Look for a new version"),
                say!("This is nook {own}", own = Version::own()),
                keys::LookForVersion,
            ),
        ];
        if has_closed {
            let about = say!("Merged, cleaned, or dropped");
            items.insert(
                0,
                Item::action(say!("Closed tasks"), about, keys::ShowClosed),
            );
        }
        Self {
            title: None,
            items,
            at: None,
            place: button,
            corner: Anchor::BottomLeft,
            focus: cx.focus_handle(),
        }
    }

    #[must_use]
    pub fn at(
        place: Point<Pixels>,
        title: impl Into<SharedString>,
        items: Vec<Item>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = Some(title.into());
        let corner = Anchor::TopLeft;
        Self {
            title,
            items,
            at: None,
            place,
            corner,
            focus: cx.focus_handle(),
        }
    }

    /// One of `all`, of which the chosen one stands out.
    fn choices<T: Copy + PartialEq + 'static>(
        title: &'static str,
        all: impl IntoIterator<Item = T>,
        chosen: T,
        name: fn(T) -> &'static str,
        choose: fn(T, &mut App) -> std::io::Result<()>,
        place: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Self {
        let all: Vec<T> = all.into_iter().collect();
        let item = |one: T| {
            Item::new(name(one), "", move |window, cx| {
                if let Err(error) = choose(one, cx) {
                    let says = say!("This is forgotten when the app closes: {error}.", error);
                    warn(says, window, cx);
                }
            })
        };
        Self {
            title: Some(title.into()),
            items: all.iter().copied().map(item).collect(),
            at: all.iter().position(|one| *one == chosen),
            place,
            corner: Anchor::BottomLeft,
            focus: cx.focus_handle(),
        }
    }

    fn everything(chosen: Option<&TaskKey>, place: Point<Pixels>, cx: &mut Context<Self>) -> Self {
        let snapshot = Nook::read(cx).snapshot().clone();
        let task = chosen.and_then(|key| snapshot.task(key));
        let mut items = Vec::new();
        for step in task.map_or_else(Vec::new, possible) {
            let Some((key, by)) = chosen.cloned().zip(step.by) else {
                continue;
            };
            items.push(Item::new(step.name, step.does, move |window, cx| {
                super::decide::start(&key, by, None, window, cx);
            }));
        }
        if task.is_some() {
            items.push(Item::action(say!("Open the task"), "", keys::OpenTask));
        }
        items.extend([
            Item::action(say!("New task"), "", keys::NewTask),
            Item::action(say!("Next that needs you"), "", keys::NextWaiting),
            Item::action(say!("Closed tasks"), "", keys::ShowClosed),
        ]);
        let title = task.map(|task| one_line(&task.title()).into());
        let corner = Anchor::BottomLeft;
        Self {
            title,
            items,
            at: None,
            place,
            corner,
            focus: cx.focus_handle(),
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.items.len().saturating_sub(1);
        self.at = Some(match self.at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        });
        cx.notify();
    }

    /// Closes first, so that what it does finds the keys where they were.
    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if at >= self.items.len() {
            return;
        }
        let item = self.items.swap_remove(at);
        close(window, cx);
        shell::with(window, cx, move |_, window, cx| {
            window.defer(cx, move |window, cx| (item.does)(window, cx));
        });
    }
}

/// Each by its own name, so that a person finds theirs in any.
fn language_name(language: Option<Language>) -> &'static str {
    language.map_or_else(|| say!("As the system"), Language::name)
}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows = self.items.iter().enumerate().map(|(at, item)| {
            let hovered = theme.card_hover;
            div()
                .id(("item", at))
                .role(gpui::Role::MenuItem)
                .aria_label(item.name.clone())
                .flex()
                .flex_col()
                .flex_none()
                .px(px(12.))
                .py(px(7.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(self.at == Some(at), |it| it.bg(hovered))
                .hover(move |style| style.bg(hovered))
                .child(medium(item.name.clone(), 14., theme.ink))
                .children(
                    (!item.about.is_empty()).then(|| words(item.about.clone(), 12.5, theme.muted)),
                )
                .on_click(cx.listener(move |menu, _, window, cx| menu.choose(at, window, cx)))
        });
        let list = div()
            .id("menu")
            .key_context("List")
            .track_focus(&self.focus)
            .occlude()
            .flex()
            .flex_col()
            .w(px(250.))
            .max_h(window.viewport_size().height - px(40.))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(12.))
            .bg(if theme.is_dark {
                theme.chosen
            } else {
                theme.panel
            })
            .shadow(lift(theme.is_dark))
            .on_action(cx.listener(|menu, _: &keys::Up, _, cx| menu.step(-1, cx)))
            .on_action(cx.listener(|menu, _: &keys::Down, _, cx| menu.step(1, cx)))
            .on_action(cx.listener(|menu, _: &keys::Confirm, window, cx| {
                if let Some(at) = menu.at {
                    menu.choose(at, window, cx);
                }
            }))
            .children(self.title.clone().map(|title| {
                line(title, 12.5, theme.muted)
                    .flex_none()
                    .px(px(12.))
                    .pt(px(7.))
                    .pb(px(3.))
            }))
            .children(rows.collect::<Vec<_>>());
        anchored()
            .position(self.place)
            .anchor(self.corner)
            .snap_to_window()
            .child(list)
    }
}
