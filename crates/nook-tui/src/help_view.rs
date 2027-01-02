use nook_words::say;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::form_view::centered;
use crate::help::Topic;
use crate::keys::fill;
use crate::parts::{Button, columns};
use crate::text::wrap_between_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// On a screen with room for it. With long keys it can be higher.
const SIZE: (u16, u16) = (100, 22);

const LIST_WIDTH: u16 = 25;

/// The list, the border at the right, and what is empty beside the text.
const BESIDE_TEXT: u16 = LIST_WIDTH + 4;

/// The border, the row of buttons, and the three empty ones.
const AROUND_TEXT: usize = 6;

const TEXT_AT: u16 = 12;

/// The first one, the one for a message, and the last one.
const FREE_ROWS: u16 = 3;

pub(crate) fn draw(app: &App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(topic) = app.help else {
        return;
    };
    let theme = ui.theme();
    let width = SIZE.0.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(BESIDE_TEXT));
    let url = topic.url();
    let url = in_two(&url, room);
    let text_at = text_at(topic);
    let meanings = meanings(app, topic, text_at, room.saturating_sub(text_at.into()));
    let wanted = meanings.len() + url.len() + AROUND_TEXT;
    let wanted = u16::try_from(wanted).unwrap_or(u16::MAX).max(SIZE.1);
    let height = wanted.min(screen.height.saturating_sub(FREE_ROWS));
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut inside = ui.dialog(screen, frame, (say!("Help"), Hue::Blue));
    let mut rule = inside;
    rule.take_left(LIST_WIDTH - 1);
    for row in rule.rows() {
        ui.canvas.put(row.x, row.y, "│", theme.fg(Hue::Line));
    }

    let mut foot = inside.take_bottom(1).inset();
    let all = [
        Button::new(KeyCode::Enter, "enter", say!("Read more")).filled(Hue::Blue),
        Button::new(KeyCode::Esc, "esc", say!("Close")),
    ];
    let used = ui.buttons(foot, &all);
    let hint = &format!("j k  {}", say!("Topic"));
    if used + columns(hint) < foot.width {
        foot.take_left(used + 1);
        ui.put(foot, hint, theme.fg(Hue::Dim));
    }

    // An empty row is at the top if there is room for it.
    inside.take_top(u16::from(frame.height >= SIZE.1));
    topics(&mut ui, inside.take_left(LIST_WIDTH - 2), topic);
    inside.take_left(3);
    inside.take_right(1);
    inside.take_bottom(1);
    let link = inside.take_bottom(u16::try_from(url.len()).unwrap_or(0));
    ui.page_link(link, &url);
    inside.take_bottom(1);
    for ((term, hue, text), row) in meanings.iter().zip(inside.rows()) {
        ui.canvas.put(row.x, row.y, term, theme.bold(*hue));
        ui.canvas
            .put(row.x + text_at, row.y, text, theme.fg(Hue::Text));
    }
    if meanings.len() > usize::from(inside.height) {
        ui.hint(frame, say!("A larger window shows more"));
    }
}

/// The `url` is ASCII. The first row ends before a part of the address, if the rest then fits.
fn in_two(url: &str, room: usize) -> Vec<&str> {
    let Some(first) = url.get(..=room) else {
        return vec![url];
    };
    let at = first.rfind(['/', '#']).unwrap_or(room);
    let (first, rest) = url.split_at(at);
    vec![first, rest]
}

fn topics(ui: &mut Ui<'_>, area: Rect, shown: Topic) {
    for (topic, row) in Topic::ALL.into_iter().zip(area.rows()) {
        ui.row_ground(row, topic == shown);
        let style = if topic == shown {
            ui.theme().bold(Hue::Blue)
        } else {
            ui.theme().fg(Hue::Text)
        };
        ui.put(row.inset(), topic.title(), style);
        ui.hits.push((row, Does::Topic(topic)));
    }
}

/// One column later for a word such as `エージェント`, which would take a row of its own.
fn text_at(topic: Topic) -> u16 {
    let groups = topic.groups();
    let terms = groups.iter().flatten().map(|it| it.term);
    let mut words = terms.filter(|term| !term.contains('<'));
    TEXT_AT + u16::from(words.any(|word| columns(word) == TEXT_AT))
}

/// Each row has the term with its color, or none, and the text, which begins at `text_at` and has
/// `room` columns.
fn meanings(app: &App, topic: Topic, text_at: u16, room: usize) -> Vec<(String, Hue, String)> {
    let keys = &app.keys();
    let mut rows = Vec::new();
    for (at, group) in topic.groups().iter().enumerate() {
        if at > 0 {
            rows.push((String::new(), Hue::Text, String::new()));
        }
        for meaning in group.iter().filter(|it| it.holds_for(app.keyboard, keys)) {
            let mut term = fill(keys, meaning.term);
            // The keys of a person can be longer than the default ones.
            if columns(&term) >= text_at {
                rows.push((std::mem::take(&mut term), meaning.hue, String::new()));
            }
            let text = app.machine().commands_in(&fill(keys, meaning.text));
            for line in wrap_between_words(&text, room, SIZE.1.into()) {
                rows.push((std::mem::take(&mut term), meaning.hue, line));
            }
        }
    }
    rows
}
