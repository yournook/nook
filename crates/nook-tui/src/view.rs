//! Drawing the whole screen: the head, the board or the list, the area under
//! the board, and the bottom line.

use std::time::SystemTime;

use nook_core::subscription::TaskOverview;
use nook_core::task::TaskId;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::{App, Board, Bottom, Group, Hits, Layout, LeaveKey, Link};
use crate::canvas::{Canvas, THIN};
use crate::card::{self, CARD_HEIGHT, age, mark, mark_style, reason, title};
use crate::details::Pane;
use crate::dialog;
use crate::field::Field;
use crate::text::{fit, width, wrap};

/// How tall the area under the board is, with its border.
const DETAIL_HEIGHT: u16 = 8;

/// How wide the folded column of the queued tasks is: its heading.
const FOLDED_WIDTH: u16 = 8;

/// The space between two columns.
const GAP: u16 = 1;

/// How the width that is left is shared among the columns.
const WEIGHTS: [u16; 4] = [4, 5, 6, 4];

/// The width of the label before a line of the box under the board.
const LABEL: usize = 8;

/// The rows above the body: the head and the line under it.
const TOP: u16 = 2;

/// Draws the screen, and notes where things are for the mouse.
pub(crate) fn draw(app: &mut App, now: SystemTime, frame: &mut Frame<'_>) {
    let area = frame.area();
    app.hits = Hits::default();
    app.layout = Layout::for_width(area.width);
    let board = app.board();
    let mut canvas = Canvas::new(frame.buffer_mut());
    head(app, &board, &mut canvas, area);
    let body = Rect {
        x: area.x,
        y: area.y + TOP.min(area.height),
        width: area.width,
        height: area.height.saturating_sub(TOP + 1),
    };
    if board.is_empty() {
        empty(app, &mut canvas, body);
    } else {
        match app.layout {
            Layout::Columns => columns(app, &board, now, &mut canvas, body),
            Layout::List => list(app, &board, now, &mut canvas, body),
        }
    }
    let above_the_bottom = Rect {
        height: area.height.saturating_sub(1),
        ..area
    };
    dialog::draw(app, now, &mut canvas, above_the_bottom);
    if area.height > 0 {
        let at = bottom(app, &board, &mut canvas, area);
        if let Some((x, y)) = at {
            frame.set_cursor_position((x, y));
        }
    }
}

fn head(app: &App, board: &Board, canvas: &mut Canvas<'_>, area: Rect) {
    let theme = &app.theme;
    let need = board.column(Group::NeedsYou).len();
    let running = board.column(Group::Working).len();
    let queued = board.column(Group::Queued).len();
    let max = app.live.slots().and_then(|slots| slots.max_parallel);
    let mut parts: Vec<(String, Style)> = Vec::new();
    if need > 0 {
        parts.push((format!("{need} need you"), theme.waits));
    }
    parts.push((
        match max {
            Some(max) => format!("{running}/{max} running"),
            None => format!("{running} running"),
        },
        theme.dim,
    ));
    if queued > 0 {
        parts.push((format!("{queued} queued"), theme.dim));
    }
    if board.closed > 0 {
        parts.push((format!("{} closed", board.closed), theme.dim));
    }
    let columns = usize::from(area.width);
    let label_start = width(" nook ");
    // Drop the counts from the right until the name of the project has some room.
    while !parts.is_empty() && columns < label_start + 4 + counts_width(&parts) + 1 {
        parts.pop();
    }
    let counts = counts_width(&parts);
    let label_room = columns.saturating_sub(label_start + counts + usize::from(counts > 0) * 2 + 1);
    canvas.put(area.x, area.y, &fit(" nook ", columns), theme.chosen);
    canvas.put(
        area.x + u16::try_from(label_start).unwrap_or(0),
        area.y,
        &fit(&app.label, label_room),
        theme.normal,
    );
    let mut x = u16::try_from(columns.saturating_sub(counts + 1)).unwrap_or(0);
    for (index, (text, style)) in parts.iter().enumerate() {
        if index > 0 {
            x += 2;
        }
        x += canvas.put(area.x + x, area.y, text, *style);
    }

    let notice = match &app.link {
        Link::Connecting | Link::Live => None,
        Link::Lost(reason) => Some(format!(
            " Connection lost: {reason}. Tasks may be out of date."
        )),
        Link::OtherVersion => Some(
            " nook was updated and the daemon runs another version. Open nook again. \
             The tasks may be out of date."
                .to_owned(),
        ),
    };
    if let Some(notice) = notice {
        canvas.put(area.x, area.y + 1, &fit(&notice, columns), theme.bad);
    }
}

