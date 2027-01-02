//! The window in which a person changes the settings and the keys. What it has, and what a change
//! makes of the file, is said by [`nook_client::ui_settings`], as for the terminal UI.
//!
//! [`nook_client::ui_settings`]: nook_app_model::nook_client::ui_settings

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    KeyUpEvent, Keystroke, Pixels, Point, Render, ScrollHandle, Stateful, Subscription, Window,
    div, prelude::*, px,
};
use nook_app_model::nook_client::ui_settings::{
    Change, Differs, Interface, Key, KeyName, Look, Part, Pressed, Row, Sequence, Setting,
    Settings, Switch, Value, What, keys_of_the_app,
};
use nook_words::{say, sentence};

use super::menu::{Item as Entry, Menu};
use super::sending::Drawn;
use crate::keys;
use crate::settings::{self, Chosen};
use crate::shell::{self, Shell, close};
use crate::ui::button::button;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{cross, sheet, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::knob;
use crate::ui::words::{line, mono, strong, told, words};

const WIDTH: f32 = 720.;
const HEIGHT: f32 = 620.;
const PARTS: f32 = 168.;
/// How far a page goes.
const PAGE: isize = 10;
/// How high one line is of what a change would do.
const DIFFERS: f32 = 30.;

pub fn open(window: &mut Window, cx: &mut App) {
    settings::forget_problem(cx);
    settings::read_switches(cx);
    shell::with(window, cx, |shell, window, cx| {
        if shell.front::<SettingsWindow>().is_none() {
            let view = cx.new(|cx| SettingsWindow::new(window, cx));
            shell::open(view, window, cx);
        }
    });
}

pub(crate) struct SettingsWindow {
    focus: FocusHandle,
    settings: Settings,
    part: Part,
    at: usize,
    find: Entity<Field>,
    over: Option<Over>,
    /// The last key that was not for an action.
    pressed: String,
    /// It has chosen something and is still down, so it is not a key for an action.
    holds: Option<String>,
    scroll: ScrollHandle,
    /// That of what a change would do.
    shown: ScrollHandle,
    _subscriptions: [Subscription; 4],
}

/// What goes on before something is changed.
enum Over {
    /// The next key is for this action.
    Press {
        name: KeyName,
        /// Beside the keys that it has.
        also: bool,
        first: Option<Key>,
        /// Why the last one cannot be.
        refused: Option<String>,
    },
    Taken {
        name: KeyName,
        says: String,
        change: Change,
        drawn: Drawn,
    },
    /// What a change of many things would do.
    Shows {
        change: Change,
        differs: Vec<Differs>,
        drawn: Drawn,
    },
}

impl Over {
    /// Its row in the list.
    fn name(&self) -> Option<KeyName> {
        match self {
            Self::Press { name, .. } | Self::Taken { name, .. } => Some(*name),
            Self::Shows { .. } => None,
        }
    }
}

#[derive(Clone)]
enum Item {
    Row(Row),
    Switch(Switch),
    TakeOver,
    AllKeysToDefault,
}

/// Each is one child of what scrolls.
enum Line {
    Heading(String),
    /// With its place among the items.
    Item(usize, Item),
    /// A key that nobody can change.
    Fixed(String, &'static str),
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| Field::new(|| say!("Find an action or a key"), cx));
        let view = cx.weak_entity();
        let typed = find.focus_handle(cx);
        let subscriptions = [
            cx.observe_global::<Chosen>(Self::take),
            cx.subscribe_in(&find, window, |view, _, event, window, cx| {
                match event {
                    FieldEvent::Changed => {
                        // Its row may be gone.
                        view.over = None;
                        view.choose(0, cx);
                    }
                    FieldEvent::Submitted => window.focus(&view.focus, cx),
                }
                cx.notify();
            }),
            cx.on_focus(&typed, window, |view, _, cx| view.give_up(cx)),
            // Before it does anything else.
            cx.intercept_keystrokes(move |event, window, cx| {
                let is_in_front = Shell::current(cx)
                    .and_then(|shell| shell.read(cx).front::<Self>())
                    .is_some_and(|front| front.entity_id() == view.entity_id());
                if is_in_front {
                    let took = view.update(cx, |view, cx| {
                        view.key_pressed(&event.keystroke, window, cx)
                    });
                    if took.unwrap_or(false) {
                        cx.stop_propagation();
                    }
                }
            }),
        ];
        Self {
            focus: cx.focus_handle(),
            settings: Settings::new(settings::look(cx), settings::in_use(cx)),
            part: Part::General,
            at: 0,
            find,
            over: None,
            pressed: String::new(),
            holds: None,
            scroll: ScrollHandle::new(),
            shown: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The file has changed, here or elsewhere.
    fn take(&mut self, cx: &mut Context<Self>) {
        let what = |item: Option<&Item>| match item {
            Some(Item::Row(row)) => Some(row.what),
            _ => None,
        };
        let now = Settings::new(settings::look(cx), settings::in_use(cx));
        if now != self.settings {
            // The row stays the chosen one, also if there are more or fewer before it.
            let chosen = what(self.items(cx).get(self.at));
            self.settings = now;
            let items = self.items(cx);
            let at = chosen.and_then(|_| items.iter().position(|it| what(Some(it)) == chosen));
            self.at = at.unwrap_or(self.at).min(items.len().saturating_sub(1));
            // Nobody agrees to something else than what is on the screen.
            if let Some(Over::Shows { change, .. }) =
                self.over.take_if(|it| matches!(it, Over::Shows { .. }))
            {
                self.show_before(change, cx);
            }
        }
        cx.notify();
    }

    fn items(&self, cx: &App) -> Vec<Item> {
        let wanted = self.find.read(cx).text().trim();
        let is_searched = self.part == Part::Keys && !wanted.is_empty();
        let rows = if is_searched {
            self.settings.find(wanted)
        } else {
            self.settings.rows(self.part)
        };
        let last = match self.part {
            Part::General => {
                let switches = Switch::ALL.map(Item::Switch).into_iter();
                switches.chain([Item::TakeOver]).collect()
            }
            Part::Keys if !is_searched => vec![Item::AllKeysToDefault],
            _ => Vec::new(),
        };
        rows.into_iter().map(Item::Row).chain(last).collect()
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut window = None;
        for (at, item) in self.items(cx).into_iter().enumerate() {
            if let Item::Row(row) = &item
                && let What::Keys(name) = row.what
                && window.replace(name.window) != Some(name.window)
            {
                lines.push(Line::Heading(name.window.heading()));
            }
            if matches!(item, Item::AllKeysToDefault) {
                let heading = say!("Only in the app, where they stay as they are");
                lines.push(Line::Heading(heading.to_owned()));
                let fixed = fixed().into_iter();
                lines.extend(fixed.map(|(keys, does)| Line::Fixed(keys, does)));
            }
            lines.push(Line::Item(at, item));
        }
        lines
    }

    fn show(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        (self.part, self.at, self.over) = (part, 0, None);
        self.find.update(cx, |find, cx| find.set_text("", cx));
        self.scroll.set_offset(Point::default());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn step_part(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let (count, at) = (Part::ALL.len().cast_signed(), self.part as isize);
        let next = (at + by).rem_euclid(count).cast_unsigned();
        self.show(Part::ALL[next], window, cx);
    }

    fn choose(&mut self, at: usize, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let last = self.items(cx).len().saturating_sub(1);
        self.at = at.min(last);
        let is_chosen = |line: &Line| matches!(line, Line::Item(it, _) if *it == self.at);
        if let Some(line) = lines.iter().position(is_chosen) {
            // The heading above the first one comes into view with it.
            self.scroll
                .scroll_to_item(if self.at == 0 { 0 } else { line });
        }
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        match &self.over {
            None => self.choose(self.at.saturating_add_signed(by), cx),
            Some(Over::Shows { .. }) => {
                let (mut to, most) = (self.shown.offset(), self.shown.max_offset().y);
                // Far more than there is, for the first and the last one.
                let by = i16::try_from(by).unwrap_or(if by < 0 { i16::MIN } else { i16::MAX });
                to.y = (to.y - px(DIFFERS) * f32::from(by)).clamp(-most, px(0.));
                self.shown.set_offset(to);
                cx.notify();
            }
            Some(Over::Press { .. } | Over::Taken { .. }) => {}
        }
    }

    /// Where the list of choices opens if no pointer has asked for it.
    fn place_of_chosen(&self, cx: &App) -> Point<Pixels> {
        let lines = self.lines(cx);
        let is_chosen = |line: &Line| matches!(line, Line::Item(it, _) if *it == self.at);
        let line = lines.iter().position(is_chosen);
        let bounds = line.and_then(|line| self.scroll.bounds_for_item(line));
        bounds.map_or_else(Point::default, |bounds| {
            gpui::point(bounds.right() - px(260.), bounds.bottom()) + self.scroll.offset()
        })
    }

    /// What enter does with the chosen one, and a click with the one under it.
    fn go_on(
        &mut self,
        at: usize,
        place: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.over = None;
        settings::forget_problem(cx);
        // A click leaves the field too.
        window.focus(&self.focus, cx);
        self.choose(at, cx);
        // Nothing may be found.
        let Some(item) = self.items(cx).into_iter().nth(self.at) else {
            return;
        };
        match item {
            Item::Switch(switch) => {
                // If it cannot be read, nobody knows what the other one is.
                if let Some(Ok(now)) = settings::switch(switch, cx) {
                    settings::turn(switch, !now.is_on, cx);
                }
            }
            Item::TakeOver => self.show_before(Change::TakeOver, cx),
            Item::AllKeysToDefault => self.show_before(Change::AllKeysToDefault, cx),
            Item::Row(row) => match row.what {
                What::Keys(name) => self.wait_for_a_key(name, false),
                What::Setting(setting) => {
                    if let Some(change) = self.settings.turned(setting) {
                        settings::change(change, cx);
                    } else {
                        let place = place.unwrap_or_else(|| self.place_of_chosen(cx));
                        self.open_choices(setting, row.name, place, window, cx);
                    }
                }
            },
        }
        cx.notify();
    }

    fn open_choices(
        &self,
        setting: Setting,
        title: String,
        place: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = self.settings.in_use().value(setting);
        let all = setting.choices();
        let at = all.iter().position(|it| *it == now);
        let entries = all.into_iter().map(|value: Value| {
            Entry::new(value.shown(), "", move |_, cx| {
                if value != now {
                    settings::change(Change::Set(setting, value), cx);
                }
            })
        });
        let entries = entries.collect();
        let menu = cx.new(|cx| Menu::at(place, title, entries, cx).with_chosen(at));
        shell::open_menu(menu, window, cx);
    }

    fn open_more(&self, row: &Row, place: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let mut entries = Vec::new();
        let view = self.focus.clone();
        if let What::Keys(name) = row.what {
            let begin = move |also: bool| {
                move |window: &mut Window, cx: &mut App| {
                    with_front(window, cx, move |it, cx| {
                        it.press_or_default(name, also, cx);
                    });
                }
            };
            entries.push(Entry::new(
                say!("One more key"),
                say!("It does the same"),
                begin(true),
            ));
            if !row.is_default {
                entries.push(Entry::new(say!("Back to the default"), "", begin(false)));
            }
        }
        if let Some(change) = row.for_one_or_both() {
            let (name, about) = if row.is_apart() {
                (Interface::App.use_the_same(), "")
            } else {
                (
                    Interface::App.only_here(),
                    say!("From now on, a change of it holds only here"),
                )
            };
            entries.push(Entry::new(name, about, move |_, cx| {
                settings::change(change.clone(), cx);
            }));
        }
        window.focus(&view, cx);
        let menu = cx.new(|cx| Menu::at(place, row.name.clone(), entries, cx));
        shell::open_menu(menu, window, cx);
    }

    /// `also` waits for one more key.
    fn press_or_default(&mut self, name: KeyName, also: bool, cx: &mut Context<Self>) {
        if also {
            self.wait_for_a_key(name, true);
        } else {
            let pressed = self.settings.to_default(name);
            self.take_pressed(name, pressed, cx);
        }
        cx.notify();
    }

    fn show_before(&mut self, change: Change, cx: &mut Context<Self>) {
        match self.settings.preview(&change) {
            Ok(differs) => {
                self.shown.set_offset(Point::default());
                self.over = Some(Over::Shows {
                    change,
                    differs,
                    drawn: Drawn::default(),
                });
            }
            Err(why) => settings::refuse(&why, cx),
        }
    }

    /// The chosen row, unless something else is asked.
    fn chosen(&self, cx: &App) -> Option<Row> {
        match self.items(cx).into_iter().nth(self.at)? {
            Item::Row(row) if self.over.is_none() => Some(row),
            _ => None,
        }
    }

    fn for_one_or_both(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.chosen(cx).and_then(|row| row.for_one_or_both()) {
            settings::change(change, cx);
        }
    }

    /// For the chosen row, as [`Self::press_or_default`].
    fn press_or_default_here(&mut self, also: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.chosen(cx)
            && let What::Keys(name) = row.what
            && (also || !row.is_default)
        {
            self.holds = Some(self.pressed.clone());
            self.press_or_default(name, also, cx);
        }
    }

    /// The next key is for something else.
    fn give_up(&mut self, cx: &mut Context<Self>) {
        if matches!(self.over, Some(Over::Press { .. } | Over::Taken { .. })) {
            self.over = None;
            cx.notify();
        }
    }

    fn wait_for_a_key(&mut self, name: KeyName, also: bool) {
        self.over = Some(Over::Press {
            name,
            also,
            first: None,
            refused: None,
        });
    }

    fn take_pressed(&mut self, name: KeyName, pressed: Pressed, cx: &mut Context<Self>) {
        match pressed {
            Pressed::Free(change) => {
                self.over = None;
                settings::change(change, cx);
            }
            Pressed::Taken { says, change } => {
                self.over = Some(Over::Taken {
                    name,
                    says,
                    change,
                    drawn: Drawn::default(),
                });
            }
            Pressed::Not(why) => {
                self.over = Some(Over::Press {
                    name,
                    also: matches!(self.over, Some(Over::Press { also: true, .. })),
                    first: None,
                    refused: Some(why),
                });
            }
        }
    }

    /// Returns whether the key was for an action.
    fn key_pressed(
        &mut self,
        pressed: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.find.focus_handle(cx).is_focused(window) {
            self.give_up(cx);
        }
        if self.holds.as_ref() != Some(&pressed.key) {
            self.holds = None;
        }
        let Some(Over::Press {
            name, also, first, ..
        }) = &mut self.over
        else {
            self.pressed.clone_from(&pressed.key);
            return false;
        };
        cx.notify();
        let Some(key) = keys::key_of(pressed) else {
            return true;
        };
        let (name, also, before) = (*name, *also, *first);
        let is_alone = pressed.modifiers == gpui::Modifiers::default();
        if pressed.key == "escape" && is_alone {
            self.over = None;
            return true;
        }
        if self.holds.is_some() {
            return true;
        }
        let is_enter = pressed.key == "enter" && is_alone;
        let keys = match before {
            // Only the first one, which something else has then.
            Some(before) if is_enter => before.into(),
            Some(before) => Sequence {
                first: before,
                then: Some(key),
            },
            None if self.settings.needs_second(name, key) => {
                *first = Some(key);
                return true;
            }
            None => key.into(),
        };
        let pressed = self.settings.press(name, keys, also);
        self.take_pressed(name, pressed, cx);
        true
    }

    /// To what is in the place of the rows, or below one.
    fn agree(&mut self, cx: &mut Context<Self>) {
        match self.over.take() {
            Some(Over::Taken { change, .. }) => settings::change(change, cx),
            Some(Over::Shows {
                change, differs, ..
            }) if !differs.is_empty() => settings::change(change, cx),
            _ => {}
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_read = match &self.over {
            None => {
                self.holds = Some(self.pressed.clone());
                return self.go_on(self.at, None, window, cx);
            }
            Some(Over::Press { .. }) => false,
            Some(Over::Taken { drawn, .. } | Over::Shows { drawn, .. }) => drawn.takes_enter(cx),
        };
        if is_read {
            self.agree(cx);
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_text = !self.find.read(cx).text().is_empty();
        if self.over.take().is_some() {
            cx.notify();
        } else if has_text || self.find.focus_handle(cx).is_focused(window) {
            self.find.update(cx, |find, cx| find.set_text("", cx));
            window.focus(&self.focus, cx);
            self.choose(0, cx);
        } else {
            close(window, cx);
        }
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.part != Part::Keys {
            self.show(Part::Keys, window, cx);
        }
        self.over = None;
        window.focus(&self.find.focus_handle(cx), cx);
    }

    fn part(&self, part: Part, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (is_here, hovered) = (part == self.part, theme.card_hover);
        div()
            .id(("part", part as usize))
            .role(gpui::Role::Tab)
            .aria_label(part.name())
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.))
            .px(px(12.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_here, |it| it.bg(hovered))
            .hover(move |style| style.bg(hovered))
            .child(line(
                part.name(),
                14.,
                if is_here { theme.ink } else { theme.body },
            ))
            .on_click(cx.listener(move |view, _, window, cx| view.show(part, window, cx)))
    }

    fn line(&mut self, line: Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match line {
            Line::Heading(text) => strong(text, 13., theme.ink)
                .flex_none()
                .px(px(12.))
                .pt(px(14.))
                .pb(px(4.))
                .into_any_element(),
            Line::Fixed(keys, does) => div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(16.))
                .px(px(12.))
                .py(px(5.))
                .child(words(sentence(does), 13.5, theme.muted).flex_1())
                .child(mono(keys, 12.5, theme.muted).flex_none())
                .into_any_element(),
            Line::Item(at, Item::Row(row)) => self.row(at, &row, cx).into_any_element(),
            Line::Item(at, Item::Switch(switch)) => self.switch(at, switch, cx).into_any_element(),
            Line::Item(at, item) => {
                let name = match item {
                    Item::AllKeysToDefault => say!("All keys back to the default…").to_owned(),
                    _ => format!("{}…", Interface::App.take_over()),
                };
                let ground = (at == self.at).then_some(theme.card_hover);
                div()
                    .flex()
                    .flex_none()
                    .px(px(12.))
                    .py(px(12.))
                    .child(button(("many", at), name).on_click(cx.listener(
                        move |view, event: &ClickEvent, window, cx| {
                            view.go_on(at, Some(event.position()), window, cx);
                        },
                    )))
                    .when_some(ground, |it, ground| {
                        it.rounded(px(8.)).bg(ground.opacity(0.5))
                    })
                    .into_any_element()
            }
        }
    }

    /// What is not in the file of the others.
    fn switch(&self, at: usize, switch: Switch, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let now = settings::switch(switch, cx);
        let is_on = { now.and_then(|now| now.as_ref().ok()) }.map(|now| now.is_on);
        let knob = is_on.map(|is_on| knob(is_on, &theme));
        let value = is_on.map_or("", |is_on| Value::On(is_on).shown());
        let about = now.map(|now| match now {
            Err(why) => told(&format!("{why}."), 12.5, theme.red),
            Ok(now) => told(now.about, 12.5, theme.muted),
        });
        let says = div()
            .flex_1()
            .min_w_0()
            .child(words(switch.name(), 14., theme.ink))
            .children(about);
        Self::frame(at, at == self.at, cx)
            .aria_label(format!("{}: {value}", switch.name()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(24.))
                    .child(says)
                    .child(div().flex_none().children(knob))
                    .child(div().flex_none().w(px(24.))),
            )
    }

    /// What can be clicked and chosen of a row.
    fn frame(at: usize, is_chosen: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let hovered = cx.theme().card_hover.opacity(0.5);
        div()
            .id(("row", at))
            .role(gpui::Role::Button)
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(3.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_chosen, |it| it.bg(hovered))
            .hover(move |style| style.bg(hovered))
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                view.go_on(at, Some(event.position()), window, cx);
            }))
    }

    fn row(&mut self, at: usize, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let mine = match row.what {
            What::Keys(name) => self.over.as_mut().filter(|over| over.name() == Some(name)),
            What::Setting(_) => None,
        };
        let value = match (row.what, &mine) {
            (What::Keys(_), Some(Over::Press { also, first, .. })) => {
                let asks = match first {
                    Some(key) => say!(
                        "Press the second key after {key}, or enter for {key} alone",
                        key
                    ),
                    None if *also => say!("Press a key that does it too").to_owned(),
                    None => say!("Press a key").to_owned(),
                };
                div()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.blue)
                    .child(words(asks, 13., theme.ink))
            }
            (What::Keys(_), _) => mono(row.value.clone(), 12.5, theme.ink),
            (What::Setting(setting), _) => match self.settings.in_use().value(setting) {
                Value::On(is_on) => div().child(knob(is_on, &theme)),
                _ => div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(line(row.value.clone(), 14., theme.ink))
                    .child(words("⌄", 11., theme.muted)),
            },
        };
        let below = mine.map(|over| Self::below(over, cx));
        let other = row.for_one_or_both().filter(|_| row.is_apart());
        let other = other.map(|change| {
            let says = row.other.clone();
            let says = says.unwrap_or_else(|| Interface::App.only_here().to_owned());
            let same = button(("same", at), Interface::App.use_the_same())
                .quiet()
                .height(px(20.))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    settings::change(change.clone(), cx);
                });
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(words(says, 12.5, theme.yellow))
                .child(same)
        });
        let more = row.is_for_both().then(|| {
            let row = row.clone();
            div()
                .id(("more", at))
                .role(gpui::Role::Button)
                .aria_label(say!("More about {name}", name = row.name))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .text_color(theme.muted)
                .hover(|style| style.bg(theme.card_hover))
                .child("…")
                .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    view.over = None;
                    view.choose(at, cx);
                    view.open_more(&row, event.position(), window, cx);
                }))
        });
        Self::frame(at, at == self.at, cx)
            .aria_label(format!("{}: {}", row.name, row.value))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(24.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(words(row.name.clone(), 14., theme.ink))
                            .children(row.about.clone().map(|it| told(&it, 12.5, theme.muted))),
                    )
                    .child(value.flex_none())
                    .child(div().flex_none().w(px(24.)).children(more)),
            )
            .children(other)
            .children(below)
    }

    /// What is wrong with the key that somebody has pressed.
    fn below(over: &mut Over, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let below = div().flex().flex_col().gap(px(8.)).pt(px(4.));
        match over {
            Over::Press { refused, .. } => {
                let refused = refused.as_ref().map(|why| format!("{why}."));
                let esc = words(say!("esc gives up"), 12.5, theme.muted);
                below
                    .children(refused.map(|why| told(&why, 13., theme.red)))
                    .child(esc)
            }
            Over::Taken { says, drawn, .. } => {
                drawn.draw(cx);
                below
                    .child(told(says, 13., theme.yellow))
                    .child(Self::buttons(say!("Take it from there"), cx))
            }
            Over::Shows { .. } => below,
        }
    }

    fn buttons(goes_on: &'static str, cx: &mut Context<Self>) -> Div {
        let back = button("back", say!("Back")).on_click(cx.listener(|view, _, _, cx| {
            cx.stop_propagation();
            view.over = None;
            cx.notify();
        }));
        let goes_on =
            button("go-on", goes_on)
                .main(true)
                .on_click(cx.listener(|view, _, _, cx| {
                    cx.stop_propagation();
                    view.agree(cx);
                }));
        div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(back)
            .child(goes_on)
    }

    /// Everything that a change of many things would do, before anybody agrees.
    fn shown(
        change: &Change,
        differs: &[Differs],
        says: &'static str,
        scroll: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let goes_on = match change {
            Change::TakeOver => say!("Take over"),
            _ => say!("Set them back"),
        };
        let rows = differs.iter().map(|it| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .min_h(px(DIFFERS))
                .child(words(it.name.clone(), 13.5, theme.body).flex_1())
                .child(mono(it.old.clone(), 12.5, theme.muted).flex_none())
                .child(mono("→", 12.5, theme.muted).flex_none())
                .child(mono(it.new.clone(), 12.5, theme.ink).flex_none())
        });
        let list = div()
            .id("differs")
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(rows.collect::<Vec<_>>());
        let buttons = if differs.is_empty() {
            let back = button("back", say!("Back")).main(true);
            let back = back.on_click(cx.listener(|view, _, _, cx| {
                view.over = None;
                cx.notify();
            }));
            div().flex().justify_end().child(back)
        } else {
            Self::buttons(goes_on, cx)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(10.))
            .px(px(12.))
            .child(strong(says, 14., theme.ink).flex_none())
            .child(list)
            .child(buttons.flex_none())
    }

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let has_file = *settings::look(cx) != Look::Missing;
        let file = has_file.then(|| {
            button("file", say!("Open the file"))
                .quiet()
                .on_click(|_, window, cx| settings::open_file(window, cx))
        });
        let wrong = self.settings.wrong().iter();
        let wrong: Vec<_> = wrong
            .map(|it| told(&format!("{it}."), 13., theme.red))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .px(px(24.))
            .pt(px(18.))
            .pb(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(strong(say!("Settings", as "of nook"), 16., theme.ink).flex_1())
                    .children(file)
                    .child(cross(cx)),
            )
            .child(words(Interface::hold_for_both(), 12.5, theme.muted))
            .children((!wrong.is_empty()).then(|| {
                div()
                    .id("wrong")
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .children(wrong)
            }))
    }
}

