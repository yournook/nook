//! How much of the plan of Claude Code is used: in short above the last row of the
//! board, and in full in a dialog.

use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use nook_core::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;

use crate::app::{App, Bottom};
use crate::asker::Ask;
use crate::canvas::{Canvas, THIN};
use crate::card::age;
use crate::form_view::centered;
use crate::input::LETTER_HINT;
use crate::parts::{Button, Look, buttons, columns, cross, edge_hint, titled};
use crate::text::{fit, wrap_words};
use crate::theme::{Hue, Theme};

/// What the numbers are about. Nook asks no other agent yet.
const TOOL: &str = "claude";

/// How wide the dialog is at most.
const WIDTH: u16 = 56;

/// The rows on the screen that the dialog leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// Where the parts of a limit begin in its row, and how wide its bar is.
const BAR_AT: u16 = 19;
const BAR_WIDTH: u16 = 14;
const PERCENT_AT: u16 = BAR_AT + BAR_WIDTH + 1;
const TIME_AT: u16 = PERCENT_AT + 8;

/// The most rows that a reason takes.
const REASON_ROWS: usize = 4;

/// For how long the name of a day says which one it is.
const DAYS_WITH_NAMES: Duration = Duration::from_hours(6 * 24);

/// Where the dialog was drawn the last time, for the mouse.
#[derive(Debug)]
pub(crate) struct UsageHits {
    pub(crate) frame: Rect,
    pub(crate) cross: Rect,
}

impl App {
    /// Does what `key` does while the dialog is open.
    pub(crate) fn usage_key(&mut self, key: KeyEvent) {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'u') => self.shows_usage = false,
            KeyCode::Char('r') => self.asks.push(Ask::RefreshUsage),
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    pub(crate) fn usage_mouse(&mut self, kind: MouseEventKind, position: Position) {
        if let Some(hits) = &self.hits.usage
            && kind == MouseEventKind::Down(MouseButton::Left)
            && (hits.cross.contains(position) || !hits.frame.contains(position))
        {
            self.shows_usage = false;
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
fn clock(at: SystemTime, now: SystemTime, zone: &TimeZone) -> Option<String> {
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

/// What the board says of `report` in `room` columns: the 5 hours and the week, or only
/// the limit that the report marks, or nothing. They have no names: their order and the
/// time that is left tell them apart. A share from before a reset is not true
/// anymore, so it is left out.
fn parts(report: &Report, now: SystemTime, room: u16) -> Vec<(String, bool)> {
    let of = |kind| {
        let mut limits = report.limits.iter();
        limits.find(|limit| limit.kind == kind && !limit.is_over(now))
    };
    let both = [LimitKind::FiveHours, LimitKind::Week].into_iter();
    let both = both.filter_map(|kind| Some(in_short(of(kind)?, now)));
    let mut limits = report.limits.iter();
    let active = limits.find(|limit| limit.is_active && !limit.is_over(now));
    let active = active.map(|limit| in_short(limit, now));
    let fits = |parts: &Vec<_>| !parts.is_empty() && width_of(parts) <= room;
    let mut choices = [both.collect(), active.into_iter().collect()].into_iter();
    choices.find(fits).unwrap_or_default()
}

/// The space before a part on the board.
fn gap(index: usize) -> u16 {
    if index == 0 { 2 } else { 3 }
}

fn width_of(parts: &[(String, bool)]) -> u16 {
    let parts = parts.iter().enumerate();
    columns(TOOL)
        + parts
            .map(|(index, (text, _))| gap(index) + columns(text))
            .sum::<u16>()
}

/// Says the usage at the right end of `row`, unless a message or a question is there.
/// Returns where it is, if there is something to say.
pub(crate) fn on_the_board(
    app: &App,
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
) -> Option<Rect> {
    if matches!(
        app.bottom,
        Bottom::Message(_) | Bottom::Done { .. } | Bottom::Wrong(_) | Bottom::Leave(_)
    ) {
        return None;
    }
    let Finding::Reported(report) = &app.usage.as_ref()?.answer.as_ref()?.finding else {
        return None;
    };
    let parts = parts(report, app.clock, row.width.saturating_sub(2));
    if parts.is_empty() {
        return None;
    }
    let theme = look.theme;
    let width = width_of(&parts);
    let area = Rect {
        x: row.right() - 1 - width,
        width,
        ..row
    };
    let name = if look.is_over(area) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Dim)
    };
    let mut x = area.x + canvas.put(area.x, area.y, TOOL, name);
    for (index, (text, is_near)) in parts.iter().enumerate() {
        x += gap(index);
        let style = if *is_near {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Dim)
        };
        x += canvas.put(x, area.y, text, style);
    }
    Some(area)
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
    let unavailable = |reason: &str| {
        let rows = wrap_words(reason, room, REASON_ROWS).into_iter();
        let title = "usage unavailable".to_owned();
        let mut all = vec![Line::Text(title, theme.bold(Hue::Red))];
        all.extend(rows.map(|row| Line::Text(row, theme.fg(Hue::Text))));
        all
    };
    let Some(usage) = usage else {
        return unavailable("The daemon is not connected.");
    };
    let mut all = vec![Line::Head(match &usage.answer {
        _ if usage.asking => "asking…".to_owned(),
        Some(Answer { at, .. }) => format!("updated {} ago", age(*at, now)),
        None => String::new(),
    })];
    match usage.answer.as_ref().map(|answer| &answer.finding) {
        None => all.push(Line::Text(
            "Claude Code is asked. This takes a few seconds.".to_owned(),
            theme.fg(Hue::Dim),
        )),
        Some(Finding::NotUsed) => all.push(Line::Text(
            "No agent of your projects runs Claude Code.".to_owned(),
            theme.fg(Hue::Text),
        )),
        Some(Finding::Unavailable { reason }) => all.extend(unavailable(reason)),
        Some(Finding::Reported(report)) => {
            all.extend(report.limits.iter().map(Line::Limit));
            all.extend(report.credits.map(Line::Credits));
        }
    }
    all
}

/// Draws the dialog in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &mut App, canvas: &mut Canvas<'_>, screen: Rect) {
    if !app.shows_usage {
        return;
    }
    let look = app.look_on_top();
    let theme = look.theme;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    let lines = lines(app.usage.as_ref(), app.clock, look, room);
    // The borders, an empty row, and the buttons.
    let wanted = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let height = wanted
        .saturating_add(4)
        .min(screen.height.saturating_sub(FREE_ROWS));
    let frame = centered(screen, width, height);
    let mut canvas = canvas.within(frame);
    canvas.fill(frame, theme.ground(Hue::Panel));
    let title = ("Usage", theme.bold(Hue::Blue));
    titled(&mut canvas, frame, &THIN, theme.edge(Hue::Blue), title);
    let cross = cross(&mut canvas, look, frame);
    let row = |y| Rect {
        x: frame.x + 2,
        y,
        width: width.saturating_sub(4),
        height: 1,
    };
    let foot = row(frame.bottom().saturating_sub(2));
    let rows = frame.y + 1..foot.y.saturating_sub(1);
    if rows.len() < lines.len() {
        edge_hint(&mut canvas, frame, "a larger window shows more", theme);
    }
    for (line, y) in lines.iter().zip(rows) {
        let row = row(y);
        match line {
            Line::Head(hint) => {
                canvas.put(row.x, y, TOOL, theme.bold(Hue::Text));
                let x = row.right().saturating_sub(columns(hint));
                canvas.put(x, y, hint, theme.fg(Hue::Dim));
            }
            Line::Limit(limit) => draw_limit(&mut canvas, theme, row, limit, app),
            Line::Credits(are_on) => {
                let said = if *are_on { "on" } else { "off" };
                canvas.put(row.x + 2, y, "credits", theme.fg(Hue::Text));
                canvas.put(row.x + BAR_AT, y, said, theme.fg(Hue::Dim));
            }
            Line::Text(text, style) => {
                canvas.put(row.x, y, &fit(text, room), *style);
            }
        }
    }
    let all = [
        Button::new(KeyCode::Char('r'), "r", "refresh"),
        Button::new(KeyCode::Esc, "esc", "close"),
    ];
    buttons(&mut canvas, look, foot, &all, &mut app.hits.buttons);
    app.hits.usage = Some(UsageHits { frame, cross });
}