fn counts_width(parts: &[(String, Style)]) -> usize {
    parts.iter().map(|(text, _)| width(text)).sum::<usize>() + 2 * parts.len().saturating_sub(1)
}

fn empty(app: &App, canvas: &mut Canvas<'_>, body: Rect) {
    let text = match app.link {
        Link::Connecting => " Connecting to the nook daemon…",
        Link::Live => " No open tasks. Start one with: nook run \"<prompt>\"",
        Link::Lost(_) | Link::OtherVersion => return,
    };
    canvas.put(
        body.x,
        body.y + 1,
        &fit(text, usize::from(body.width)),
        app.theme.dim,
    );
}

/// The widths of the four columns. An empty column of queued tasks folds to its
/// heading.
fn column_widths(total: u16, folded: bool) -> [u16; 4] {
    let (first, others): (u16, &[u16]) = if folded {
        (FOLDED_WIDTH, &WEIGHTS[1..])
    } else {
        (0, &WEIGHTS)
    };
    let gaps = GAP * 3;
    let free = total.saturating_sub(gaps + first);
    let sum: u16 = others.iter().sum();
    let mut widths: Vec<u16> = others.iter().map(|weight| free * weight / sum).collect();
    let mut left = free - widths.iter().sum::<u16>();
    for width in &mut widths {
        if left == 0 {
            break;
        }
        *width += 1;
        left -= 1;
    }
    if folded {
        widths.insert(0, first);
    }
    [widths[0], widths[1], widths[2], widths[3]]
}

fn columns(app: &mut App, board: &Board, now: SystemTime, canvas: &mut Canvas<'_>, body: Rect) {
    let folded = board.column(Group::Queued).is_empty();
    let widths = column_widths(body.width, folded);
    let cards_room = body.height.saturating_sub(2);
    let detail = app.selected_task().is_some() && cards_room >= DETAIL_HEIGHT + CARD_HEIGHT;
    let cards_height = if detail {
        cards_room - DETAIL_HEIGHT
    } else {
        cards_room
    };
    let mut x = body.x;
    for (group, width) in Group::COLUMNS.into_iter().zip(widths) {
        let column = Rect {
            x,
            y: body.y,
            width,
            height: 2 + cards_height,
        };
        draw_column(app, board, group, now, canvas, column);
        x = x.saturating_add(width + GAP);
    }
    if detail && let Some(overview) = app.selected_task() {
        let area = Rect {
            x: body.x,
            y: body.y + 2 + cards_height,
            width: body.width,
            height: DETAIL_HEIGHT,
        };
        detail_box(app, overview, now, canvas, area);
    }
}

