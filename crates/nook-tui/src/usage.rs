//! How much of the plan of each kind of agent is used: in short in the last row of the
//! board, and in full in a dialog.

use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use nook_core::config::Kind;
use nook_core::protocol::Request;
use nook_core::task::LimitStop;
use nook_core::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::{App, Bottom, Layout};
use crate::asker::{Ask, Then};
use crate::card::age;
use crate::form_view::centered;
use crate::input::LETTER_HINT;
use crate::parts::{Button, Look, columns};
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// What the board says in place of the numbers of Claude Code while there are none. Of
/// another kind it says nothing then.
const NO_NUMBER: &str = "-";

/// The columns of the last row that the usage leaves free at least: an empty one, the
/// button `space keys`, which lists all others, and three empty ones around the usage.
const FREE_COLUMNS: u16 = 16;

/// The columns that the usage leaves free if there is a shorter way to say it, at a reached
/// limit or of several kinds: the buttons up to those that approve and reject a task, and
/// the empty ones around.
const DECISION_COLUMNS: u16 = 52;

/// How wide the dialog is at most.
const WIDTH: u16 = 56;

/// The rows on the screen that the dialog leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// Where the bar of a limit begins in its row, and how wide it is.
const BAR_AT: u16 = 19;
const BAR_WIDTH: u16 = 14;

/// The most rows that a reason takes.
const REASON_ROWS: usize = 4;

/// For how long the name of a day says which one it is.
const DAYS_WITH_NAMES: Duration = Duration::from_hours(6 * 24);

impl App {
    /// Does what `key` does while the dialog is open.
    pub(crate) fn usage_key(&mut self, key: KeyEvent) {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'u') => self.shows_usage = false,
            KeyCode::Char('r') => {
                let then = Then::Tried;
                self.asks.push(Ask::daemon(Request::RefreshUsage, then));
            }
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }
}

/// How long it is until `at`, in its two largest units: `1d8h`, `3h41m`, `12m`.
fn left(at: SystemTime, now: SystemTime) -> String {
    let minutes = at.duration_since(now).map_or(0, |left| left.as_secs() / 60);
    let (hours, days) = (minutes / 60, minutes / (60 * 24));
    match minutes {
        0 => "<1m".to_owned(),
        _ if days > 0 => format!("{days}d{}h", hours % 24),
        _ if hours > 0 => format!("{hours}h{}m", minutes % 60),
        _ => format!("{minutes}m"),
    }
}

/// When `at` is, for a person in `zone`: the time, and before it the day unless that is
/// today.
pub(crate) fn clock(at: SystemTime, now: SystemTime, zone: &TimeZone) -> Option<String> {
    let zoned = |time| Some(Timestamp::try_from(time).ok()?.to_zoned(zone.clone()));
    let (there, here) = (zoned(at)?, zoned(now)?);
    let format = if there.date() == here.date() {
        "%H:%M"
    } else if at < now + DAYS_WITH_NAMES {
        "%a %H:%M"
    } else {
        "%b %-d %H:%M"
    };
    Some(there.strftime(format).to_string())
}

/// How much the board says of one kind of agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    /// The 5 hours and the week, with the time that is left.
    Both,
    /// One limit, with the time that is left.
    One,
    /// Only the share of one limit.
    Share,
}

/// A text of the board, and whether the user should notice it.
type Part = (String, bool);

/// What is said of one limit on the board.
fn in_short(limit: &Limit, now: SystemTime, detail: Detail) -> Part {
    let mark = if limit.is_near { "! " } else { "" };
    let mut text = format!("{mark}{}%", limit.percent);
    if let Some(at) = limit.resets_at
        && detail != Detail::Share
    {
        text += " ";
        text += &left(at, now);
    }
    (text, limit.is_near)
}

/// What the board says of `report`: the 5 hours and the week, or if there is room for
/// only one, the limit that the report marks. They have no names: their order and the
/// time that is left tell them apart. A share from before a reset is not true
/// anymore, so it is left out.
fn parts(report: &Report, now: SystemTime, detail: Detail) -> Vec<Part> {
    let find = |is_it: &dyn Fn(&Limit) -> bool| {
        let mut limits = report.limits.iter();
        limits.find(|limit| is_it(limit) && !limit.is_over(now))
    };
    let both = [LimitKind::FiveHours, LimitKind::Week].into_iter();
    let mut shown: Vec<&Limit> = both
        .filter_map(|kind| find(&|limit| limit.kind == kind))
        .collect();
    if detail != Detail::Both || shown.is_empty() {
        // Without a mark, the first one is better than none.
        let marked = find(&|limit| limit.is_active);
        shown = marked.into_iter().chain(shown).take(1).collect();
    }
    let said = shown.into_iter().map(|it| in_short(it, now, detail));
    said.collect()
}

/// What the daemon knows of the usage of `kind`.
fn usage_of(app: &App, kind: Kind) -> Option<&Usage> {
    let mut usages = app.usage.iter().flatten();
    usages.find(|usage| usage.kind == kind)
}

/// Whether the limit at which an agent stopped still holds. It does not after its end, and if
/// the agent said later that the limit is not even near, or that credits pay now. A share
/// that is only a little too low can be from right before the limit.
pub(crate) fn still_holds(app: &App, stop: &LimitStop) -> bool {
    let numbers = usage_of(app, stop.limit.agent).and_then(|it| it.numbers(app.clock));
    let is_taken_back = numbers.is_some_and(|(at, report)| {
        let mut limits = report.limits.iter();
        let is_free = limits.any(|limit| limit.kind == stop.limit.kind && !limit.is_near);
        at > stop.at && (is_free || report.credits == Some(true))
    });
    stop.limit.ends_at > app.clock && !is_taken_back
}

/// When an agent of `kind` can work again, also for a person, if a limit is reached that
/// stops every agent of the account. A limit of only one model does not. The task that
/// stopped says it before the agent is asked again, whichever project it is of.
fn reached_until(app: &App, kind: Kind) -> Option<(SystemTime, String)> {
    let stops_all = |kind| kind != LimitKind::Other;
    let tasks = app.spaces.iter().flat_map(|space| space.live.tasks());
    let stopped = tasks
        .filter_map(|task| task.stopped_at_limit)
        .filter(|stop| stop.limit.agent == kind)
        .filter(|stop| stops_all(stop.limit.kind) && still_holds(app, stop))
        .map(|stop| stop.limit.ends_at);
    let numbers = usage_of(app, kind).and_then(|it| it.numbers(app.clock));
    let report = numbers.map(|(_, report)| report);
    let told = report
        .filter(|report| report.credits != Some(true))
        .into_iter()
        .flat_map(|report| &report.limits)
        .filter(|limit| stops_all(limit.kind) && limit.percent >= 100 && !limit.is_over(app.clock))
        .filter_map(|limit| limit.resets_at);
    let at = stopped.chain(told).max()?;
    Some((at, clock(at, app.clock, &app.zone)?))
}

