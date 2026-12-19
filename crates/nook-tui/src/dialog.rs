//! Drawing the details of a task, as a dialog over the board.

use std::time::SystemTime;

use nook_core::subscription::TaskOverview;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;

use crate::app::{App, Group, Layout, Link};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::{Progress, age, mark, mark_style, title};
use crate::details::{Details, Item, Looked, Pane, Status, TextState, Tone};
use crate::doc::LineKind;
use crate::text::{fit, fit_end, width, wrap};
use crate::theme::Theme;

/// What closes the dialog.
const CROSS: &str = " ✕ ";

/// Where the parts of the dialog were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct DialogHits {
    pub(crate) frame: Rect,
    pub(crate) cross: Rect,
    pub(crate) list: Rect,
    pub(crate) text: Rect,
    /// The rows of the items, with the place of the item among all of them.
    pub(crate) items: Vec<(Rect, usize)>,
}

impl DialogHits {
    pub(crate) fn item(&self, position: Position) -> Option<usize> {
        let mut items = self.items.iter();
        items
            .find(|(area, _)| area.contains(position))
            .map(|&(_, at)| at)
    }
}

pub(crate) fn tone(theme: &Theme, tone: Tone) -> Style {
    match tone {
        Tone::Dim => theme.dim,
        Tone::Waits => theme.waits,
        Tone::Bad => theme.bad,
        Tone::Good => theme.good,
        Tone::Busy => theme.busy,
    }
}

/// Draws the details of `app` over `screen`, which is everything but the bottom
/// line. Draws nothing if no details are open.
pub(crate) fn draw(app: &mut App, now: SystemTime, canvas: &mut Canvas<'_>, screen: Rect) {
    let theme = app.theme;
    let board = app.board();
    let narrow = app.layout == Layout::List;
    let Some(details) = &mut app.details else {
        return;
    };
    let Some(overview) = app.live.task(details.task) else {
        return;
    };
    canvas.fade(screen, theme.dim);
    // The notice under the head stays in view.
    let notice = !matches!(app.link, Link::Connecting | Link::Live);
    let (left, top) = match (narrow, notice) {
        (true, false) => (1, 1),
        (true, true) => (1, 2),
        (false, _) => (4, 2),
    };
    let bottom = u16::from(!narrow);
    let frame = Rect {
        x: screen.x + left,
        y: screen.y + top,
        width: screen.width.saturating_sub(2 * left),
        height: screen.height.saturating_sub(top + bottom),
    };
    if frame.width < 4 || frame.height < 4 {
        return;
    }
    let mut hits = DialogHits {
        frame,
        ..DialogHits::default()
    };
    canvas.clear(frame);
    let mut canvas = canvas.within(frame);
    let edge = mark_style(&theme, overview.task.state);
    canvas.frame(frame, &THICK, edge);

    let waiting = board.column(Group::NeedsYou);
    let place = match waiting.iter().position(|&id| id == overview.task.id) {
        Some(at) => format!("{} of {}", at + 1, waiting.len()),
        None => mark(overview.task.state).to_owned(),
    };
    hits.cross = top_line(&mut canvas, frame, overview, &place, now, &theme);

    let inner = Rect {
        x: frame.x + 1,
        y: frame.y + 1,
        width: frame.width - 2,
        height: frame.height - 2,
    };
    let columns = usize::from(inner.width).saturating_sub(2);
    let progress = Progress::of(overview).text(columns);
    canvas.put(inner.x + 1, inner.y, &progress, theme.dim);
    let others_wait = waiting.iter().any(|&id| id != overview.task.id);
    let status = Status::of(overview, details, &app.looked, others_wait);
    let status_area = Rect {
        y: inner.y + 1,
        height: 1,
        ..inner
    };
    status_line(&mut canvas, status_area, &status, &theme);

    let body = Rect {
        y: inner.y + 2,
        height: inner.height.saturating_sub(2),
        ..inner
    };
    let (list, text) = if narrow {
        let height = body.height / 2;
        (
            Rect { height, ..body },
            Rect {
                y: body.y + height,
                height: body.height - height,
                ..body
            },
        )
    } else {
        let width = (body.width * 2 / 5).min(50);
        (
            Rect { width, ..body },
            Rect {
                x: body.x + width + 1,
                width: body.width - width - 1,
                ..body
            },
        )
    };
    (hits.list, hits.text) = (list, text);
    draw_list(&mut canvas, list, details, &app.looked, &theme, &mut hits);
    draw_text(&mut canvas, text, details, &theme);
    app.hits.dialog = Some(hits);
}

