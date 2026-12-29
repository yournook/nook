//! Drawing the help.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::form_view::centered;
use crate::help::Topic;
use crate::keys::fill;
use crate::parts::{Button, columns};
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// How large the help is on a screen with room for it. With long keys it can be higher.
const SIZE: (u16, u16) = (100, 22);

/// How wide the list of the topics is, with the border at its left.
const LIST_WIDTH: u16 = 25;

/// The columns of the help that are not for its text: the list, the border at the right, and what
/// is empty beside the text.
const BESIDE_TEXT: u16 = LIST_WIDTH + 4;

/// The rows of the help that are not for its text or its link: the border, the row of buttons, and
/// the three empty ones.
const AROUND_TEXT: usize = 6;

/// Where the text of a row begins, after its term.
const TEXT_AT: u16 = 12;

/// The rows on the screen that the help leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// Draws the help in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(topic) = app.help else {
        return;
    };
    let theme = ui.theme();
    let width = SIZE.0.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(BESIDE_TEXT));
    let url = topic.url();
    let url = in_two(&url, room);
    let meanings = meanings(app, topic, room.saturating_sub(TEXT_AT.into()));
    let wanted = meanings.len() + url.len() + AROUND_TEXT;
    let wanted = u16::try_from(wanted).unwrap_or(u16::MAX).max(SIZE.1);
    let height = wanted.min(screen.height.saturating_sub(FREE_ROWS));
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut inside = ui.dialog(screen, frame, ("help", Hue::Blue));
    let mut rule = inside;
    rule.take_left(LIST_WIDTH - 1);
    for row in rule.rows() {
        ui.canvas.put(row.x, row.y, "│", theme.fg(Hue::Line));
    }

    let mut foot = inside.take_bottom(1).inset();
    let all = [
        Button::new(KeyCode::Enter, "enter", "read more").filled(Hue::Blue),
        Button::new(KeyCode::Esc, "esc", "close"),
    ];
    let used = ui.buttons(foot, &all);
    let hint = "j k  topic";
    if used + columns(hint) < foot.width {
        foot.take_left(used + 1);
        ui.put(foot, hint, theme.fg(Hue::Dim));
    }

    // An empty row is at the top if there is room for it.
    inside.take_top(u16::from(frame.height >= SIZE.1));
    topics(&mut ui, inside.take_left(LIST_WIDTH - 2), topic);
    inside.take_left(3);
    inside.take_right(1);
    // The link is above the buttons, and an empty row is around it.
    inside.take_bottom(1);
    let link = inside.take_bottom(u16::try_from(url.len()).unwrap_or(0));
    ui.page_link(link, &url);
    inside.take_bottom(1);
    for ((term, hue, text), row) in meanings.iter().zip(inside.rows()) {
        ui.canvas.put(row.x, row.y, term, theme.bold(*hue));
        let text_at = row.x + TEXT_AT;
        ui.canvas.put(text_at, row.y, text, theme.fg(Hue::Text));
    }
    if meanings.len() > usize::from(inside.height) {
        ui.hint(frame, "a larger window shows more");
    }
}

/// `url`, which is ASCII, in rows of `room` columns. The first one ends before a part of
/// the address, if the rest then fits.
fn in_two(url: &str, room: usize) -> Vec<&str> {
    let Some(first) = url.get(..=room) else {
        return vec![url];
    };
    let at = first.rfind(['/', '#']).unwrap_or(room);
    let (first, rest) = url.split_at(at);
    vec![first, rest]
}

/// The topics, with the one that is shown marked.
fn topics(ui: &mut Ui<'_>, area: Rect, shown: Topic) {
    for (topic, row) in Topic::ALL.into_iter().zip(area.rows()) {
        ui.row_ground(row, topic == shown);
        let style = if topic == shown {
            ui.theme().bold(Hue::Blue)
        } else {
            ui.theme().fg(Hue::Text)
        };
        ui.put(row.inset(), topic.page().title, style);
        ui.hits.push((row, Does::Topic(topic)));
    }
}

/// What the words, the marks, and the keys of `topic` mean, in rows whose text has `room` columns.
/// Each row has the term with its color, or none, and the text.
fn meanings(app: &App, topic: Topic, room: usize) -> Vec<(String, Hue, String)> {
    let keys = app.settings.keys();
    let mut rows = Vec::new();
    for (at, group) in topic.page().groups.iter().enumerate() {
        if at > 0 {
            rows.push((String::new(), Hue::Text, String::new()));
        }
        for meaning in group.iter().filter(|it| it.holds_for(app.keyboard, keys)) {
            let mut term = fill(keys, meaning.term);
            // The keys of a person can be longer than the default ones.
            if columns(&term) >= TEXT_AT {
                rows.push((std::mem::take(&mut term), meaning.hue, String::new()));
            }
            let text = app.machine.commands_in(&fill(keys, meaning.text));
            for line in wrap_words(&text, room, SIZE.1.into()) {
                rows.push((std::mem::take(&mut term), meaning.hue, line));
            }
        }
    }
    rows
}
