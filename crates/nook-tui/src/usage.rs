//! How much of the plan of Claude Code is used: in short in the last row of the board,
//! and in full in a dialog.

use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;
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

/// What the numbers are about. Nook asks no other agent yet.
const TOOL: &str = "claude";

/// What the board says in place of the numbers while there are none.
const NO_NUMBER: &str = "-";

/// The columns of the last row that the usage leaves free at least: an empty one, the
/// button `space keys`, which lists all others, and three empty ones around the usage.
const FREE_COLUMNS: u16 = 16;

/// The columns that the words for a reached limit leave free, if shorter ones are left: the
/// buttons up to those that approve and reject a task, the name, and the empty ones around.
const DECISION_COLUMNS: u16 = 60;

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

/// What is said of one limit on the board, and whether the user should notice it.
fn in_short(limit: &Limit, now: SystemTime) -> (String, bool) {
    let mark = if limit.is_near { "! " } else { "" };
    let mut text = format!("{mark}{}%", limit.percent);
    if let Some(at) = limit.resets_at {
        text += " ";
        text += &left(at, now);
    }
    (text, limit.is_near)
}

/// What the board says of `report`: the 5 hours and the week, or if there is room for
/// only one, the limit that the report marks. They have no names: their order and the
/// time that is left tell them apart. A share from before a reset is not true
/// anymore, so it is left out.
fn parts(report: &Report, now: SystemTime, only_one: bool) -> Vec<(String, bool)> {
    let find = |is_it: &dyn Fn(&Limit) -> bool| {
        let mut limits = report.limits.iter();
        limits.find(|limit| is_it(limit) && !limit.is_over(now))
    };
    let both = [LimitKind::FiveHours, LimitKind::Week].into_iter();
    let mut shown: Vec<&Limit> = both
        .filter_map(|kind| find(&|limit| limit.kind == kind))
        .collect();
    if only_one || shown.is_empty() {
        // Without a mark, the first one is better than none.
        let marked = find(&|limit| limit.is_active);
        shown = marked.into_iter().chain(shown).take(1).collect();
    }
    shown.into_iter().map(|it| in_short(it, now)).collect()
}

/// Whether the limit at which an agent stopped still holds. It does not after its end, and if
/// Claude Code said later that the limit is not even near, or that credits pay now. A share
/// that is only a little too low can be from right before the limit.
pub(crate) fn still_holds(app: &App, stop: &LimitStop) -> bool {
    let numbers = app.usage.as_ref().and_then(|it| it.numbers(app.clock));
    let is_taken_back = numbers.is_some_and(|(at, report)| {
        let mut limits = report.limits.iter();
        let is_free = limits.any(|limit| limit.kind == stop.limit.kind && !limit.is_near);
        at > stop.at && (is_free || report.credits == Some(true))
    });
    stop.limit.ends_at > app.clock && !is_taken_back
}