/// The title, the number and the age of the task, and the cross. Returns where
/// the cross is.
fn top_line(
    canvas: &mut Canvas<'_>,
    frame: Rect,
    overview: &TaskOverview,
    place: &str,
    now: SystemTime,
    theme: &Theme,
) -> Rect {
    let y = frame.y;
    let cross = Rect {
        x: frame.right().saturating_sub(5).max(frame.x),
        y,
        width: 3,
        height: 1,
    };
    canvas.put(cross.x, y, CROSS, theme.chosen);
    let age = age(overview.state_since, now);
    let right = format!(" task {} · {age} ", overview.task.id);
    let columns = usize::from(frame.width);
    let right_width = width(&right);
    let room = columns.saturating_sub(right_width + 12);
    if room >= 10 {
        let at = cross.x - 1 - u16::try_from(right_width).unwrap_or(0);
        canvas.put(at, y, &right, theme.dim);
    }
    let room = if room >= 10 {
        room
    } else {
        columns.saturating_sub(9)
    };
    if room > 0 {
        let heading = fit(&format!("{place}  {}", title(overview)), room);
        canvas.put(frame.x + 2, y, &format!(" {heading} "), theme.chosen);
    }
    cross
}

fn status_line(canvas: &mut Canvas<'_>, area: Rect, status: &Status, theme: &Theme) {
    let columns = usize::from(area.width).saturating_sub(2);
    let name = format!("{} {}", status.mark, status.name);
    let mut x = area.x + 1;
    let style = tone(theme, status.tone).patch(theme.chosen);
    x += canvas.put(x, area.y, &fit(&name, columns), style);
    let keys: Vec<String> = status
        .keys
        .iter()
        .map(|(key, meaning)| format!("{key} {meaning}"))
        .collect();
    let keys = keys.join("   ");
    let left = columns.saturating_sub(width(&name) + 2);
    // What is the matter is more important than the keys.
    let with_keys = left.checked_sub(width(&keys) + 3);
    let wanted = width(&status.more).min(20);
    let room = with_keys.filter(|&room| !keys.is_empty() && room >= wanted);
    canvas.put(
        x + 2,
        area.y,
        &fit(&status.more, room.unwrap_or(left)),
        theme.normal,
    );
    if room.is_some() {
        let at = area
            .right()
            .saturating_sub(1 + u16::try_from(width(&keys)).unwrap_or(0));
        canvas.put(at, area.y, &keys, theme.dim);
    }
}

/// The heading of a box in its upper edge.
fn box_title(canvas: &mut Canvas<'_>, area: Rect, title: &str, style: Style) {
    let room = usize::from(area.width).saturating_sub(6);
    if room > 0 {
        let title = format!(" {} ", fit_end(title, room));
        canvas.put(area.x + 2, area.y, &title, style);
    }
}

/// A hint at the right end of the lower edge of a box.
fn box_hint(canvas: &mut Canvas<'_>, area: Rect, hint: &str, style: Style) {
    let columns = u16::try_from(width(hint)).unwrap_or(u16::MAX);
    if columns.saturating_add(6) <= area.width {
        let x = area.right() - 4 - columns;
        canvas.put(x, area.bottom() - 1, &format!(" {hint} "), style);
    }
}

fn pane_border(theme: &Theme, has_the_keys: bool) -> Style {
    if has_the_keys {
        theme.chosen
    } else {
        theme.border
    }
}

/// A row of the list.
enum Row<'a> {
    Heading(&'a str, Tone),
    /// The first line of the item at this place.
    Item(usize, &'a Item),
    /// What the item is about.
    About(usize, &'a str),
}

fn draw_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    details: &mut Details,
    looked: &Looked,
    theme: &Theme,
    hits: &mut DialogHits,
) {
    canvas.frame(area, &THIN, pane_border(theme, details.pane == Pane::List));
    box_title(canvas, area, "task", theme.chosen);
    let height = usize::from(area.height).saturating_sub(2);
    let columns = usize::from(area.width).saturating_sub(4);
    if height == 0 || columns < 4 {
        return;
    }
    let chosen = details.at();
    let mut rows = Vec::new();
    let mut at = 0;
    for section in &details.sections {
        rows.push(Row::Heading(&section.title, section.tone));
        for item in &section.items {
            rows.push(Row::Item(at, item));
            rows.extend(item.about.as_deref().map(|about| Row::About(at, about)));
            at += 1;
        }
    }
    let is_chosen = |row: &Row<'_>| match row {
        Row::Heading(..) => false,
        Row::Item(at, _) | Row::About(at, _) => Some(*at) == chosen,
    };
    let mut first = details.scroll.min(rows.len().saturating_sub(height));
    if let (Some(from), Some(to)) = (
        rows.iter().position(is_chosen),
        rows.iter().rposition(is_chosen),
    ) {
        // The heading goes with the first item under it.
        let from = match rows.get(from.wrapping_sub(1)) {
            Some(Row::Heading(..)) => from - 1,
            _ => from,
        };
        first = first.max((to + 1).saturating_sub(height)).min(from);
    }

    let x = area.x + 2;
    for (slot, row) in rows.iter().skip(first).take(height).enumerate() {
        let y = area.y + 1 + u16::try_from(slot).unwrap_or(0);
        let (at, style) = match row {
            Row::Heading(title, heading) => {
                let style = tone(theme, *heading).patch(theme.chosen);
                canvas.put(x, y, &fit(title, columns), style);
                continue;
            }
            Row::Item(at, _) | Row::About(at, _) if chosen == Some(*at) => (*at, theme.chosen),
            Row::Item(at, _) | Row::About(at, _) => (*at, theme.normal),
        };
        let row_area = Rect {
            x: area.x + 1,
            y,
            width: area.width - 2,
            height: 1,
        };
        hits.items.push((row_area, at));
        if chosen == Some(at) {
            canvas.put(area.x + 1, y, "▌", theme.bar);
        }
        match row {
            Row::Heading(..) => {}
            Row::About(_, about) => {
                canvas.put(x + 2, y, &fit_end(about, columns - 2), style);
            }
            Row::Item(_, item) => {
                let mark = match item.signal() {
                    Some(signal) if details.was_looked_at(signal, looked) => Some(("○", Tone::Dim)),
                    Some(_) => Some(("●", Tone::Waits)),
                    None => item.mark,
                };
                item_line(canvas, (x, y, columns), item, mark, style, theme);
            }
        }
    }
    let below = rows.len().saturating_sub(first + height);
    let hint = match (first, below) {
        (0, 0) => String::new(),
        (above, 0) => format!("↑ {above} more"),
        (0, below) => format!("↓ {below} more"),
        (above, below) => format!("↑ {above}  ↓ {below} more"),
    };
    if !hint.is_empty() {
        box_hint(canvas, area, &hint, theme.dim);
    }
    if rows.is_empty() {
        let text = details.failure.as_ref().map_or_else(
            || "Reading the results…".to_owned(),
            |failure| format!("Could not read the results: {failure}"),
        );
        for (line, y) in wrap(&text, columns, height).iter().zip(area.y + 1..) {
            canvas.put(x, y, line, theme.dim);
        }
    }
    details.scroll = first;
}