fn draw_column(
    app: &mut App,
    board: &Board,
    group: Group,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    column: Rect,
) {
    let theme = app.theme;
    let ids = board.column(group);
    let mut canvas = canvas.within(column);
    let heading_style = match group {
        Group::NeedsYou if !ids.is_empty() => theme.waits,
        Group::Queued | Group::Working | Group::NeedsYou | Group::Ready => theme.chosen,
    };
    let count = ids.len().to_string();
    if ids.is_empty() && group == Group::Queued {
        canvas.put(
            column.x,
            column.y,
            &format!("{} 0", group.title()),
            theme.dim,
        );
        canvas.repeat(column.x, column.y + 1, "─", column.width, theme.border);
        return;
    }
    canvas.put(
        column.x + 1,
        column.y,
        &fit(group.title(), usize::from(column.width).saturating_sub(2)),
        heading_style,
    );
    let count_width = u16::try_from(width(&count)).unwrap_or(0);
    if column.width > count_width + u16::try_from(width(group.title())).unwrap_or(0) + 3 {
        canvas.put(
            column.x + column.width - 1 - count_width,
            column.y,
            &count,
            theme.dim,
        );
    }
    let rule = if group == Group::NeedsYou {
        "━"
    } else {
        "─"
    };
    canvas.repeat(column.x, column.y + 1, rule, column.width, theme.border);
    app.hits.columns.push((column, group));

    let area = Rect {
        y: column.y + 2,
        height: column.height.saturating_sub(2),
        ..column
    };
    let total = ids.len();
    let visible = if total * usize::from(CARD_HEIGHT) <= usize::from(area.height) {
        total
    } else {
        (usize::from(area.height.saturating_sub(1)) / usize::from(CARD_HEIGHT)).max(1)
    };
    let at = app
        .selected
        .and_then(|id| ids.iter().position(|&other| other == id));
    let scroll = &mut app.scroll[group.column()];
    let mut first = (*scroll).min(total.saturating_sub(visible));
    if let Some(at) = at {
        if at < first {
            first = at;
        } else if at >= first + visible {
            first = at + 1 - visible;
        }
    }
    *scroll = first;
    let mut canvas = canvas.within(area);
    for (slot, &id) in ids.iter().skip(first).take(visible).enumerate() {
        let Some(overview) = app.live.task(id) else {
            continue;
        };
        let card_area = Rect {
            y: area.y + u16::try_from(slot).unwrap_or(0) * CARD_HEIGHT,
            height: CARD_HEIGHT,
            ..area
        };
        card::draw(
            &mut canvas,
            card_area,
            overview,
            app.selected == Some(id),
            now,
            &theme,
        );
        app.hits.cards.push((card_area.intersection(area), id));
    }
    let above = first;
    let below = total - first - visible;
    if above + below > 0 {
        let y = area.y + u16::try_from(visible).unwrap_or(0) * CARD_HEIGHT;
        canvas.put(
            area.x,
            y,
            &fit(&more(above, below), usize::from(area.width)),
            theme.dim,
        );
    }
}

/// `↑ 2  ↓ 3 more`
fn more(above: usize, below: usize) -> String {
    let mut parts = Vec::new();
    if above > 0 {
        parts.push(format!("↑ {above}"));
    }
    if below > 0 {
        parts.push(format!("↓ {below}"));
    }
    format!("{} more", parts.join("  "))
}

/// The box under the board with more of the chosen task.
fn detail_box(
    app: &App,
    overview: &TaskOverview,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    area: Rect,
) {
    let theme = &app.theme;
    let mut canvas = canvas.within(area);
    let (x, y, w, h) = (area.x, area.y, area.width, area.height);
    canvas.frame(area, &THIN, theme.border);
    let heading = fit(
        &format!("{} {}", overview.task.id, title(overview)),
        usize::from(w).saturating_sub(6),
    );
    canvas.put(x + 2, y, " ", theme.border);
    let used = canvas.put(x + 3, y, &heading, theme.chosen);
    canvas.put(x + 3 + used, y, " ", theme.border);

    let state = overview.task.state;
    let inner_x = x + 2;
    let inner = usize::from(w).saturating_sub(4);
    let status = format!(
        "{}  {}  {}",
        state.as_str().replace('_', " "),
        age(overview.state_since, now),
        overview.task.branch
    );
    canvas.put(inner_x, y + 1, mark(state), mark_style(theme, state));
    canvas.put(
        inner_x + 2,
        y + 1,
        &fit(&status, inner.saturating_sub(2)),
        theme.normal,
    );

    let text_columns = inner.saturating_sub(LABEL);
    let reason_rows = wrap(&reason(overview), text_columns, 2);
    let rows_left = usize::from(h - 2).saturating_sub(1 + reason_rows.len());
    let asked = overview.prompt.as_deref().unwrap_or("not recorded");
    let asked_rows = wrap(asked, text_columns, rows_left);
    let mut row = y + 2;
    for (label, lines) in [("reason", reason_rows), ("asked", asked_rows)] {
        for (index, line) in lines.iter().enumerate() {
            if index == 0 {
                canvas.put(inner_x, row, label, theme.dim);
            }
            canvas.put(
                inner_x + u16::try_from(LABEL).unwrap_or(0),
                row,
                line,
                theme.normal,
            );
            row += 1;
        }
    }
}

/// A row of the list.
enum Row {
    Heading(Group, usize),
    Task(TaskId),
}