/// A kind of agent that a project uses, as far as is known.
struct Used<'a> {
    kind: Kind,
    /// When its agents can work again, if a limit is reached, see [`reached_until`].
    until: Option<(SystemTime, String)>,
    /// What it told, if that is still true.
    report: Option<&'a Report>,
}

/// The kinds of agents that are used, always in the same order.
fn used(app: &App) -> Vec<Used<'_>> {
    let all = Kind::all().filter_map(|kind| {
        let usage = usage_of(app, kind);
        let until = reached_until(app, kind);
        let is_used = until.is_some() || usage.is_some_and(Usage::is_used);
        is_used.then(|| Used {
            kind,
            until,
            report: { usage.and_then(|it| it.numbers(app.clock)) }.map(|(_, report)| report),
        })
    });
    all.collect()
}

impl Used<'_> {
    /// What the board says of it beside other kinds, which can be nothing.
    fn parts(&self, now: SystemTime, detail: Detail) -> Vec<Part> {
        if let Some((at, until)) = &self.until {
            let end = match detail {
                Detail::Both => format!("until {until}"),
                Detail::One | Detail::Share => left(*at, now),
            };
            return vec![(format!("! limit {end}"), true)];
        }
        let mut parts = { self.report }.map_or_else(Vec::new, |it| parts(it, now, detail));
        if parts.is_empty() && self.kind == Kind::of_template() {
            parts.push((NO_NUMBER.to_owned(), false));
        }
        parts
    }

    /// What a row of the board that is `width` wide says if it says nothing of another kind.
    /// `stops_all` is whether no agent can work at a limit of this kind.
    fn parts_alone(&self, app: &App, width: u16, stops_all: bool) -> Vec<Part> {
        let Some((_, until)) = &self.until else {
            // Below the width of the columns, the buttons need the room.
            let detail = if app.layout == Layout::List {
                Detail::One
            } else {
                Detail::Both
            };
            return self.parts(app.clock, detail);
        };
        let long = format!("! limit reached, no agent can work until {until}");
        let long = stops_all.then(|| vec![(long, true)]);
        let shorter = self.parts(app.clock, Detail::Both);
        let mut all = long.into_iter().chain([shorter]);
        all.find(|parts| width_of(&[(self.kind, parts.clone())]) + DECISION_COLUMNS <= width)
            .unwrap_or_else(|| self.parts(app.clock, Detail::One))
    }
}

/// How wide the board says this. Two empty cells are after each name, and three between the
/// parts and between the kinds.
fn width_of(all: &[(Kind, Vec<Part>)]) -> u16 {
    let widths = all.iter().map(|(kind, parts)| {
        let parts = parts.iter().map(|(text, _)| columns(text) + 3);
        columns(kind.program()) + 2 + parts.sum::<u16>()
    });
    widths.sum::<u16>().saturating_sub(3)
}

/// What a row of the board that is `width` wide says of each kind. If there is no room for
/// all of them in any [`Detail`], it is the one that the user should notice most: one at a
/// limit, then one that is near a limit, then the first.
fn on_a_row(app: &App, width: u16) -> Vec<(Kind, Vec<Part>)> {
    let used = used(app);
    let is_only_one = used.len() == 1;
    let says_something = |it: &&Used<'_>| !it.parts(app.clock, Detail::Both).is_empty();
    let shown: Vec<_> = used.iter().filter(says_something).collect();
    if shown.len() > 1 {
        let details = [Detail::Both, Detail::One, Detail::Share].into_iter();
        let mut ways = details.map(|detail| {
            let all = shown.iter();
            all.map(|it| (it.kind, it.parts(app.clock, detail)))
                .collect::<Vec<_>>()
        });
        if let Some(way) = ways.find(|way| width_of(way) + DECISION_COLUMNS <= width) {
            return way;
        }
    }
    let first = shown.into_iter().min_by_key(|it| {
        let parts = it.parts(app.clock, Detail::Both);
        let stands_out = parts.iter().any(|(_, stands_out)| *stands_out);
        (it.until.is_none(), !stands_out)
    });
    let alone = first.map(|it| (it.kind, it.parts_alone(app, width, is_only_one)));
    alone.into_iter().collect()
}

/// Says the usage at the right end of `row`, and takes its place away from the row. At a
/// limit it says until when no agent can work, in place of the numbers. Says nothing if no
/// agent can tell its usage as far as is known, or if the row is too narrow.
pub(crate) fn on_the_board(app: &App, ui: &mut Ui<'_>, row: &mut Rect) {
    let all = on_a_row(app, row.width);
    let width = width_of(&all);
    if all.is_empty() || row.width < width + FREE_COLUMNS {
        return;
    }
    row.take_right(1);
    let mut rest = row.take_right(width);
    row.take_right(1);
    ui.hits.push((rest, Does::Key(KeyCode::Char('u').into())));
    let theme = ui.theme();
    let name = if ui.look.is_over(rest) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Dim)
    };
    for (kind, parts) in &all {
        ui.put_next(&mut rest, kind.program(), name);
        rest.take_left(2);
        for (text, stands_out) in parts {
            let style = if *stands_out {
                theme.bold(Hue::Yellow)
            } else {
                theme.fg(Hue::Dim)
            };
            ui.put_next(&mut rest, text, style);
            rest.take_left(3);
        }
    }
}

/// One row of the dialog.
enum Line<'a> {
    /// The kind of the agent, and at the right how old the numbers are.
    Head(Kind, String),
    Limit(&'a Limit),
    Credits(bool),
    Text(String, Style),
}

/// The title of a failure, and under it the reason.
fn failure<'a>(title: &str, reason: &str, look: Look, room: usize) -> Vec<Line<'a>> {
    let theme = look.theme;
    let rows = wrap_words(reason, room, REASON_ROWS).into_iter();
    let mut all = vec![Line::Text(title.to_owned(), theme.bold(Hue::Red))];
    all.extend(rows.map(|row| Line::Text(row, theme.fg(Hue::Text))));
    all
}

const UNAVAILABLE: &str = "usage unavailable";

