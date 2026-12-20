//! Drawing the help.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::App;
use crate::canvas::{Canvas, THIN};
use crate::form_view::centered;
use crate::help::{HelpHits, Topic};
use crate::parts::{Button, Look, buttons, columns, cross, edge_hint, row_ground, titled};
use crate::text::wrap_words;
use crate::theme::{Hue, Theme};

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
pub(crate) fn draw(app: &mut App, canvas: &mut Canvas<'_>, screen: Rect) {
    let Some(topic) = app.help else {
        return;
    };
    let look = app.look_on_top();
    let theme = look.theme;
    let frame = centered(
        screen,
        SIZE.0.min(screen.width.saturating_sub(4)),
        SIZE.1.min(screen.height.saturating_sub(FREE_ROWS)),
    );
    canvas.fill(frame, theme.ground(Hue::Panel));
    let mut canvas = canvas.within(frame);
    let title = ("help", theme.bold(Hue::Blue));
    titled(&mut canvas, frame, &THIN, theme.edge(Hue::Blue), title);
    let mut hits = HelpHits {
        frame,
        cross: cross(&mut canvas, look, frame),
        ..HelpHits::default()
    };
    let rule = frame.x + LIST_WIDTH;
    for y in frame.y + 1..frame.bottom().saturating_sub(1) {
        canvas.put(rule, y, "│", theme.fg(Hue::Line));
    }

    // The buttons are in the last row, and the link is above them.
    let foot = Rect {
        x: frame.x + 2,
        y: frame.bottom().saturating_sub(2),
        width: frame.width.saturating_sub(4),
        height: 1,
    };
    let text = Rect {
        x: rule + 2,
        width: frame.right().saturating_sub(rule + 4),
        ..foot
    };
    let url = topic.url();
    let url = in_two(&url, usize::from(text.width));
    let link_height = u16::try_from(url.len()).unwrap_or(0);
    hits.link = Rect {
        y: foot.y.saturating_sub(1 + link_height),
        height: link_height,
        ..text
    };
    // An empty row is at the top if there is room for it.
    let top = frame.y + 1 + u16::from(frame.height == SIZE.1);
    let body = Rect {
        x: frame.x + 1,
        y: top,
        width: frame.width.saturating_sub(2),
        height: hits.link.y.saturating_sub(top + 1),
    };

    let list = Rect {
        width: LIST_WIDTH - 2,
        height: foot.y.saturating_sub(top),
        ..body
    };
    topics(&mut canvas, look, list, topic, &mut hits);
    let text = Rect {
        y: body.y,
        height: body.height,
        ..text
    };
    if !meanings(&mut canvas, theme, text, topic) {
        edge_hint(&mut canvas, frame, "a larger window shows more", theme);
    }

    let mut link = theme.fg(Hue::Blue).add_modifier(Modifier::UNDERLINED);
    if look.is_over(hits.link) {
        link = link.add_modifier(Modifier::BOLD);
    }
    for (line, y) in url.iter().zip(hits.link.y..) {
        canvas.put(text.x, y, line, link);
    }
    let all = [
        Button::new(KeyCode::Enter, "enter", "read more").filled(Hue::Blue),
        Button::new(KeyCode::Esc, "esc", "close"),
    ];
    let used = buttons(&mut canvas, look, foot, &all, &mut app.hits.buttons);
    let hint = "j k  topic";
    if used + columns(hint) < foot.width {
        canvas.put(foot.x + used + 1, foot.y, hint, theme.fg(Hue::Dim));
    }
    app.hits.help = Some(hits);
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
fn topics(canvas: &mut Canvas<'_>, look: Look, area: Rect, shown: Topic, hits: &mut HelpHits) {
    let theme = look.theme;
    for (topic, y) in Topic::ALL.into_iter().zip(area.y..area.bottom()) {
        let row = Rect {
            y,
            height: 1,
            ..area
        };
        row_ground(canvas, look, row, topic == shown);
        let style = if topic == shown {
            theme.bold(Hue::Blue)
        } else {
            theme.fg(Hue::Text)
        };
        canvas.put(row.x + 1, y, topic.page().title, style);
        hits.topics.push((row, topic));
    }
}

/// What the words, the marks, and the keys of `topic` mean. Returns whether `area` has
/// room for all of it.
fn meanings(canvas: &mut Canvas<'_>, theme: Theme, area: Rect, topic: Topic) -> bool {
    let mut canvas = canvas.within(area);
    let room = usize::from(area.width.saturating_sub(TEXT_AT));
    let mut y = area.y;
    for (at, group) in topic.page().groups.iter().enumerate() {
        y += u16::from(at > 0);
        for meaning in *group {
            canvas.put(area.x, y, meaning.term, theme.bold(meaning.hue));
            for line in wrap_words(meaning.text, room, usize::from(area.height)) {
                canvas.put(area.x + TEXT_AT, y, &line, theme.fg(Hue::Text));
                y += 1;
            }
        }
    }
    y <= area.bottom()
}