fn list(app: &mut App, board: &Board, now: SystemTime, canvas: &mut Canvas<'_>, body: Rect) {
    let theme = app.theme;
    let mut rows = Vec::new();
    for group in Group::LIST {
        let ids = board.column(group);
        if !ids.is_empty() {
            rows.push(Row::Heading(group, ids.len()));
            rows.extend(ids.iter().map(|&id| Row::Task(id)));
        }
    }
    let total = rows.len();
    let height = usize::from(body.height);
    let visible = if total <= height {
        total
    } else {
        height.saturating_sub(1)
    };
    let at = rows
        .iter()
        .position(|row| matches!(row, Row::Task(id) if app.selected == Some(*id)));
    let mut first = app.list_scroll.min(total.saturating_sub(visible));
    if let Some(at) = at {
        if at < first {
            first = at;
        } else if at >= first + visible {
            first = at + 1 - visible;
        }
        // The heading of the group goes with its first task.
        if first > 0 && at == first && matches!(rows[first - 1], Row::Heading(..)) {
            first -= 1;
        }
    }
    app.list_scroll = first;
    app.hits.list = Some(body);

    let ids_width = app
        .live
        .tasks()
        .map(|overview| overview.task.id.to_string().len())
        .max()
        .unwrap_or(1);
    let ages: Vec<String> = app
        .live
        .tasks()
        .map(|overview| age(overview.state_since, now))
        .collect();
    let age_width = ages.iter().map(|age| width(age)).max().unwrap_or(2);
    let mut canvas = canvas.within(body);
    for (slot, row) in rows.iter().skip(first).take(visible).enumerate() {
        let y = body.y + u16::try_from(slot).unwrap_or(0);
        match row {
            Row::Heading(group, count) => {
                let style = if *group == Group::NeedsYou {
                    theme.waits
                } else {
                    theme.chosen
                };
                let title = fit(group.title(), usize::from(body.width).saturating_sub(1));
                let used = canvas.put(body.x + 1, y, &title, style);
                canvas.put(body.x + 2 + used, y, &count.to_string(), theme.dim);
            }
            Row::Task(id) => {
                let Some(overview) = app.live.task(*id) else {
                    continue;
                };
                let chosen = app.selected == Some(*id);
                let row_area = Rect {
                    y,
                    height: 1,
                    ..body
                };
                task_row(
                    &mut canvas,
                    row_area,
                    overview,
                    chosen,
                    (ids_width, age_width),
                    now,
                    &theme,
                );
                app.hits.cards.push((row_area, *id));
            }
        }
    }
    let above = rows[..first]
        .iter()
        .filter(|row| matches!(row, Row::Task(_)))
        .count();
    let below = rows[(first + visible).min(total)..]
        .iter()
        .filter(|row| matches!(row, Row::Task(_)))
        .count();
    if visible < total {
        let y = body.y + u16::try_from(visible).unwrap_or(0);
        canvas.put(
            body.x + 1,
            y,
            &fit(&more(above, below), usize::from(body.width)),
            theme.dim,
        );
    }
}

fn task_row(
    canvas: &mut Canvas<'_>,
    area: Rect,
    overview: &TaskOverview,
    chosen: bool,
    (id_width, age_width): (usize, usize),
    now: SystemTime,
    theme: &crate::theme::Theme,
) {
    let state = overview.task.state;
    let columns = usize::from(area.width);
    let (x, y) = (area.x, area.y);
    if chosen {
        canvas.put(x, y, "▌", theme.bar);
    }
    canvas.put(x + 1, y, mark(state), mark_style(theme, state));
    let id = format!("{:>id_width$}", overview.task.id);
    canvas.put(x + 3, y, &id, theme.dim);
    let after_id = 5 + id_width;
    let rest = columns.saturating_sub(after_id);
    let right = if rest >= age_width + 5 {
        age_width + 1
    } else {
        0
    };
    let room = rest - right;
    let (title_width, reason_width) = if room >= 30 {
        let title_width = (room - 1) * 10 / 21;
        (title_width, room - 1 - title_width)
    } else {
        (room, 0)
    };
    let title_style = if chosen { theme.chosen } else { theme.normal };
    let text_x = x + u16::try_from(after_id).unwrap_or(0);
    canvas.put(text_x, y, &fit(title(overview), title_width), title_style);
    if reason_width > 0 {
        let at = text_x + u16::try_from(title_width + 1).unwrap_or(0);
        canvas.put(at, y, &fit(&reason(overview), reason_width), theme.normal);
    }
    if right > 0 {
        let age = format!("{:>age_width$}", age_of(overview, now));
        let at = x + u16::try_from(columns - age_width).unwrap_or(0);
        canvas.put(at, y, &age, theme.dim);
    }
}

