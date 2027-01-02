use nook_client::ui_settings::{
    Change, Differs, Interface, KeyName, Part, Row, Setting, Settings, Turned, Value, What,
};
use nook_words::say;

use crate::app::App;
use crate::form_view::{WIDTH, centered, find_row};
use crate::issues_view::around;
use crate::parts::{Button, columns, out_of_view, scrolled};
use crate::settings_window::{Item, Open, Over, title};
use crate::text::wrap_between_words;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

/// The first one, the one for a message, and the last one.
const FREE_ROWS: u16 = 3;

/// More than this looks empty for the parts with few rows.
const MOST_ROWS: u16 = 32;

/// What the chosen row does, or what went wrong.
const ABOUT_ROWS: u16 = 2;

const VALUE_WIDTH: u16 = 22;

/// Two empty cells are between a name and its value.
const GAP: u16 = 2;

/// Returns where the cursor belongs.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let mut open = app.settings_window.open.take()?;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = { screen.height.saturating_sub(FREE_ROWS) }.min(MOST_ROWS);
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut rest = ui.dialog(screen, frame, (title(), Hue::Blue));
    let foot = rest.take_bottom(1);
    let mut rest = rest.inset();
    let cursor = inside(&mut open, &mut ui, frame, &mut rest);
    let keys = buttons(&open);
    let moves = match open.over {
        _ if open.is_typing => String::new(),
        None => format!("tab {}", say!("Next part")),
        Some(Over::Choices { .. }) => format!("↑ ↓  {}", say!("Choose")),
        Some(_) => String::new(),
    };
    ui.foot(foot, &keys, &moves);
    app.settings_window.open = Some(open);
    cursor
}

fn inside(open: &mut Open, ui: &mut Ui<'_>, frame: Rect, rest: &mut Rect) -> Option<(u16, u16)> {
    let theme = ui.theme();
    ui.put(
        rest.take_top(1),
        Interface::hold_for_both(),
        theme.fg(Hue::Dim),
    );
    if let Some((first, others)) = open.settings.wrong().split_first() {
        let text = match others.len() {
            0 => format!("{first}."),
            more => say!("{first}. `nook ui` lists {more} more.", first, more),
        };
        let text = format!("! {text}");
        for line in wrapped(&text, rest.width, 3) {
            ui.put(rest.take_top(1), &line, theme.bold(Hue::Red));
        }
    }
    rest.take_top(1);
    parts(open, ui, rest.take_top(1));
    rest.take_top(1);
    let mut about = rest.take_bottom(ABOUT_ROWS);
    rest.take_bottom(1);
    match &mut open.over {
        None => {
            let cursor = rows(open, ui, frame, *rest);
            let (text, style) = match (&open.error, open.chosen()) {
                (Some(error), _) => (format!("{error}."), theme.bold(Hue::Red)),
                (None, Some(Item::Row(row))) => (row.about.unwrap_or_default(), theme.fg(Hue::Dim)),
                (None, Some(Item::Switch(switch))) => match open.switches.get(&switch) {
                    Some(Err(why)) => (format!("{why}."), theme.bold(Hue::Red)),
                    Some(Ok(now)) => (now.about.to_owned(), theme.fg(Hue::Dim)),
                    None => (String::new(), theme.fg(Hue::Dim)),
                },
                (None, _) => (String::new(), theme.fg(Hue::Dim)),
            };
            for line in wrapped(&text, about.width, ABOUT_ROWS) {
                ui.put(about.take_top(1), &line, style);
            }
            cursor
        }
        Some(Over::Choices { setting, at }) => {
            choices(ui, rest, *setting, *at);
            None
        }
        Some(over) => {
            over_the_keys(over, &open.settings, ui, frame, rest);
            None
        }
    }
}

fn wrapped(text: &str, width: u16, most: u16) -> Vec<String> {
    wrap_between_words(text, width.into(), most.into())
}

fn parts(open: &Open, ui: &mut Ui<'_>, mut row: Rect) {
    let theme = ui.theme();
    for part in Part::ALL {
        let name = format!(" {} ", part.name());
        let area = row.take_left(columns(&name));
        let style = if part == open.part {
            theme.filled(Hue::Blue).add_modifier(Modifier::BOLD)
        } else if ui.look.is_over(area) {
            theme.ground(Hue::Hover)
        } else {
            theme.ground(Hue::Surface)
        };
        ui.canvas.fill(area, style);
        ui.put(area, &name, style);
        ui.hits.push((area, Does::Part(part)));
        row.take_left(1);
    }
}

enum Line {
    Empty,
    Heading(String),
    /// With its place among the items.
    Item(usize),
    /// What the app has instead.
    Other(String),
}