fn draw_limit(canvas: &mut Canvas<'_>, theme: Theme, row: Rect, limit: &Limit, app: &App) {
    let mut put = |x: u16, text: &str, style| canvas.put(row.x + x, row.y, text, style);
    let name = fit(&limit.name, usize::from(BAR_AT - 3));
    put(2, &name, theme.fg(Hue::Text));
    if limit.is_over(app.clock) {
        put(BAR_AT, "has reset", theme.fg(Hue::Dim));
        return;
    }
    let (full, number) = if limit.is_near {
        (theme.fg(Hue::Yellow), theme.bold(Hue::Yellow))
    } else {
        (theme.fg(Hue::Text), theme.fg(Hue::Text))
    };
    // Only what is not used at all has an empty bar.
    let filled = (limit.percent * u32::from(BAR_WIDTH)).div_ceil(100);
    for cell in 0..BAR_WIDTH {
        let (symbol, style) = if u32::from(cell) < filled {
            ("▓", full)
        } else {
            ("░", theme.fg(Hue::Line))
        };
        put(BAR_AT + cell, symbol, style);
    }
    let mark = if limit.is_near { "!" } else { "" };
    let percent = format!("{:>6}", format!("{mark} {}%", limit.percent));
    put(PERCENT_AT, &percent, number);
    let resets = limit.resets_at;
    if let Some(time) = resets.and_then(|at| clock(at, app.clock, &app.zone)) {
        put(TIME_AT, &time, theme.fg(Hue::Dim));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use jiff::tz::{TimeZone, offset};
    use nook_core::task::TaskState;
    use nook_core::usage::{Finding, Usage};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;
    use ratatui::style::Modifier;

    use super::{clock, left};
    use crate::app::{App, Bottom};
    use crate::asker::Ask;
    use crate::fixtures::{
        app, found, managing, now, press_keys, render, render_at, task, text, usage,
    };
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

    /// The row above the last one.
    fn row(app: &mut App, (width, height): (u16, u16)) -> String {
        let screen = text(&render(app, width, height));
        let rows: Vec<&str> = screen.lines().collect();
        rows[usize::from(height) - 2].trim().to_owned()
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
            reason: "Claude Code did not answer within 30s.".to_owned(),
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
        let whole = "claude  5% 3h41m   49% 1d8h";
        for size in [(80, 24), (100, 30), (118, 34), (160, 40)] {
            let row = row(&mut app, size);
            assert!(row.ends_with(whole), "{size:?}: {row}");
        }
        let narrow = u16::try_from(whole.len()).unwrap() + 2;
        assert_eq!(row(&mut app, (narrow, 24)), whole);
        assert_eq!(row(&mut app, (narrow - 1, 24)), "claude  49% 1d8h");
        assert_eq!(row(&mut app, (18, 24)), "claude  49% 1d8h");
        assert_eq!(row(&mut app, (17, 24)), "");
        for (width, height) in [(1, 1), (5, 3), (30, 6), (200, 2)] {
            render(&mut app, width, height);
            app.shows_usage = !app.shows_usage;
            render(&mut app, width, height);
        }
    }

    #[test]
    fn it_stands_out_with_a_mark_and_a_color_from_80_percent_on() {
        let mut app = board([79, 80]);
        let buffer = render(&mut app, SIZE.0, SIZE.1);
        let y = SIZE.1 - 2;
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
    fn without_a_number_the_board_says_nothing() {
        let finding = |finding| Some(found(finding));
        let all = [
            None,
            Some(Usage::default()),
            finding(Finding::NotUsed),
            Some(unavailable()),
        ];
        for usage in all {
            let mut app = board([5, 49]);
            app.usage.clone_from(&usage);
            assert_eq!(row(&mut app, SIZE), "", "{usage:?}");
            press_keys(&mut app, "u");
            let screen = screen(&mut app, SIZE);
            assert!(screen.contains("─ Usage ─"), "{screen}");
            assert!(!screen.contains('%'), "{screen}");
        }
    }

    #[test]
    fn the_time_goes_on_without_an_answer_and_a_share_from_before_the_reset_is_gone() {
        let mut app = board([5, 49]);
        let mut at = |after| {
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
    }

    #[test]
    fn a_message_goes_first_and_the_usage_comes_back() {
        let mut app = board([5, 49]);
        let said = "A message that is long enough to reach under the usage at the right ".repeat(2);
        let said = said.trim().get(..107).unwrap().trim();
        let before = row(&mut app, SIZE);
        for bottom in [
            Bottom::Message(said.to_owned()),
            Bottom::done(said),
            Bottom::Wrong(said.to_owned()),
        ] {
            app.bottom = bottom;
            assert_eq!(row(&mut app, SIZE), said);
            press_keys(&mut app, "j");
            assert_eq!(row(&mut app, SIZE), before);
        }
        press_keys(&mut app, "q");
        let question = row(&mut app, SIZE);
        assert!(question.ends_with("keep running."), "{question}");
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
        assert!(shown.contains("did not answer within 30s."), "{shown}");
    }

    #[test]
    fn a_key_and_a_click_open_it_and_each_way_out_leaves_the_board_as_it_was() {
        for opens in ["key", "click"] {
            for way in ["esc", "q", "u", "cross", "outside"] {
                let mut app = board([5, 49]);
                let before = render(&mut app, SIZE.0, SIZE.1);
                if opens == "key" {
                    press_keys(&mut app, "u");
                } else {
                    click(&mut app, (SIZE.0 - 5, SIZE.1 - 2));
                }
                assert!(app.shows_usage, "{opens}");
                render(&mut app, SIZE.0, SIZE.1);
                let hits = app.hits.usage.as_ref().unwrap();
                let (frame, cross): (Rect, Rect) = (hits.frame, hits.cross);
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
            assert!(shown.starts_with("+ add a project"), "{shown}");
            assert!(shown.ends_with("claude  5% 3h41m   49% 1d8h"), "{shown}");
            click(&mut app, (size.0 - 5, size.1 - 2));
            assert!(app.shows_usage, "{keys}");
        }
    }

    #[test]
    fn r_asks_again_and_no_other_key_reaches_the_board() {
        let mut app = board([5, 49]);
        press_keys(&mut app, "u");
        app.event(Event::Key(KeyCode::Char('r').into()));
        assert!(matches!(app.asks[..], [Ask::RefreshUsage]));
        app.asks.clear();
        for key in (' '..='~').filter(|key| !matches!(key, 'q' | 'r' | 'u')) {
            app.event(Event::Key(KeyCode::Char(key).into()));
        }
        assert!(app.shows_usage && app.asks.is_empty() && app.bottom == Bottom::Keys);
    }
}