fn age_of(overview: &TaskOverview, now: SystemTime) -> String {
    age(overview.state_since, now)
}

/// The keys that work now, with what they do.
fn keys_of(app: &App, board: &Board) -> Vec<(&'static str, &'static str)> {
    let mut keys = Vec::new();
    let needs_you = board.column(Group::NeedsYou);
    if let Some(details) = &app.details {
        match details.pane {
            Pane::List => keys.extend([("j k", "move"), ("l", "to the text")]),
            Pane::Text => keys.extend([("j k", "scroll"), ("h", "to the list")]),
        }
        if details.has_other_stream() {
            let other = if details.shows_stderr() {
                "stdout"
            } else {
                "stderr"
            };
            keys.push(("e", other));
        }
        if needs_you.iter().any(|&id| id != details.task) {
            keys.push(("tab", "next task"));
        }
        keys.extend([("q", "back"), ("ctrl+d ctrl+u", "scroll")]);
        keys.push(("g G", "first, last"));
        return keys;
    }
    if !board.is_empty() {
        keys.push((
            match app.layout {
                Layout::Columns => "h j k l",
                Layout::List => "j k",
            },
            "move",
        ));
        keys.push(("enter", "open"));
        if !needs_you.is_empty() {
            keys.push(("tab", "next that needs you"));
        }
        keys.push(("/", "find"));
        if app.search.is_some() {
            keys.push(("n N", "next match"));
        }
    }
    keys.push(("q", "leave"));
    keys
}

/// Draws the bottom line. Returns where the cursor belongs, if a field is open.
fn bottom(app: &mut App, board: &Board, canvas: &mut Canvas<'_>, area: Rect) -> Option<(u16, u16)> {
    let theme = &app.theme;
    let y = area.y + area.height - 1;
    let columns = usize::from(area.width);
    let field = |canvas: &mut Canvas<'_>, prefix: &str, field: &mut Field| {
        let start = 1 + canvas.put(area.x + 1, y, prefix, theme.dim);
        let row = Rect {
            x: area.x + start,
            y,
            width: area.width.saturating_sub(start),
            height: 1,
        };
        field.draw(canvas, row, theme)
    };
    match &mut app.bottom {
        Bottom::Keys => {
            let keys = keys_of(app, board);
            let mut x = area.x + 1;
            for (key, meaning) in keys {
                let room = (area.x + area.width).saturating_sub(x);
                x += canvas.put(x, y, &fit(key, usize::from(room)), theme.normal);
                x += 1;
                let room = (area.x + area.width).saturating_sub(x);
                x += canvas.put(x, y, &fit(meaning, usize::from(room)), theme.dim);
                x += 3;
            }
            None
        }
        Bottom::Message(message) => {
            canvas.put(
                area.x + 1,
                y,
                &fit(message, columns.saturating_sub(1)),
                theme.normal,
            );
            None
        }
        Bottom::Leave(key) => {
            let name = match key {
                LeaveKey::Q => "q",
                LeaveKey::CtrlC => "ctrl+c",
            };
            let question = format!("Press {name} again to leave nook. The tasks keep running.");
            canvas.put(
                area.x + 1,
                y,
                &fit(&question, columns.saturating_sub(1)),
                theme.waits,
            );
            None
        }
        Bottom::Find(text) => field(canvas, "/", text),
        Bottom::Command(text) => field(canvas, ":", text),
    }
}

#[cfg(test)]
mod tests {
    use nook_core::event::CheckStarted;
    use nook_core::protocol::Response;
    use nook_core::subscription::TaskOverview;
    use nook_core::task::TaskState;

    use crate::app::{App, Update};
    use crate::fixtures::{app, render, task, text, verifying};
    use crate::theme::Scheme;