fn lines(items: &[Item]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut window = None;
    for (at, item) in items.iter().enumerate() {
        let Item::Row(row) = item else {
            lines.extend([Line::Empty, Line::Item(at)]);
            continue;
        };
        if let What::Keys(KeyName { window: of, .. }) = row.what
            && window != Some(of)
        {
            if window.is_some() {
                lines.push(Line::Empty);
            }
            window = Some(of);
            lines.push(Line::Heading(of.heading()));
        }
        lines.push(Line::Item(at));
        lines.extend(row.other.clone().map(Line::Other));
    }
    lines
}

fn rows(open: &mut Open, ui: &mut Ui<'_>, frame: Rect, mut rest: Rect) -> Option<(u16, u16)> {
    let mut cursor = None;
    if let Some(field) = &mut open.find {
        cursor = find_row(ui, rest.take_top(1), Hue::Text, field, "");
        cursor.take_if(|_| !open.is_typing);
        rest.take_top(1);
    } else if open.part == Part::Keys {
        // Here, because there is no room for one more button.
        let find = [Button::new(KeyCode::Char('/'), "/", say!("Find"))];
        ui.buttons(rest.take_top(1), &find);
        rest.take_top(1);
    }
    let theme = ui.theme();
    let items = open.items();
    if items.is_empty() {
        ui.put(rest, say!("Nothing found."), theme.fg(Hue::Dim));
    }
    let lines = lines(&items);
    let at = open.at(items.len());
    let is_chosen = |line: &Line| matches!(line, Line::Item(it) if *it == at);
    let chosen = lines.iter().position(is_chosen).unwrap_or(0);
    let has_more = matches!(lines.get(chosen + 1), Some(Line::Other(_)));
    // The heading above the first one comes into view with it.
    let from = if at == 0 { 0 } else { chosen };
    let room = usize::from(rest.height);
    let kept = Some(from..=chosen + usize::from(has_more));
    open.first = scrolled(open.first, kept, room, lines.len());
    let names = items.iter().map(|item| columns(&name_of(item)));
    let most = rest.width.saturating_sub(VALUE_WIDTH);
    let value_at = (names.max().unwrap_or(0) + GAP).min(most);
    for (line, mut row) in lines.iter().skip(open.first).zip(rest.rows()) {
        match line {
            Line::Empty => {}
            Line::Heading(text) => {
                ui.put(row, text, theme.bold(Hue::Blue));
            }
            Line::Other(text) => {
                row.take_left(value_at);
                ui.put(row, text, theme.fg(Hue::Yellow));
            }
            Line::Item(index) => {
                let is_chosen = *index == at;
                ui.row_ground(around(row), is_chosen);
                ui.hits.push((around(row), Does::Pick(*index)));
                let item = &items[*index];
                let name = row.take_left(value_at);
                let hue = match item {
                    Item::Row(row) if row.is_fixed => Hue::Dim,
                    Item::Row(_) | Item::Switch(_) => Hue::Text,
                    Item::TakeOver | Item::AllKeysToDefault => Hue::Blue,
                };
                let style = theme.marked(hue, is_chosen);
                let value = match item {
                    Item::Row(row) => Some(row.value.clone()),
                    Item::Switch(switch) => Some(value_of(open.switches.get(switch))),
                    Item::TakeOver | Item::AllKeysToDefault => None,
                };
                if let Some(value) = value {
                    let mut name = name;
                    name.take_right(GAP);
                    ui.put(name, &name_of(item), style);
                    ui.put(row, &value, style);
                } else {
                    let whole = Rect {
                        width: name.width + row.width,
                        ..name
                    };
                    ui.put(whole, &name_of(item), style);
                }
            }
        }
    }
    ui.hint(frame, &out_of_view(open.first, room, lines.len()));
    cursor
}

fn value_of(now: Option<&Result<Turned, String>>) -> String {
    match now {
        None => String::new(),
        Some(Ok(now)) => Value::On(now.is_on).shown().to_owned(),
        Some(Err(_)) => "?".to_owned(),
    }
}

fn name_of(item: &Item) -> String {
    match item {
        Item::Row(row) => row.name.clone(),
        Item::Switch(switch) => switch.name().to_owned(),
        Item::TakeOver => format!("{}…", Interface::Terminal.take_over()),
        Item::AllKeysToDefault => say!("All keys back to the default…").to_owned(),
    }
}

fn choices(ui: &mut Ui<'_>, rest: &mut Rect, setting: Setting, at: usize) {
    let theme = ui.theme();
    let name = What::Setting(setting).name();
    ui.put(rest.take_top(2).row(0), &name, theme.bold(Hue::Text));
    for (index, value) in setting.choices().into_iter().enumerate() {
        let row = rest.take_top(1);
        let is_chosen = index == at;
        ui.row_ground(around(row), is_chosen);
        ui.hits.push((around(row), Does::Pick(index)));
        ui.put(row, value.shown(), theme.marked(Hue::Text, is_chosen));
    }
}