/// What the dialog says: a section for each kind that is used, and then which limits are
/// reached.
fn lines(app: &App, look: Look, room: usize) -> Vec<Line<'_>> {
    let theme = look.theme;
    let text = |text: &str| Line::Text(text.to_owned(), theme.fg(Hue::Text));
    let mut all = Vec::new();
    if let Some(usages) = &app.usage {
        for usage in usages.iter().filter(|usage| usage.is_used()) {
            if !all.is_empty() {
                all.push(text(""));
            }
            all.extend(section(usage, app.clock, look, room));
        }
        if all.is_empty() {
            let is_known = usages.iter().all(|usage| usage.answer.is_some());
            all.push(text(if is_known {
                "No agent of your projects can tell its usage."
            } else {
                "Nook looks for an agent that can tell its usage."
            }));
        }
    } else {
        let reason = "The daemon is not connected.";
        all.extend(failure(UNAVAILABLE, reason, look, room));
    }
    // The numbers can be from before the limit.
    let used = used(app);
    for it in &used {
        if let Some((_, until)) = &it.until {
            let who = if used.len() == 1 {
                "No agent".to_owned()
            } else {
                format!("No agent of {}", it.kind.title())
            };
            let text = format!("{who} can work until {until}.");
            all.push(Line::Text(text, theme.bold(Hue::Yellow)));
        }
    }
    all
}

/// What the dialog says of one kind of agent that is used.
fn section(usage: &Usage, now: SystemTime, look: Look, room: usize) -> Vec<Line<'_>> {
    let theme = look.theme;
    let numbers = usage.numbers(now);
    // The numbers have an age of their own if a later try failed.
    let answered = usage.answer.as_ref().map(|answer| answer.at);
    let updated = numbers.map(|(at, _)| at).or(answered);
    let updated = updated.map(|at| format!("updated {} ago", age(at, now)));
    let hint = match updated {
        Some(updated) if usage.asking && numbers.is_some() => format!("{updated}, asking…"),
        _ if usage.asking => "asking…".to_owned(),
        updated => updated.unwrap_or_default(),
    };
    let mut all = vec![Line::Head(usage.kind, hint)];
    if let Some((_, report)) = numbers {
        all.extend(report.limits.iter().map(Line::Limit));
        all.extend(report.credits.map(Line::Credits));
    }
    let Some(Answer { at, finding }) = &usage.answer else {
        let title = usage.kind.title();
        let text = format!("{title} is asked. This can take 2 minutes.");
        all.push(Line::Text(text, theme.fg(Hue::Dim)));
        return all;
    };
    match finding {
        Finding::Unavailable { reason, .. } if numbers.is_some() => {
            all.push(Line::Text(String::new(), theme.fg(Hue::Text)));
            let title = format!("last try failed {} ago", age(*at, now));
            all.extend(failure(&title, reason, look, room));
        }
        Finding::Unavailable { reason, .. } => {
            all.extend(failure(UNAVAILABLE, reason, look, room));
        }
        Finding::Reported(_) if numbers.is_none() => all.push(Line::Text(
            "The last numbers are too old to be true.".to_owned(),
            theme.fg(Hue::Text),
        )),
        Finding::Reported(_) | Finding::NotUsed => {}
    }
    all
}

/// Draws the dialog in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &App, ui: &mut Ui<'_>, screen: Rect) {
    if !app.shows_usage {
        return;
    }
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    let lines = lines(app, ui.look, room);
    // The borders, an empty row, and the buttons.
    let wanted = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let height = wanted
        .saturating_add(4)
        .min(screen.height.saturating_sub(FREE_ROWS));
    let frame = centered(screen, width, height);
    let mut inner = ui.dialog(screen, frame, ("Usage", Hue::Blue));
    let all = [
        Button::new(KeyCode::Char('r'), "r", "refresh"),
        Button::new(KeyCode::Esc, "esc", "close"),
    ];
    ui.buttons(inner.take_bottom(1).inset(), &all);
    inner.take_bottom(1);
    inner.take_left(1);
    if usize::from(inner.height) < lines.len() {
        ui.hint(frame, "a larger window shows more");
    }
    for (line, mut row) in lines.iter().zip(inner.rows()) {
        match line {
            Line::Head(kind, hint) => {
                row.take_right(1);
                ui.put_last(&mut row, hint, dim);
                ui.put(row, kind.program(), theme.bold(Hue::Text));
            }
            Line::Limit(limit) => draw_limit(ui, row, limit, app),
            Line::Credits(are_on) => {
                let mut name = row.take_left(BAR_AT);
                name.take_left(2);
                ui.put(name, "credits", theme.fg(Hue::Text));
                ui.put(row, if *are_on { "on" } else { "off" }, dim);
            }
            Line::Text(text, style) => {
                ui.put(row, text, *style);
            }
        }
    }
}

fn draw_limit(ui: &mut Ui<'_>, mut row: Rect, limit: &Limit, app: &App) {
    let theme = ui.theme();
    let (dim, text) = (theme.fg(Hue::Dim), theme.fg(Hue::Text));
    let mut name = row.take_left(BAR_AT);
    name.take_left(2);
    name.take_right(1);
    ui.put(name, &limit.name, text);
    if limit.is_over(app.clock) {
        ui.put(row, "has reset", dim);
        return;
    }
    let (mark, full, number) = if limit.is_near {
        ("!", theme.fg(Hue::Yellow), theme.bold(Hue::Yellow))
    } else {
        ("", text, text)
    };
    // Only what is not used at all has an empty bar.
    let filled = (limit.percent * u32::from(BAR_WIDTH)).div_ceil(100);
    let filled = u16::try_from(filled).map_or(BAR_WIDTH, |filled| filled.min(BAR_WIDTH));
    let mut bar = row.take_left(BAR_WIDTH);
    ui.put_next(&mut bar, &"▓".repeat(filled.into()), full);
    ui.put(bar, &"░".repeat(bar.width.into()), theme.fg(Hue::Line));
    row.take_left(1);
    let percent = format!("{:>6}", format!("{mark} {}%", limit.percent));
    ui.put_next(&mut row, &percent, number);
    row.take_left(2);
    let resets = limit.resets_at;
    if let Some(time) = resets.and_then(|at| clock(at, app.clock, &app.zone)) {
        ui.put(row, &time, dim);
    }
}

#[cfg(test)]
mod tests {
    use crate::asker::Want;
    use nook_core::protocol::{Request, Response, Snapshot};
    use std::time::Duration;