    fn lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
        text(&render(app, width, height))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_head_counts_what_needs_the_user_what_runs_what_waits_and_what_is_closed() {
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Queued, "waits", 1),
                task(2, TaskState::Running, "started", 1),
                task(3, TaskState::Failed, "failed", 1),
                task(4, TaskState::Error, "error", 1),
                task(5, TaskState::Cleaned, "removed", 1),
                task(6, TaskState::Cleaned, "removed", 1),
            ],
        );

        let head = lines(&mut app, 100, 30).remove(0);

        assert!(
            head.ends_with("2 need you  1/4 running  1 queued  2 closed"),
            "{head:?}"
        );
        assert!(head.starts_with(" nook app"), "{head:?}");
    }

    #[test]
    fn the_head_leaves_out_what_is_zero_but_not_the_running_and_says_4_running_without_a_limit() {
        let mut app = App::new("app", Scheme::Plain);
        app.daemon(Update::Message(Response::Snapshot {
            seq: 1,
            tasks: vec![task(1, TaskState::Passed, "ok", 1)],
        }));

        let head = lines(&mut app, 100, 30).remove(0);

        assert!(head.ends_with("0 running"), "{head:?}");
        assert!(!head.contains("need you"), "{head:?}");
        assert!(!head.contains("queued"), "{head:?}");
        assert!(!head.contains("closed"), "{head:?}");

        let mut working = App::new("app", Scheme::Plain);
        working.daemon(Update::Message(Response::Snapshot {
            seq: 1,
            tasks: vec![
                task(1, TaskState::Running, "started", 1),
                task(2, TaskState::Preparing, "started", 1),
                task(3, TaskState::Verifying, "started", 1),
                task(4, TaskState::Running, "started", 1),
            ],
        }));
        let head = lines(&mut working, 100, 30).remove(0);
        assert!(head.ends_with("4 running"), "{head:?}");
    }

    #[test]
    fn a_lost_connection_is_told_with_its_reason_and_that_the_tasks_may_be_out_of_date() {
        let mut app = app(
            Scheme::Plain,
            vec![task(1, TaskState::Running, "started", 1)],
        );
        assert_eq!(lines(&mut app, 100, 30)[1], "");

        app.daemon(Update::Lost("the daemon closed the connection".to_owned()));
        let notice = lines(&mut app, 100, 30).remove(1);

        assert!(notice.contains("Connection lost"), "{notice:?}");
        assert!(
            notice.contains("the daemon closed the connection"),
            "{notice:?}"
        );
        assert!(notice.contains("may be out of date"), "{notice:?}");

        app.daemon(Update::Message(Response::Snapshot {
            seq: 2,
            tasks: vec![task(1, TaskState::Running, "started", 1)],
        }));
        assert_eq!(
            lines(&mut app, 100, 30)[1],
            "",
            "a snapshot ends the notice"
        );
    }

    #[test]
    fn another_version_of_the_daemon_says_that_nook_was_updated_and_has_to_be_opened_again() {
        let mut app = app(Scheme::Plain, vec![]);

        app.daemon(Update::OtherVersion);
        let notice = lines(&mut app, 100, 30).remove(1);

        assert!(notice.contains("nook was updated"), "{notice:?}");
        assert!(notice.contains("Open nook again"), "{notice:?}");
    }

    #[test]
    fn before_the_first_snapshot_the_board_says_it_connects_and_not_that_there_is_no_task() {
        let mut app = App::new("app", Scheme::Plain);

        let screen = lines(&mut app, 100, 10).join("\n");

        assert!(screen.contains("Connecting"), "{screen}");
        assert!(!screen.contains("No open tasks"), "{screen}");
    }

    #[test]
    fn with_no_task_the_board_says_how_to_start_one() {
        let mut app = app(Scheme::Plain, vec![]);

        let screen = lines(&mut app, 100, 10).join("\n");

        assert!(
            screen.contains("No open tasks. Start one with: nook run \"<prompt>\""),
            "{screen}"
        );
    }

    #[test]
    fn the_bottom_line_shows_only_the_keys_that_work_now() {
        let bottom = |app: &mut App, width| lines(app, width, 24).pop().unwrap();

        let mut empty = app(Scheme::Plain, vec![]);
        assert_eq!(bottom(&mut empty, 100).trim(), "q leave");

        let mut none_need_you = app(Scheme::Plain, vec![task(1, TaskState::Running, "", 1)]);
        let line = bottom(&mut none_need_you, 100);
        assert!(line.contains("h j k l move"), "{line:?}");
        assert!(line.contains("/ find"), "{line:?}");
        assert!(!line.contains("tab"), "{line:?}");

        let mut needs_you = app(Scheme::Plain, vec![task(1, TaskState::Failed, "", 1)]);
        let line = bottom(&mut needs_you, 100);
        assert!(line.contains("tab next that needs you"), "{line:?}");

        let list = bottom(&mut needs_you, 80);
        assert!(list.contains("j k move"), "{list:?}");
        assert!(!list.contains("h j k l"), "{list:?}");
    }

    #[test]
    fn the_chosen_card_has_a_thick_border_and_the_others_a_thin_one() {
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Failed, "a", 1),
                task(2, TaskState::Failed, "b", 1),
            ],
        );

        let screen = lines(&mut app, 100, 30).join("\n");

        assert_eq!(screen.matches('┏').count(), 1, "{screen}");
        assert_eq!(
            screen.matches('╭').count(),
            1 + 1,
            "the detail box has one too"
        );
    }

    #[test]
    fn the_box_under_the_board_shows_the_whole_reason_and_what_was_asked() {
        let mut chosen = task(9, TaskState::Failed, "gate lint failed: exit code 101", 90);
        chosen.prompt = Some("Add rate limiting\nto the login endpoint".to_owned());
        let mut app = app(Scheme::Plain, vec![chosen]);

        let screen = lines(&mut app, 100, 30);

        let text = screen.join("\n");
        assert!(text.contains("9 Add rate limiting"), "{text}");
        assert!(text.contains("failed  1m  nook/9"), "{text}");
        assert!(
            text.contains("reason  gate lint failed: exit code 101"),
            "{text}"
        );
        assert!(
            text.contains("asked   Add rate limiting to the login endpoint"),
            "{text}"
        );
    }

    #[test]
    fn the_box_is_left_out_when_the_height_has_no_room_for_it_and_one_card() {
        let tasks = vec![task(1, TaskState::Failed, "a", 1)];
        let mut app = app(Scheme::Plain, tasks);
        let mut with_box = |height| lines(&mut app, 100, height).join("\n").contains("reason ");

        // The head and the bottom line, the heading of a column, the card, and
        // the box with its border.
        assert!(with_box(3 + 2 + 4 + 8));
        assert!(!with_box(3 + 2 + 4 + 8 - 1));
        assert!(!with_box(10));
    }

    #[test]
    fn a_column_that_does_not_fit_counts_the_cards_above_and_below() {
        let tasks: Vec<TaskOverview> = (1..=12)
            .map(|id| task(id, TaskState::Failed, "a", 1))
            .collect();
        let mut app = app(Scheme::Plain, tasks);
        render(&mut app, 100, 24);

        let screen = lines(&mut app, 100, 24).join("\n");
        assert!(screen.contains("↓ 10 more"), "{screen}");

        for _ in 0..11 {
            app.step(1);
        }
        let screen = lines(&mut app, 100, 24).join("\n");
        assert!(screen.contains("↑ 10 more"), "{screen}");
        assert!(!screen.contains('↓'), "{screen}");
        assert!(
            screen.contains("┏━ ✗ 1 "),
            "the chosen card is in view: {screen}"
        );
    }

    #[test]
    fn an_empty_queue_folds_to_its_heading_and_the_others_get_its_room() {
        let mut with_queue = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Queued, "waits", 1),
                task(2, TaskState::Failed, "f", 1),
            ],
        );
        let mut without = app(Scheme::Plain, vec![task(2, TaskState::Failed, "f", 1)]);

        let wide = lines(&mut with_queue, 100, 30);
        let folded = lines(&mut without, 100, 30);

        assert!(folded[2].starts_with("Queued 0 "), "{:?}", folded[2]);
        let rule = |line: &str| line.chars().filter(|&char| char == '━').count();
        assert!(rule(&folded[3]) > rule(&wide[3]));
    }

    /// Text that tries to change the screen, and text that is hard to measure.
    fn hostile() -> Vec<TaskOverview> {
        let escapes = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{85}\u{9b}31m";
        let wide = "検索結果を新しい順に並べ替える 👨\u{200d}👩\u{200d}👧 ที่นี่ हिन्दी e\u{301}";
        let huge = "x".repeat(1 << 20);
        let states = [
            TaskState::Queued,
            TaskState::Preparing,
            TaskState::Running,
            TaskState::Verifying,
            TaskState::Passed,
            TaskState::Failed,
            TaskState::Error,
            TaskState::NeedsReview,
            TaskState::Error,
            TaskState::Passed,
        ];
        let prompts = [escapes, wide, &huge, "\n\n", escapes];
        states
            .into_iter()
            .enumerate()
            .map(|(index, state)| {
                let mut overview = task(
                    u64::try_from(index).unwrap() + 1,
                    state,
                    [escapes, wide, &huge][index % 3],
                    index as u64 * 4000,
                );
                overview.prompt = Some(prompts[index % prompts.len()].to_owned());
                overview.task.branch = escapes.to_owned();
                if state == TaskState::Verifying {
                    overview.running_check = Some(CheckStarted {
                        name: escapes.to_owned(),
                        number: 1,
                        total: 2,
                    });
                }
                overview
            })
            .collect()
    }

    fn controls(char: char) -> bool {
        char.is_control()
            || matches!(
                char,
                '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
    }

    #[test]
    fn escape_sequences_direction_overrides_and_wide_characters_cannot_break_the_screen() {
        let mut cards_checked = 0;
        for width in 1..=140 {
            for height in [1, 2, 3, 6, 12, 24, 40] {
                let mut app = app(Scheme::Dark, hostile());
                let buffer = render(&mut app, width, height);

                for y in 0..height {
                    for x in 0..width {
                        let symbol = buffer[(x, y)].symbol();
                        assert!(
                            !symbol.chars().any(controls),
                            "{width}x{height}: {symbol:?} at {x},{y}"
                        );
                    }
                }
                for &(area, id) in &app.hits.cards {
                    if app.layout != crate::app::Layout::Columns || area.height != 4 {
                        continue;
                    }
                    cards_checked += 1;
                    let at = |x, y| buffer[(x, y)].symbol().to_owned();
                    let (left, right) = (area.x, area.x + area.width - 1);
                    let (top, bottom) = (area.y, area.y + 3);
                    let chosen = app.selected == Some(id);
                    let (corners, side) = if chosen {
                        (["┏", "┓", "┗", "┛"], "┃")
                    } else {
                        (["╭", "╮", "╰", "╯"], "│")
                    };
                    let found = [
                        at(left, top),
                        at(right, top),
                        at(left, bottom),
                        at(right, bottom),
                    ];
                    assert_eq!(found, corners, "{width}x{height}: corners of task {id}");
                    for row in [top + 1, top + 2] {
                        assert_eq!(
                            [at(left, row), at(right, row)],
                            [side, side],
                            "{width}x{height}: sides of task {id}"
                        );
                    }
                }
            }
        }
        assert!(cards_checked > 500, "{cards_checked}");
    }

    #[test]
    fn a_row_drawn_over_wide_characters_leaves_nothing_of_them_on_the_terminal() {
        let size = std::num::NonZeroU16::new;
        let mut screen = vt100::Parser::new(size(24).unwrap(), size(80).unwrap(), 0);
        let wide = |id, seconds| {
            let mut overview = task(id, TaskState::Passed, "ok", seconds);
            overview.prompt = Some("検索結果を新しい順に並べ替える".to_owned());
            overview
        };
        let narrow = |id, seconds| {
            let mut overview = task(id, TaskState::Passed, "ok", seconds);
            overview.prompt = Some("a b c d e f g h i j k l m n o p".to_owned());
            overview
        };
        let options = ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
        };
        let backend = ratatui::backend::CrosstermBackend::new(&mut screen);
        let mut terminal = ratatui::Terminal::with_options(backend, options).unwrap();
        let mut expected = String::new();
        for tasks in [
            vec![wide(1, 1), narrow(2, 1)],
            vec![narrow(1, 1), wide(2, 1)],
            vec![narrow(1, 1), narrow(2, 1)],
        ] {
            let mut app = app(Scheme::Dark, tasks);
            terminal
                .draw(|frame| super::draw(&mut app, crate::fixtures::now(), frame))
                .unwrap();
            expected = text(&render(&mut app, 80, 24));
        }
        drop(terminal);

        let shown: Vec<String> = screen
            .screen()
            .rows(0, 80)
            .map(|row| row.trim_end().to_owned())
            .collect();
        assert_eq!(shown.join("\n"), expected);
    }

    #[test]
    fn the_list_cuts_what_does_not_fit_on_its_row() {
        let mut app = app(Scheme::Plain, hostile());

        for line in lines(&mut app, 60, 30) {
            assert!(crate::text::width(&line) <= 60, "{line:?}");
        }
    }

    #[test]
    fn the_verifying_card_names_the_gate_that_runs() {
        let mut app = app(Scheme::Plain, vec![verifying(3, (2, 4, "lint"), 5)]);

        let screen = lines(&mut app, 100, 30).join("\n");

        assert!(screen.contains("gate 2 of 4: lint"), "{screen}");
    }
}