/// The line of an item from (`x`, `y`) on, with `columns` columns.
fn item_line(
    canvas: &mut Canvas<'_>,
    (x, y, columns): (u16, u16, usize),
    item: &Item,
    mark: Option<(&str, Tone)>,
    style: Style,
    theme: &Theme,
) {
    if let Some((mark, meaning)) = mark {
        canvas.put(x, y, mark, tone(theme, meaning));
    }
    let right = fit(&item.right, columns / 3);
    let used = width(&right);
    let room = columns.saturating_sub(2 + used + usize::from(used > 0) * 2);
    let text = if item.is_path() {
        fit_end(&item.text, room)
    } else {
        fit(&item.text, room)
    };
    canvas.put(x + 2, y, &text, style);
    let at = x + u16::try_from(columns - used).unwrap_or(0);
    canvas.put(at, y, &right, theme.dim);
}

fn line_style(theme: &Theme, kind: LineKind) -> Style {
    match kind {
        LineKind::Plain => theme.normal,
        LineKind::Added => theme.good,
        LineKind::Removed => theme.bad,
        LineKind::Hunk => theme.busy,
        LineKind::File => theme.chosen,
    }
}

fn draw_text(canvas: &mut Canvas<'_>, area: Rect, details: &mut Details, theme: &Theme) {
    canvas.frame(area, &THIN, pane_border(theme, details.pane == Pane::Text));
    let Some(item) = details.current() else {
        return;
    };
    let stderr = details.shows_stderr();
    let stream = match (item.is_log(), stderr) {
        (false, _) => "",
        (true, false) => ", standard output",
        (true, true) => ", standard error",
    };
    box_title(
        canvas,
        area,
        &format!("{}{stream}", item.title),
        theme.chosen,
    );
    let height = usize::from(area.height).saturating_sub(2);
    let columns = usize::from(area.width).saturating_sub(4);
    if height == 0 || columns == 0 {
        return;
    }
    let (x, mut y) = (area.x + 2, area.y + 1);
    let note = item.note.as_deref().unwrap_or_default();
    let note = wrap(note, columns, height / 2);
    for line in &note {
        canvas.put(x, y, line, theme.waits);
        y += 1;
    }
    let height = height - note.len();
    let (is_log, grows) = (item.is_log(), item.grows());

    let said = match details.text() {
        None | Some(TextState::Reading) => "Reading…".to_owned(),
        Some(TextState::Failed(error)) => format!("Could not read it: {error}"),
        Some(TextState::Ready(pagers)) => {
            match (pagers[usize::from(stderr)].doc.is_empty(), is_log, grows) {
                (false, ..) => String::new(),
                (true, true, true) => "Nothing was printed yet.".to_owned(),
                (true, true, false) => "Nothing was printed.".to_owned(),
                (true, false, _) => "Git shows no difference.".to_owned(),
            }
        }
    };
    if !said.is_empty() {
        for (line, y) in wrap(&said, columns, height).iter().zip(y..) {
            canvas.put(x, y, line, theme.dim);
        }
        return;
    }
    let Some(pager) = details.pager() else {
        return;
    };
    let rows = pager.view(columns, height);
    for (row, y) in rows.iter().zip(y..) {
        let style = line_style(theme, pager.doc.line_kind(row.line));
        canvas.put(x, y, &row.text, style);
    }
    let total = pager.doc.len();
    if let (Some(first), Some(last)) = (rows.first(), rows.last())
        && (first.line > 0 || last.line + 1 < total)
    {
        let hint = format!("{}-{} of {total}", first.line + 1, last.line + 1);
        box_hint(canvas, area, &hint, theme.dim);
    }
}