    use jiff::tz::{TimeZone, offset};
    use nook_core::config::Kind;
    use nook_core::task::{TaskId, TaskState};
    use nook_core::usage::{Finding, Limit, LimitKind, Report, Usage};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;
    use ratatui::style::Modifier;

    use super::{clock, left};
    use crate::app::{App, Bottom, Update};
    use crate::asker::Ask;
    use crate::fixtures::*;
    use crate::theme::Scheme;

    const MINUTE: Duration = Duration::from_mins(1);
    const HOUR: Duration = Duration::from_hours(1);
    const DAY: Duration = Duration::from_hours(24);

    /// Too narrow for the list of projects beside the board.
    const SIZE: (u16, u16) = (110, 34);

    /// A board whose 5 hours and week are used to these shares.
    fn board(shares: [u32; 2]) -> App {
        let tasks = vec![task(1, TaskState::Running, "why", 1)];
        let mut app = app(Scheme::Dark, tasks);
        app.usage = Some(usage(shares));
        app
    }

    /// The last row, and the one above it.
    fn rows(app: &mut App, (width, height): (u16, u16)) -> [String; 2] {
        let screen = text(&render(app, width, height));
        let rows: Vec<&str> = screen.lines().collect();
        [1, 2].map(|from_below| rows[usize::from(height) - from_below].trim().to_owned())
    }

    fn row(app: &mut App, size: (u16, u16)) -> String {
        let [last, _] = rows(app, size);
        last
    }

    /// What the last row says of the usage.
    fn said(app: &mut App, size: (u16, u16)) -> String {
        let row = row(app, size);
        row.find("claude").map_or("", |at| &row[at..]).to_owned()
    }

    /// Where the usage can be clicked.
    fn place(app: &App) -> Rect {
        app.hits.button(KeyCode::Char('u')).unwrap()
    }

    fn screen(app: &mut App, size: (u16, u16)) -> String {
        text(&render(app, size.0, size.1))
    }