/// For what a menu does over the window.
fn with_front(
    window: &mut Window,
    cx: &mut App,
    change: impl FnOnce(&mut SettingsWindow, &mut Context<SettingsWindow>) + 'static,
) {
    shell::with(window, cx, move |shell, _, cx| {
        if let Some(view) = shell.front::<SettingsWindow>() {
            view.update(cx, change);
        }
    });
}

/// Those that do the same one after the other are one row.
fn fixed() -> Vec<(String, &'static str)> {
    let mut rows: Vec<(String, &'static str)> = Vec::new();
    let all = keys_of_the_app();
    for same in all.chunk_by(|one, other| one.1 == other.1) {
        let (first, does) = same[0];
        let keys = match same {
            [_, .., (last, _)] => format!("{first} … {last}"),
            _ => first.to_owned(),
        };
        rows.push((keys, does));
    }
    rows
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let parts = Part::ALL.map(|part| self.part(part, cx));
        let problem = settings::problem(cx).map(|why| told(why, 13., theme.red));
        let content = if let Some(Over::Shows {
            change,
            differs,
            drawn,
        }) = &mut self.over
        {
            drawn.draw(cx);
            let says = self.settings.says_before(change, differs);
            Self::shown(change, differs, says, &self.shown, cx)
        } else {
            let find = (self.part == Part::Keys).then(|| {
                let find = well(self.find.clone(), cx).flex_none().mb(px(6.));
                div().px(px(12.)).flex_none().child(find)
            });
            let lines = self.lines(cx);
            let is_empty = !lines.iter().any(|line| matches!(line, Line::Item(..)));
            let nothing = is_empty.then(|| {
                words(say!("Nothing found."), 13.5, theme.muted)
                    .px(px(12.))
                    .py(px(8.))
            });
            let lines = { lines.into_iter() }.map(|line| self.line(line, cx));
            let lines: Vec<_> = lines.collect();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .children(find)
                .children(nothing)
                .child(
                    div()
                        .id("rows")
                        .track_scroll(&self.scroll)
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(lines),
                )
        };
        sheet(cx)
            .track_focus(&self.focus)
            .key_context("List Dialog Settings")
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .on_action(cx.listener(|view, _: &keys::Up, _, cx| view.step(-1, cx)))
            .on_action(cx.listener(|view, _: &keys::Down, _, cx| view.step(1, cx)))
            .on_action(cx.listener(|view, _: &keys::PageUp, _, cx| view.step(-PAGE, cx)))
            .on_action(cx.listener(|view, _: &keys::PageDown, _, cx| view.step(PAGE, cx)))
            .on_action(cx.listener(|view, _: &keys::First, _, cx| view.step(isize::MIN, cx)))
            .on_action(cx.listener(|view, _: &keys::Last, _, cx| view.step(isize::MAX, cx)))
            .on_action(cx.listener(|view, _: &keys::ForOneOrBoth, _, cx| view.for_one_or_both(cx)))
            .on_action(cx.listener(|view, _: &keys::OneMoreKey, _, cx| {
                view.press_or_default_here(true, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::ToDefault, _, cx| {
                view.press_or_default_here(false, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::NextPart, window, cx| {
                view.step_part(1, window, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::PreviousPart, window, cx| {
                view.step_part(-1, window, cx);
            }))
            .on_action(cx.listener(|view, _: &keys::Find, window, cx| view.find(window, cx)))
            .on_action(cx.listener(|view, _: &keys::Close, window, cx| view.back(window, cx)))
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| view.confirm(window, cx)))
            .capture_key_up(cx.listener(|view, event: &KeyUpEvent, _, _| {
                view.holds.take_if(|it| *it == event.keystroke.key);
            }))
            .child(self.head(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(8.))
                    .px(px(12.))
                    .pb(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap(px(2.))
                            .w(px(PARTS))
                            .children(parts),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(content)
                            .children(problem.map(|it| it.flex_none().px(px(12.)).pt(px(8.)))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests;