fn over_the_keys(
    over: &mut Over,
    settings: &Settings,
    ui: &mut Ui<'_>,
    frame: Rect,
    rest: &mut Rect,
) {
    let theme = ui.theme();
    let text = theme.fg(Hue::Text);
    match over {
        Over::Press {
            name,
            also,
            first,
            refused,
        } => {
            let action = What::Keys(*name).name();
            ui.put(rest.take_top(2).row(0), &action, theme.bold(Hue::Text));
            let asks = match first {
                Some(key) => say!(
                    "Press the second key after {key}, or enter for {key} alone",
                    key
                ),
                None if *also => say!("Press a key that does it too").to_owned(),
                None => say!("Press a key").to_owned(),
            };
            ui.put(rest.take_top(2).row(0), &asks, text);
            let refused = refused.as_ref().map(|why| format!("{why}."));
            for line in wrapped(&refused.unwrap_or_default(), rest.width, 3) {
                ui.put(rest.take_top(1), &line, theme.bold(Hue::Red));
            }
        }
        Over::Taken { name, says, .. } => {
            let action = What::Keys(*name).name();
            ui.put(rest.take_top(2).row(0), &action, theme.bold(Hue::Text));
            for line in wrapped(says, rest.width, rest.height) {
                ui.put(rest.take_top(1), &line, text);
            }
        }
        Over::Shows {
            change,
            differs,
            first,
        } => {
            let says = settings.says_before(change, differs);
            ui.put(rest.take_top(2).row(0), says, theme.bold(Hue::Text));
            let room = usize::from(rest.height);
            *first = scrolled(*first, None, room, differs.len());
            for (it, row) in differs.iter().skip(*first).zip(rest.rows()) {
                put_differs(ui, row, it);
            }
            ui.hint(frame, &out_of_view(*first, room, differs.len()));
        }
        Over::Choices { .. } => {}
    }
}

fn put_differs(ui: &mut Ui<'_>, mut row: Rect, it: &Differs) {
    let theme = ui.theme();
    let values = format!("{} → {}", it.old, it.new);
    let values = row.take_right(columns(&values).min(row.width / 2));
    row.take_right(GAP);
    ui.put(row, &it.name, theme.fg(Hue::Text));
    let mut rest = values;
    ui.put_next(&mut rest, &it.old, theme.fg(Hue::Dim));
    rest.take_left(1);
    ui.put_next(&mut rest, "→", theme.fg(Hue::Dim));
    rest.take_left(1);
    ui.put(rest, &it.new, theme.bold(Hue::Text));
}

fn buttons(open: &Open) -> Vec<Button> {
    let enter = |name: &'static str| Button::new(KeyCode::Enter, "enter", name).filled(Hue::Green);
    let close = || Button::new(KeyCode::Esc, "esc", say!("Close"));
    let back = || Button::new(KeyCode::Esc, "esc", say!("Back"));
    match &open.over {
        _ if open.is_typing => vec![enter(say!("To the keys")), back()],
        Some(Over::Choices { .. }) => vec![enter(say!("Choose")), back()],
        Some(Over::Press { first, .. }) => match first {
            Some(_) => vec![enter(say!("Only this one")), back()],
            None => vec![back()],
        },
        Some(Over::Taken { .. }) => vec![enter(say!("Take it from there")), back()],
        Some(Over::Shows { differs, .. }) if differs.is_empty() => vec![back()],
        Some(Over::Shows { change, .. }) => vec![
            enter(match change {
                Change::TakeOver => say!("Take over"),
                _ => say!("Set them back"),
            }),
            back(),
        ],
        None => {
            let mut all = match open.chosen() {
                Some(Item::Row(row)) if !row.is_fixed => of_row(&row),
                Some(Item::TakeOver | Item::AllKeysToDefault) => vec![enter(say!("Look"))],
                _ => Vec::new(),
            };
            all.push(close());
            all
        }
    }
}

fn of_row(row: &Row) -> Vec<Button> {
    let keys = matches!(row.what, What::Keys(_));
    let mut all = Vec::new();
    let enter = if keys { say!("Set") } else { say!("Change") };
    all.push(Button::new(KeyCode::Enter, "enter", enter).filled(Hue::Green));
    if keys {
        all.push(Button::new(
            KeyCode::Char('+'),
            "+",
            say!("Add", as "a key"),
        ));
        if !row.is_default {
            all.push(Button::new(
                KeyCode::Char('d'),
                "d",
                say!("Default", as "a key"),
            ));
        }
    }
    if !row.is_for_both() {
        return all;
    }
    let terminal = Interface::Terminal;
    let name = match (row.is_apart(), keys) {
        // There is less room beside those of a key.
        (true, true) => say!("For both"),
        (false, true) => say!("Only here"),
        (true, false) => terminal.use_the_same(),
        (false, false) => terminal.only_here(),
    };
    all.push(Button::new(KeyCode::Char('o'), "o", name));
    all
}