/// When an agent can work again, also for a person, if a limit is reached that stops every
/// agent of the account. A limit of only one model does not. The task that stopped says it
/// before Claude Code is asked again, whichever project it is of.
fn reached_until(app: &App) -> Option<(SystemTime, String)> {
    let stops_all = |kind| kind != LimitKind::Other;
    let tasks = app.spaces.iter().flat_map(|space| space.live.tasks());
    let stopped = tasks
        .filter_map(|task| task.stopped_at_limit)
        .filter(|stop| stops_all(stop.limit.kind) && still_holds(app, stop))
        .map(|stop| stop.limit.ends_at);
    let numbers = app.usage.as_ref().and_then(|it| it.numbers(app.clock));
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

/// Says the usage at the right end of `row`, and takes its place away from the row. At a
/// limit it says until when no agent can work, in place of the numbers. Says nothing if no
/// agent runs Claude Code as far as is known, or if the row is too narrow.
pub(crate) fn on_the_board(app: &App, ui: &mut Ui<'_>, row: &mut Rect) {
    // Below the width of the columns, the buttons need the room.
    let only_one = app.layout == Layout::List;
    let parts = if let Some((at, until)) = reached_until(app) {
        let words = [
            format!("! limit reached, no agent can work until {until}"),
            format!("! limit until {until}"),
        ];
        let mut words = words.into_iter();
        let fitting = words.find(|text| columns(text) + DECISION_COLUMNS <= row.width);
        let text = fitting.unwrap_or_else(|| format!("! limit {}", left(at, app.clock)));
        vec![(text, true)]
    } else {
        let Some(usage) = &app.usage else { return };
        let is_used = match &usage.answer {
            None => usage.asking,
            Some(answer) => answer.finding != Finding::NotUsed,
        };
        if !is_used {
            return;
        }
        let numbers = usage.numbers(app.clock);
        let mut parts = numbers.map_or_else(Vec::new, |(_, it)| parts(it, app.clock, only_one));
        if parts.is_empty() {
            parts.push((NO_NUMBER.to_owned(), false));
        }
        parts
    };
    // Two empty cells are after the name, and three between the parts.
    let widths = parts.iter().map(|(text, _)| 3 + columns(text));
    let width = columns(TOOL) + widths.sum::<u16>() - 1;
    if row.width < width + FREE_COLUMNS {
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
    ui.put_next(&mut rest, TOOL, name);
    rest.take_left(2);
    for (text, is_near) in &parts {
        let style = if *is_near {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Dim)
        };
        ui.put_next(&mut rest, text, style);
        rest.take_left(3);
    }
}

/// One row of the dialog.
enum Line<'a> {
    /// The tool, and at the right how old the numbers are.
    Head(String),
    Limit(&'a Limit),
    Credits(bool),
    Text(String, Style),
}

/// What the dialog says.
fn lines(usage: Option<&Usage>, now: SystemTime, look: Look, room: usize) -> Vec<Line<'_>> {
    let theme = look.theme;
    let failure = |title: String, reason: &str| {
        let rows = wrap_words(reason, room, REASON_ROWS).into_iter();
        let mut all = vec![Line::Text(title, theme.bold(Hue::Red))];
        all.extend(rows.map(|row| Line::Text(row, theme.fg(Hue::Text))));
        all
    };
    let unavailable = || "usage unavailable".to_owned();
    let Some(usage) = usage else {
        return failure(unavailable(), "The daemon is not connected.");
    };
    let numbers = usage.numbers(now);
    // The numbers have an age of their own if a later try failed.
    let answered = usage.answer.as_ref().map(|answer| answer.at);
    let updated = numbers.map(|(at, _)| at).or(answered);
    let updated = updated.map(|at| format!("updated {} ago", age(at, now)));
    let mut all = vec![Line::Head(match updated {
        Some(updated) if usage.asking && numbers.is_some() => format!("{updated}, asking…"),
        _ if usage.asking => "asking…".to_owned(),
        updated => updated.unwrap_or_default(),
    })];
    if let Some((_, report)) = numbers {
        all.extend(report.limits.iter().map(Line::Limit));
        all.extend(report.credits.map(Line::Credits));
    }
    let Some(Answer { at, finding }) = &usage.answer else {
        let text = "Claude Code is asked. This can take 2 minutes.".to_owned();
        all.push(Line::Text(text, theme.fg(Hue::Dim)));
        return all;
    };
    match finding {
        Finding::NotUsed => all.push(Line::Text(
            "No agent of your projects runs Claude Code.".to_owned(),
            theme.fg(Hue::Text),
        )),
        Finding::Unavailable { reason, .. } if numbers.is_some() => {
            all.push(Line::Text(String::new(), theme.fg(Hue::Text)));
            let title = format!("last try failed {} ago", age(*at, now));
            all.extend(failure(title, reason));
        }
        Finding::Unavailable { reason, .. } => all.extend(failure(unavailable(), reason)),
        Finding::Reported(_) if numbers.is_none() => all.push(Line::Text(
            "The last numbers are too old to be true.".to_owned(),
            theme.fg(Hue::Text),
        )),
        Finding::Reported(_) => {}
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
    let mut lines = lines(app.usage.as_ref(), app.clock, ui.look, room);
    // The numbers can be from before the limit.
    if let Some((_, until)) = reached_until(app) {
        let text = format!("No agent can work until {until}.");
        lines.push(Line::Text(text, theme.bold(Hue::Yellow)));
    }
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
            Line::Head(hint) => {
                row.take_right(1);
                ui.put_last(&mut row, hint, dim);
                ui.put(row, TOOL, theme.bold(Hue::Text));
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

    fn unavailable() -> Usage {
        found(Finding::Unavailable {
            reason: "Claude Code did not answer within 120s.".to_owned(),
            earlier: None,
        })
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
            let answer = app.usage.as_mut().unwrap().answer.as_mut().unwrap();
            let Finding::Reported(report) = &mut answer.finding else {
                unreachable!()
            };
            report.limits.iter_mut().for_each(change);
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
        let asked_again = |usage| Usage {
            asking: true,
            ..usage
        };
        let not_used = || found(Finding::NotUsed);
        let all = [
            (None, ""),
            (Some(Usage::default()), ""),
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
        let answer = app.usage.as_mut().unwrap().answer.as_mut().unwrap();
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
        app.usage.as_mut().unwrap().asking = true;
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
            let answer = app.usage.as_mut().unwrap().answer.as_mut().unwrap();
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
        app.usage.as_mut().unwrap().asking = true;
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