    fn click(app: &mut App, (column, row): (u16, u16)) {
        app.event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn no_answer() -> Finding {
        Finding::Unavailable {
            reason: "Claude Code did not answer within 120s.".to_owned(),
            earlier: None,
        }
    }

    fn unavailable() -> Vec<Usage> {
        found(no_answer())
    }

    /// A board of a user who has agents of both kinds.
    fn board_of_both(claude_code: [u32; 2], in_codex: [u32; 2]) -> App {
        let mut app = board(claude_code);
        app.usage = Some(usage_of_both(claude_code, in_codex));
        app
    }

    /// What the last row says after the buttons.
    fn said_of_both(app: &mut App, width: u16) -> String {
        render(app, width, 24);
        let place = place(app);
        let buffer = render(app, width, 24);
        let cells = (place.x..place.right()).map(|x| buffer[(x, 23)].symbol());
        cells.collect()
    }

    #[test]
    fn two_kinds_are_side_by_side_in_fewer_words_the_narrower_the_row_is() {
        for (width, expected) in [
            // It leaves the 52 columns before it to the buttons.
            (
                109,
                "claude  5% 3h41m   49% 1d8h   codex  30% 2h10m   12% 4d3h",
            ),
            (108, "claude  49% 1d8h   codex  30% 2h10m"),
            (87, "claude  49% 1d8h   codex  30% 2h10m"),
            (86, "claude  49%   codex  30%"),
            (76, "claude  49%   codex  30%"),
            (75, "claude  49% 1d8h"),
        ] {
            let mut app = board_of_both([5, 49], [30, 12]);
            assert_eq!(said_of_both(&mut app, width), expected, "{width}");
        }
    }

    #[test]
    fn if_only_one_kind_has_room_it_is_the_one_that_the_user_should_notice_most() {
        for (claude_code, in_codex, expected) in [
            ([5, 49], [30, 12], "claude  49% 1d8h"),
            ([5, 49], [80, 12], "codex  ! 80% 2h10m"),
            ([5, 80], [80, 12], "claude  ! 80% 1d8h"),
            ([5, 99], [100, 12], "codex  ! limit 2h10m"),
            ([5, 100], [100, 12], "claude  ! limit 1d8h"),
        ] {
            let mut app = board_of_both(claude_code, in_codex);
            assert_eq!(said_of_both(&mut app, 70), expected);
        }
    }

    #[test]
    fn a_limit_of_one_kind_is_beside_the_numbers_of_the_other() {
        let mut app = board_of_both([5, 49], [100, 12]);
        for (width, expected) in [
            (
                160,
                "claude  5% 3h41m   49% 1d8h   codex  ! limit until 10:10",
            ),
            (100, "claude  49% 1d8h   codex  ! limit 2h10m"),
            // It does not say that no agent can work, because Claude Code can.
            (80, "codex  ! limit until 10:10"),
        ] {
            assert_eq!(said_of_both(&mut app, width), expected, "{width}");
        }
        press_keys(&mut app, "u");
        let shown = screen(&mut app, SIZE);
        let line = " No agent of Codex can work until 10:10.";
        assert!(shown.contains(line), "{shown}");

        // The same if Codex tells nothing, which the row does not say.
        let mut app = board_of_both([100, 49], [30, 12]);
        app.usage.as_mut().unwrap()[1] = found_of(codex(), no_answer());
        assert_eq!(said_of_both(&mut app, 160), "claude  ! limit until 11:41");
    }

    #[test]
    fn a_task_says_only_of_its_own_kind_that_a_limit_is_reached() {
        let at = |kind| at_limit_of(codex(), 1, kind, HOUR);
        let mut app = board_of_both([5, 49], [80, 12]);
        put(&mut app, at(LimitKind::FiveHours));
        let expected = "claude  5% 3h41m   49% 1d8h   codex  ! limit until 09:00";
        assert_eq!(said_of_both(&mut app, 160), expected);

        // Only what Codex says later takes it back.
        let mut app = board_of_both([5, 49], [79, 12]);
        put(&mut app, at(LimitKind::FiveHours));
        let expected = "claude  5% 3h41m   49% 1d8h   codex  79% 2h10m   12% 4d3h";
        assert_eq!(said_of_both(&mut app, 160), expected);

        let mut app = board([5, 49]);
        app.usage = None;
        put(&mut app, at(LimitKind::Week));
        let expected = "codex  ! limit reached, no agent can work until 09:00";
        assert_eq!(said_of_both(&mut app, 160), expected);
    }

    #[test]
    fn codex_without_numbers_is_only_in_the_dialog() {
        let refused = Finding::Unavailable {
            reason: "Codex did not answer within 120s.".to_owned(),
            earlier: None,
        };
        for (of_codex, why) in [
            (
                first_try_of(codex()),
                " Codex is asked. This can take 2 minutes.",
            ),
            (
                found_of(codex(), refused),
                " Codex did not answer within 120s.",
            ),
        ] {
            let mut app = board([5, 49]);
            app.usage.as_mut().unwrap().push(of_codex.clone());
            assert_eq!(said(&mut app, SIZE), "claude  5% 3h41m   49% 1d8h");
            press_keys(&mut app, "u");
            let shown = screen(&mut app, SIZE);
            assert!(shown.contains(why) && shown.contains(" 49%"), "{shown}");

            app.shows_usage = false;
            app.usage = Some(vec![of_codex]);
            render(&mut app, SIZE.0, SIZE.1);
            assert_eq!(app.hits.button(KeyCode::Char('u')), None);
        }
        let mut app = board([5, 49]);
        app.usage = Some(vec![usage_of_codex([30, 12])]);
        assert_eq!(said_of_both(&mut app, 110), "codex  30% 2h10m   12% 4d3h");
        assert_eq!(said_of_both(&mut app, 80), "codex  30% 2h10m");
    }

    #[test]
    fn the_dialog_has_a_section_for_each_kind_that_is_used() {
        let mut app = board_of_both([5, 49], [30, 12]);
        press_keys(&mut app, "u");
        let shown = screen(&mut app, (80, 24));
        let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
        let inside: Vec<&str> = inside.map(str::trim).collect();
        let at = |text: &str| {
            let is_it = |line: &&str| line.starts_with(text);
            inside.iter().position(is_it).expect(&shown)
        };
        let (claude, codex) = (at("claude "), at("codex "));
        assert_eq!(codex, claude + 6, "{shown}");
        assert_eq!(inside[codex - 1], "", "{shown}");
        assert!(inside[codex + 1].contains("30%  10:10"), "{shown}");
        assert!(inside[codex + 2].contains("12%  Tue 11:00"), "{shown}");
        assert!(!shown.contains("can work until"), "{shown}");

        app.usage.as_mut().unwrap()[1] = found_of("codex".parse().unwrap(), Finding::NotUsed);
        let shown = screen(&mut app, (80, 24));
        assert!(
            shown.contains("claude ") && !shown.contains("codex"),
            "{shown}"
        );
    }

    #[test]
    fn the_dialog_says_if_there_is_no_kind_to_show() {
        let not_used = found(Finding::NotUsed).remove(0);
        for (usage, expected) in [
            (None, " The daemon is not connected."),
            (
                Some(vec![not_used.clone(), Usage::unknown(codex())]),
                " Nook looks for an agent that can tell its usage.",
            ),
            (
                Some(vec![not_used]),
                " No agent of your projects can tell its usage.",
            ),
        ] {
            let mut app = board([5, 49]);
            app.usage = usage;
            press_keys(&mut app, "u");
            let shown = screen(&mut app, SIZE);
            assert!(shown.contains(expected), "{shown}");
        }
    }

    #[test]
    fn the_time_that_is_left_has_two_units() {
        let cases = [
            (Duration::ZERO, "<1m"),
            (Duration::from_secs(59), "<1m"),
            (MINUTE * 12, "12m"),
            (HOUR, "1h0m"),
            (HOUR * 3 + MINUTE * 41, "3h41m"),
            (DAY, "1d0h"),
            (DAY + HOUR * 8 + MINUTE * 59, "1d8h"),
        ];
        for (duration, expected) in cases {
            assert_eq!(left(now() + duration, now()), expected);
        }
        assert_eq!(left(now() - HOUR, now()), "<1m");
    }

    #[test]
    fn the_time_of_a_reset_has_its_day_unless_that_is_today() {
        // It is Friday, 2027-01-15, 08:00 in UTC.
        let utc = |after| clock(now() + after, now(), &TimeZone::UTC).unwrap();
        assert_eq!(utc(HOUR * 3), "11:00");
        assert_eq!(utc(HOUR * 16), "Sat 00:00");
        assert_eq!(utc(DAY * 5), "Wed 08:00");
        assert_eq!(utc(DAY * 7), "Jan 22 08:00");
        let tokyo = TimeZone::fixed(offset(9));
        assert_eq!(clock(now() + HOUR * 7, now(), &tokyo).unwrap(), "Sat 00:00");
    }

    #[test]
    fn the_board_shows_both_windows_then_only_the_active_one_and_then_nothing() {
        let mut app = board([5, 49]);
        for width in [100, 118, 160] {
            assert_eq!(said(&mut app, (width, 34)), "claude  5% 3h41m   49% 1d8h");
        }
        for width in [99, 80, 33] {
            assert_eq!(said(&mut app, (width, 24)), "claude  49% 1d8h");
        }
        // The button that lists the others stays as long as anything.
        let narrowest = "space keys   claude  49% 1d8h";
        assert_eq!(row(&mut app, (32, 24)), narrowest);
        assert!(row(&mut app, (31, 24)).starts_with("space keys"));
        assert_eq!(said(&mut app, (31, 24)), "");
        for (width, height) in [(1, 1), (5, 3), (30, 6), (200, 2)] {
            render(&mut app, width, height);
            app.shows_usage = !app.shows_usage;
            render(&mut app, width, height);
        }
    }

    #[test]
    fn in_a_narrow_window_the_first_limit_stands_for_one_that_is_not_marked_or_over() {
        let narrow = (80, 24);
        let mut unmarked = board([5, 49]);
        let mut over = board([5, 49]);
        let change = |app: &mut App, change: &dyn Fn(&mut Limit)| {
            change_report(app, |report| report.limits.iter_mut().for_each(change));
        };
        change(&mut unmarked, &|limit| limit.is_active = false);
        change(&mut over, &|limit| {
            if limit.is_active {
                limit.resets_at = Some(now());
            }
        });
        assert_eq!(said(&mut unmarked, narrow), "claude  5% 3h41m");
        assert_eq!(said(&mut over, narrow), "claude  5% 3h41m");

        // A limit of another kind is there only if it is the marked one.
        let mut other = board([5, 49]);
        change(&mut other, &|limit| limit.kind = LimitKind::Other);
        for size in [narrow, SIZE] {
            assert_eq!(said(&mut other, size), "claude  49% 1d8h");
        }
        change(&mut other, &|limit| limit.is_active = false);
        for size in [narrow, SIZE] {
            assert_eq!(said(&mut other, size), "claude  -");
        }
    }

    #[test]
    fn it_is_at_the_same_place_whichever_card_is_chosen_and_nothing_is_over_it() {
        let (tasks, results) = like_the_design();
        let many = results.details.task.id;
        let few = TaskId::new(20).unwrap();
        let usages = [
            (first_try(), ["claude  -"; 3]),
            (
                usage([85, 99]),
                [
                    "claude  ! 99% 1d8h",
                    "claude  ! 85% 3h41m   ! 99% 1d8h",
                    "claude  ! 85% 3h41m   ! 99% 1d8h",
                ],
            ),
            (
                usage([85, 100]),
                [
                    "claude  ! limit 1d8h",
                    "claude  ! limit until Sat 16:00",
                    "claude  ! limit reached, no agent can work until Sat 16:00",
                ],
            ),
        ];
        for (usage, [narrow, middle, wide]) in usages {
            for (size, expected) in [
                ((80, 24), narrow),
                ((100, 30), middle),
                ((110, 34), wide),
                ((120, 34), wide),
                ((160, 40), wide),
            ] {
                let mut app = app(Scheme::Dark, tasks.clone());
                app.usage = Some(usage.clone());
                let mut counts = Vec::new();
                for id in [many, few] {
                    app.spaces.shown_mut().select(id);
                    let buffer = render(&mut app, size.0, size.1);
                    let last = size.1 - 1;
                    let cells = |from: u16, to: u16| -> String {
                        (from..to).map(|x| buffer[(x, last)].symbol()).collect()
                    };

                    let place = place(&app);
                    let width = u16::try_from(expected.len()).unwrap();
                    assert_eq!(place, Rect::new(size.0 - 1 - width, last, width, 1));
                    assert_eq!(cells(place.x, size.0), format!("{expected} "));

                    let mut end = 0;
                    let mut texts = Vec::new();
                    let hits = app.hits.buttons().into_iter().map(|(area, _)| area);
                    for area in hits.filter(|area| area.y == last && *area != place) {
                        assert!(area.x > end && area.right() + 2 <= place.x, "{area:?}");
                        assert_eq!(cells(end, area.x).trim(), "");
                        texts.push(cells(area.x, area.right()).trim().to_owned());
                        end = area.right();
                    }
                    assert_eq!(cells(end, place.x).trim(), "");
                    if id == many {
                        let decisions = ["a approve", "r reject"].map(str::to_owned);
                        assert!(decisions.iter().all(|it| texts.contains(it)), "{texts:?}");
                    }
                    counts.push(texts.len());
                }
                // In a narrower row, more of the short names can fit.
                assert!(size.0 < 160 || counts[0] >= counts[1], "{counts:?}");
            }
        }
    }

    #[test]
    fn it_stands_out_with_a_mark_and_a_color_from_80_percent_on() {
        let mut app = board([79, 80]);
        let buffer = render(&mut app, SIZE.0, SIZE.1);
        let y = SIZE.1 - 1;
        let line: String = (0..SIZE.0).map(|x| buffer[(x, y)].symbol()).collect();
        assert!(line.contains("claude  79% 3h41m   ! 80% 1d8h"), "{line}");
        let at = |text: &str| {
            let before = &line[..line.find(text).unwrap()];
            &buffer[(u16::try_from(before.chars().count()).unwrap(), y)]
        };
        assert_ne!(at("! 80%").fg, at("79%").fg);
        assert!(at("! 80%").modifier.contains(Modifier::BOLD));
        assert!(!at("79%").modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn without_a_number_the_board_has_a_hyphen_if_claude_code_is_asked_and_else_nothing() {
        let asked_again = |mut usages: Vec<Usage>| {
            usages[0].asking = true;
            usages
        };
        let not_used = || found(Finding::NotUsed);
        let all = [
            (None, ""),
            (Some(vec![Usage::unknown(Kind::of_template())]), ""),
            (Some(not_used()), ""),
            (Some(asked_again(not_used())), ""),
            (Some(first_try()), "claude  -"),
            (Some(unavailable()), "claude  -"),
            (Some(asked_again(unavailable())), "claude  -"),
        ];
        for (usage, expected) in all {
            let mut app = board([5, 49]);
            app.usage.clone_from(&usage);
            for size in [SIZE, (80, 24)] {
                assert_eq!(said(&mut app, size), expected, "{usage:?}");
            }
            press_keys(&mut app, "u");
            let screen = screen(&mut app, SIZE);
            assert!(screen.contains("─ Usage ─"), "{screen}");
            assert!(!screen.contains('%'), "{screen}");
        }
    }

    /// What the wide board says until `time`.
    fn reached(time: &str) -> String {
        format!("claude  ! limit reached, no agent can work until {time}")
    }

    /// Changes what Claude Code has just told.
    fn change_report(app: &mut App, change: impl FnOnce(&mut Report)) {
        let answer = app.usage.as_mut().unwrap()[0].answer.as_mut().unwrap();
        let Finding::Reported(report) = &mut answer.finding else {
            unreachable!()
        };
        change(report);
    }

    #[test]
    fn a_task_that_stopped_at_a_limit_says_it_without_any_answer_until_it_ends() {
        for usage in [
            None,
            Some(first_try()),
            Some(unavailable()),
            Some(found(Finding::NotUsed)),
        ] {
            let mut app = board([5, 49]);
            app.usage = usage;
            put(&mut app, at_limit(1, LimitKind::FiveHours, HOUR * 3));
            assert_eq!(said(&mut app, SIZE), reached("11:00"));
            assert_eq!(said(&mut app, (80, 24)), "claude  ! limit until 11:00");
            press_keys(&mut app, "u");
            let shown = screen(&mut app, SIZE);
            assert!(shown.contains(" No agent can work until 11:00."), "{shown}");
        }

        let mut app = board([5, 49]);
        app.usage = None;
        put(&mut app, at_limit(1, LimitKind::FiveHours, HOUR * 3));
        let mut at = |after| text(render_at(&mut app, now() + after, SIZE).backend().buffer());
        let shown = at(MINUTE * 179);
        assert!(shown.ends_with(&reached("11:00")), "{shown}");
        let shown = at(HOUR * 3);
        assert!(!shown.contains("limit reached"), "{shown}");
    }

    #[test]
    fn the_limit_that_ends_last_counts_and_that_of_one_model_does_not() {
        let mut app = board([5, 49]);
        app.usage = None;
        put(&mut app, at_limit(1, LimitKind::Other, DAY * 3));
        assert_eq!(said(&mut app, SIZE), "");
        put(&mut app, at_limit(2, LimitKind::Week, DAY));
        put(&mut app, at_limit(3, LimitKind::FiveHours, HOUR));
        assert_eq!(said(&mut app, SIZE), reached("Sat 08:00"));
    }

    #[test]
    fn a_task_of_another_project_says_it_too() {
        let mut app = managing(Scheme::Dark);
        app.usage = None;
        let shown = app.spaces.shown().number;
        let other = app.spaces.iter().map(|space| space.number);
        let other = other.into_iter().find(|number| *number != shown).unwrap();
        let tasks = vec![at_limit(1, LimitKind::FiveHours, HOUR * 3)];
        let snapshot = Response::Snapshot(Snapshot { seq: 9, tasks });
        app.daemon(other, Update::Message(snapshot));
        assert_eq!(said(&mut app, SIZE), reached("11:00"));
    }

    #[test]
    fn only_a_later_answer_that_is_clear_takes_a_limit_back() {
        let numbers = "claude  79% 3h41m   49% 1d8h";
        let stopped = |share, answered_before: bool| {
            let mut app = board([share, 49]);
            let mut task = at_limit(1, LimitKind::FiveHours, HOUR * 3);
            if answered_before {
                task.stopped_at_limit.as_mut().unwrap().at = now();
            }
            put(&mut app, task);
            app
        };
        assert_eq!(said(&mut stopped(79, false), SIZE), numbers);
        assert_eq!(said(&mut stopped(79, true), SIZE), reached("11:00"));
        // The numbers can lag behind.
        assert_eq!(said(&mut stopped(80, false), SIZE), reached("11:00"));

        let mut paid = stopped(80, false);
        change_report(&mut paid, |report| report.credits = Some(true));
        assert!(said(&mut paid, SIZE).starts_with("claude  ! 80%"));
    }

    #[test]
    fn a_report_says_a_limit_only_at_100_percent_if_no_credits_pay_and_it_has_an_end() {
        let numbers = "claude  ! 100% 3h41m   49% 1d8h";
        assert_eq!(said(&mut board([100, 49]), SIZE), reached("11:41"));
        assert!(said(&mut board([99, 49]), SIZE).starts_with("claude  ! 99%"));

        let mut paid = board([100, 49]);
        change_report(&mut paid, |report| report.credits = Some(true));
        assert_eq!(said(&mut paid, SIZE), numbers);

        let mut endless = board([100, 49]);
        change_report(&mut endless, |report| report.limits[0].resets_at = None);
        assert_eq!(said(&mut endless, SIZE), "claude  ! 100%   49% 1d8h");

        let mut over = board([100, 49]);
        change_report(&mut over, |report| report.limits[0].resets_at = Some(now()));
        assert_eq!(said(&mut over, SIZE), "claude  49% 1d8h");

        let mut of_a_model = board([5, 49]);
        change_report(&mut of_a_model, |report| report.limits[2].percent = 100);
        assert_eq!(said(&mut of_a_model, SIZE), "claude  5% 3h41m   49% 1d8h");
    }

    #[test]
    fn a_failure_keeps_the_numbers_on_the_board_and_the_dialog_says_both() {
        let mut app = board([5, 49]);
        let before = said(&mut app, SIZE);
        app.usage = Some(failed_after(MINUTE * 12, [5, 49]));

        assert_eq!(said(&mut app, SIZE), before);
        app.shows_usage = true;
        for size in [SIZE, (80, 24)] {
            let terminal = render_at(&mut app, now() + MINUTE, size);
            let shown = text(terminal.backend().buffer());
            for line in [
                "claude                               updated 13m ago",
                "  week             ▓▓▓▓▓▓▓░░░░░░░    49%  Sat 16:00",
                "  credits          off",
                " last try failed 1m ago ",
                " Claude Code did not answer within 120s. ",
                " r refresh   esc close",
            ] {
                assert!(shown.contains(line), "{line}\n{shown}");
            }
            assert!(!shown.contains("unavailable"), "{shown}");
        }
        app.usage.as_mut().unwrap()[0].asking = true;
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(" updated 12m ago, asking… "), "{shown}");
        assert!(shown.contains("last try failed"), "{shown}");
    }

    #[test]
    fn numbers_that_are_too_old_are_gone() {
        for (usage, why) in [
            (
                failed_after(Duration::ZERO, [5, 49]),
                "did not answer within 120s.",
            ),
            (usage([5, 49]), "The last numbers are too old to be true."),
        ] {
            let mut app = board([5, 49]);
            app.usage = Some(usage);
            let mut at = |after, shows_usage| {
                app.shows_usage = shows_usage;
                text(render_at(&mut app, now() + after, SIZE).backend().buffer())
            };
            let shown = at(MINUTE * 29, false);
            assert!(shown.ends_with("claude  5% 3h12m   49% 1d7h"), "{shown}");
            let shown = at(MINUTE * 29, true);
            assert!(shown.contains(" 49%"), "{shown}");
            assert!(!shown.contains("too old"), "{shown}");
            let shown = at(MINUTE * 30, false);
            assert!(shown.ends_with("claude  -"), "{shown}");
            let shown = at(MINUTE * 30, true);
            assert!(shown.contains(why) && !shown.contains('%'), "{shown}");
        }
    }

    #[test]
    fn the_time_goes_on_without_an_answer_and_a_share_from_before_the_reset_is_gone() {
        let mut app = board([5, 49]);
        let mut at = |after| {
            // Claude Code has just told the same again.
            let answer = app.usage.as_mut().unwrap()[0].answer.as_mut().unwrap();
            answer.at = now() + after;
            let terminal = render_at(&mut app, now() + after, SIZE);
            let board = text(terminal.backend().buffer());
            app.shows_usage = true;
            let terminal = render_at(&mut app, now() + after, SIZE);
            app.shows_usage = false;
            (board, text(terminal.backend().buffer()))
        };
        let reset = HOUR * 3 + MINUTE * 41;

        let (board, _) = at(HOUR * 3 + MINUTE * 40);
        assert!(board.contains("claude  5% 1m   49% 1d4h"), "{board}");
        let (board, dialog) = at(reset);
        assert!(board.contains("claude  49% 1d4h"), "{board}");
        assert!(
            !board.contains(" 5%") && !dialog.contains(" 5%"),
            "{dialog}"
        );
        assert!(dialog.contains("5 hours          has reset"), "{dialog}");
        let (board, dialog) = at(DAY * 2);
        assert!(!board.contains('%') && !dialog.contains('%'), "{dialog}");
        assert!(board.ends_with("claude  -"), "{board}");
    }

    #[test]
    fn a_message_is_above_the_usage_and_a_field_takes_its_place() {
        let mut app = board([5, 49]);
        let message = "A message that is long enough to be above the usage, too. ".repeat(2);
        let message = message.trim().get(..107).unwrap().trim();
        let [last, above] = rows(&mut app, SIZE);
        assert!(last.ends_with("claude  5% 3h41m   49% 1d8h"), "{last}");
        assert_eq!(above, "");
        for bottom in [
            Bottom::Message(message.to_owned()),
            Bottom::done(message),
            Bottom::Wrong(message.to_owned()),
        ] {
            app.bottom = bottom;
            assert_eq!(rows(&mut app, SIZE), [last.clone(), message.to_owned()]);
        }
        press_keys(&mut app, "q");
        let [usage, question] = rows(&mut app, SIZE);
        assert!(question.ends_with("keep running."), "{question}");
        assert_eq!(usage, last);

        for key in ["/", ":"] {
            press_keys(&mut app, key);
            assert_eq!(rows(&mut app, SIZE), [key, ""]);
            assert_eq!(app.hits.button(KeyCode::Char('u')), None);
            app.event(Event::Key(KeyCode::Esc.into()));
        }
    }

    #[test]
    fn a_window_of_any_height_can_show_the_dialog() {
        for rows in 1..=12 {
            let mut app = board([5, 85]);
            press_keys(&mut app, "u");
            render(&mut app, 80, rows);
            assert!(app.shows_usage);
        }
    }

    #[test]
    fn the_dialog_has_every_row_of_the_report_and_its_age() {
        let mut app = board([5, 85]);
        press_keys(&mut app, "u");
        let shown = text(
            &render_at(&mut app, now() + MINUTE * 2, SIZE)
                .backend()
                .buffer()
                .clone(),
        );
        let expected = [
            "claude                                updated 2m ago",
            "  5 hours          ▓░░░░░░░░░░░░░     5%  11:41",
            "  week             ▓▓▓▓▓▓▓▓▓▓▓▓░░  ! 85%  Sat 16:00",
            "  week (Fable)     ░░░░░░░░░░░░░░     0%  Sat 16:00",
            "  credits          off",
            " r refresh   esc close",
        ];
        for line in expected {
            assert!(shown.contains(line), "{line}\n{shown}");
        }
        app.usage.as_mut().unwrap()[0].asking = true;
        assert!(screen(&mut app, SIZE).contains("asking…"));
    }

    #[test]
    fn it_says_why_there_is_no_number() {
        let mut app = board([5, 49]);
        app.usage = Some(unavailable());
        press_keys(&mut app, "u");
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains("usage unavailable"), "{shown}");
        assert!(shown.contains("did not answer within 120s."), "{shown}");
    }

    #[test]
    fn a_key_and_a_click_open_it_and_each_way_out_leaves_the_board_as_it_was() {
        for opens in ["key", "click", "click on the hyphen"] {
            for way in ["esc", "q", "u", "cross", "outside"] {
                let mut app = board([5, 49]);
                if opens == "click on the hyphen" {
                    app.usage = Some(first_try());
                }
                let before = render(&mut app, SIZE.0, SIZE.1);
                if opens == "key" {
                    press_keys(&mut app, "u");
                } else {
                    click(&mut app, (SIZE.0 - 2, SIZE.1 - 1));
                }
                assert!(app.shows_usage, "{opens}");
                render(&mut app, SIZE.0, SIZE.1);
                let (frame, cross) = app.hits.window();
                click(&mut app, (frame.x + 1, frame.y + 1));
                assert!(app.shows_usage, "a click inside does nothing");
                match way {
                    "esc" => app.event(Event::Key(KeyCode::Esc.into())),
                    "cross" => click(&mut app, (cross.x + 1, cross.y)),
                    "outside" => click(&mut app, (frame.x - 1, frame.y)),
                    key => press_keys(&mut app, key),
                }
                assert!(!app.shows_usage, "{way}");
                app.pointer = None;
                assert_eq!(render(&mut app, SIZE.0, SIZE.1), before, "{way}");
            }
        }
    }

    #[test]
    fn it_opens_beside_the_list_of_projects_also_while_that_has_the_keys() {
        let size = (118, 34);
        for keys in ["", "w"] {
            let mut app = managing(Scheme::Dark);
            app.usage = Some(usage([5, 49]));
            render(&mut app, size.0, size.1);
            press_keys(&mut app, keys);
            let shown = row(&mut app, size);
            assert!(shown.ends_with("claude  5% 3h41m   49% 1d8h"), "{shown}");
            click(&mut app, (size.0 - 5, size.1 - 1));
            assert!(app.shows_usage, "{keys}");
        }
    }

    #[test]
    fn it_takes_the_place_of_the_keys_that_choose_a_project_which_space_lists() {
        for (size, shares) in [(SIZE, "5% 3h41m   49% 1d8h"), ((80, 24), "49% 1d8h")] {
            let mut app = managing(Scheme::Dark);
            app.usage = Some(usage([5, 49]));
            render(&mut app, size.0, size.1);
            press_keys(&mut app, "w");
            let shown = row(&mut app, size);
            assert!(
                shown.starts_with("enter go to the board   n add"),
                "{shown}"
            );
            assert!(shown.ends_with(&format!("  claude  {shares}")), "{shown}");
            assert!(!shown.contains("choose"), "{shown}");
            press_keys(&mut app, " ");
            let listed = screen(&mut app, size);
            assert!(listed.contains("choose a project"), "{listed}");
            // In 80 columns, the button of this key has no room.
            assert!(listed.contains("back to the project"), "{listed}");
        }
    }

    #[test]
    fn r_asks_again_and_no_other_key_reaches_the_board() {
        let mut app = board([5, 49]);
        press_keys(&mut app, "u");
        app.event(Event::Key(KeyCode::Char('r').into()));
        assert!(matches!(
            &app.asks[..],
            [Ask {
                want: Want::Daemon(request),
                ..
            }] if **request == Request::RefreshUsage
        ));
        app.asks.clear();
        for key in (' '..='~').filter(|key| !matches!(key, 'q' | 'r' | 'u')) {
            app.event(Event::Key(KeyCode::Char(key).into()));
        }
        assert!(app.shows_usage && app.asks.is_empty() && app.bottom == Bottom::Keys);
    }
}
