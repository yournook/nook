//! Drawing the help.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::form_view::centered;
use crate::help::Topic;
use crate::parts::{Button, columns};
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// How large the help is at most.
const SIZE: (u16, u16) = (100, 22);

/// How wide the list of the topics is, with the border at its left.
const LIST_WIDTH: u16 = 25;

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
    let frame = centered(
        screen,
        SIZE.0.min(screen.width.saturating_sub(4)),
        SIZE.1.min(screen.height.saturating_sub(FREE_ROWS)),
    );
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
    inside.take_top(u16::from(frame.height == SIZE.1));
    topics(&mut ui, inside.take_left(LIST_WIDTH - 2), topic);
    inside.take_left(3);
    inside.take_right(1);
    // The link is above the buttons, and an empty row is around it.
    inside.take_bottom(1);
    let url = topic.url();
    let url = in_two(&url, inside.width.into());
    let link = inside.take_bottom(u16::try_from(url.len()).unwrap_or(0));
    ui.page_link(link, &url);
    inside.take_bottom(1);
    if !meanings(&mut ui, inside, topic, app) {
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

/// What the words, the marks, and the keys of `topic` mean. Returns whether `area` has
/// room for all of it.
fn meanings(ui: &mut Ui<'_>, area: Rect, topic: Topic, app: &App) -> bool {
    let theme = ui.theme();
    let mut canvas = ui.canvas.within(area);
    let room = usize::from(area.width.saturating_sub(TEXT_AT));
    let mut y = area.y;
    for (at, group) in topic.page().groups.iter().enumerate() {
        y += u16::from(at > 0);
        for meaning in group.iter().filter(|it| it.holds_for(app.keyboard)) {
            canvas.put(area.x, y, meaning.term, theme.bold(meaning.hue));
            let text = app.machine.commands_in(meaning.text);
            for line in wrap_words(&text, room, usize::from(area.height)) {
                canvas.put(area.x + TEXT_AT, y, &line, theme.fg(Hue::Text));
                y += 1;
            }
        }
    }
    y <= area.bottom()
}
