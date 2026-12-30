//! How much of the plan of each kind of agent is used: in short in the last row of the
//! board, and in full in a dialog.

use std::time::SystemTime;

use nook_protocol::account::{AccountKey, AccountReport};
use nook_protocol::config::Kind;
use nook_protocol::protocol::Request;
use nook_protocol::task::LimitStop;
use nook_protocol::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};

use crate::accounts::{Choice, Said};
use crate::app::{App, Bottom, Layout};
use crate::asker::{Ask, Then};
use crate::card::age;
use crate::form_view::centered;
use crate::parts::{Look, columns, control};
use crate::sign_in;
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::ui_settings::KeyAction;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;

/// What the board says in place of the numbers of Claude Code while there are none. Of
/// another kind it says nothing then.
const NO_NUMBER: &str = "-";

/// The columns of the last row that the usage leaves free at least: an empty one, the
/// button `space more`, which lists all others, and three empty ones around the usage.
const FREE_COLUMNS: u16 = 16;

/// The columns that the usage leaves free if there is a shorter way to say it, at a reached
/// limit or of several kinds: the buttons up to those that approve and reject a task, and
/// the empty ones around.
const DECISION_COLUMNS: u16 = 52;

/// How wide the dialog is at most.
const WIDTH: u16 = 67;

/// Where the name of an account begins in its row.
const NAME_AT: u16 = 4;

/// How far everything about an account is below its row to the right.
const INDENT: u16 = 4;

/// The columns of what a row says of the 5 hours, before what it says of the week.
const PART_WIDTH: u16 = 19;

/// The rows on the screen that the dialog leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// The rows of the dialog around what it says: the borders, an empty one, and the buttons.
const AROUND: u16 = 4;

/// Where the bar of a limit begins in its row, and how wide it is.
const BAR_AT: u16 = 19;
const BAR_WIDTH: u16 = 14;

/// The most rows that a reason takes.
const REASON_ROWS: usize = 4;

impl App {
    /// Does what `key` does while the dialog is open.
    pub(crate) fn usage_key(&mut self, key: KeyEvent) {
        let is_plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let is_asked = self.account_dialog.question.is_some();
        match key.code {
            _ if self.sign_in.is_some() => {
                // It is over, and the agent does not get the keys anymore. Before that, only a
                // click on the button for `ctrl+g` comes here.
                let closes = matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q'));
                if closes || key == control('g') {
                    self.close_sign_in();
                }
            }
            KeyCode::Esc | KeyCode::Char('q' | 'u') if is_plain && !is_asked => {
                self.shows_usage = false;
            }
            KeyCode::Char('r') if is_plain && !is_asked => {
                let then = Then::Tried;
                self.asks.push(Ask::daemon(Request::RefreshUsage, then));
            }
            _ => self.account_key(key),
        }
    }

    /// Closes what is on top: the sign-in, the question, or the dialog.
    pub(crate) fn leave_usage(&mut self) {
        if self.sign_in.is_some() {
            self.close_sign_in();
        } else if self.account_dialog.question.take().is_none() {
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

/// What the daemon knows of the usage of the account `key`.
pub(crate) fn usage_of(app: &App, key: AccountKey) -> Option<&Usage> {
    let mut usages = app.usage.iter().flatten();
    usages.find(|usage| usage.key() == key)
}

/// The account whose limit it is.
pub(crate) fn account_of(stop: &LimitStop) -> AccountKey {
    AccountKey {
        kind: stop.limit.agent,
        id: stop.account,
    }
}

/// Whether the limit at which an agent stopped still holds. It does not after its end, if that is
/// known, and if the agent said later that the limit is not even near, or that credits pay now. A
/// share that is only a little too low can be from right before the limit.
pub(crate) fn still_holds(app: &App, stop: &LimitStop) -> bool {
    let numbers = usage_of(app, account_of(stop)).and_then(|it| it.numbers(app.clock));
    let is_taken_back = numbers.is_some_and(|(at, report)| {
        let mut limits = report.limits.iter();
        let is_free = limits.any(|limit| limit.kind == stop.limit.kind && !limit.is_near);
        at > stop.at && (is_free || report.credits == Some(true))
    });
    stop.limit.ends_at.is_none_or(|end| end > app.clock) && !is_taken_back
}

/// When an agent of the account `key` can work again, also for a person, if a limit is reached
/// that stops every agent of the account. A limit of only one model does not. The task that
/// stopped says it before the agent is asked again, whichever project it is of.
fn reached_until(app: &App, key: AccountKey) -> Option<(SystemTime, String)> {
    let stops_all = |kind| kind != LimitKind::Other;
    let tasks = app.spaces.iter().flat_map(|space| space.live.tasks());
    let stopped = tasks
        .filter_map(|task| task.stopped_at_limit)
        .filter(|stop| account_of(stop) == key)
        .filter(|stop| stops_all(stop.limit.kind) && still_holds(app, stop))
        .filter_map(|stop| stop.limit.ends_at);
    let numbers = usage_of(app, key).and_then(|it| it.numbers(app.clock));
    let report = numbers.map(|(_, report)| report);
    let told = report
        .filter(|report| report.credits != Some(true))
        .into_iter()
        .flat_map(|report| &report.limits)
        .filter(|limit| stops_all(limit.kind) && limit.percent >= 100 && !limit.is_over(app.clock))
        .filter_map(|limit| limit.resets_at);
    let at = stopped.chain(told).max()?;
    Some((at, app.now().clock(at)?))
}

/// A kind of agent that a project uses, as far as is known.
struct Used<'a> {
    kind: Kind,
    /// What the board calls it: the program, and the account that new agents of the shown project
    /// use if there are several. What follows is about that account.
    name: String,
    /// When its agents can work again, if a limit is reached, see [`reached_until`].
    until: Option<(SystemTime, String)>,
    /// What it told, if that is still true.
    report: Option<&'a Report>,
}

/// The kinds of agents that are used, always in the same order.
fn used(app: &App) -> Vec<Used<'_>> {
    let all = Kind::all().filter_map(|kind| {
        let key = app.account_of_new(kind);
        let usage = usage_of(app, key);
        let until = reached_until(app, key);
        let is_used = until.is_some() || usage.is_some_and(Usage::is_used);
        let account = app.accounts.find(key);
        let account = account.filter(|_| app.accounts.has_several(kind));
        is_used.then(|| Used {
            kind,
            name: account.map_or_else(
                || kind.program().to_owned(),
                |account| format!("{} {}", kind.program(), account.name),
            ),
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
        all.find(|parts| {
            width_of(&[(self.name.clone(), parts.clone())]) + DECISION_COLUMNS <= width
        })
        .unwrap_or_else(|| self.parts(app.clock, Detail::One))
    }
}

/// How wide the board says this. Two empty cells are after each name, and three between the
/// parts and between the kinds.
fn width_of(all: &[(String, Vec<Part>)]) -> u16 {
    let widths = all.iter().map(|(name, parts)| {
        let parts = parts.iter().map(|(text, _)| columns(text) + 3);
        columns(name) + 2 + parts.sum::<u16>()
    });
    widths.sum::<u16>().saturating_sub(3)
}

/// What a row of the board that is `width` wide says of each kind. If there is no room for
/// all of them in any [`Detail`], it is the one that the user should notice most: one at a
/// limit, then one that is near a limit, then the first.
fn on_a_row(app: &App, width: u16) -> Vec<(String, Vec<Part>)> {
    let used = used(app);
    // Nobody knows whether agents that cannot tell their usage can work.
    let is_only_one = app.accounts.without_usage.is_empty()
        && matches!(&used[..], [it] if !app.accounts.has_several(it.kind));
    let says_something = |it: &&Used<'_>| !it.parts(app.clock, Detail::Both).is_empty();
    let shown: Vec<_> = used.iter().filter(says_something).collect();
    if shown.len() > 1 {
        let details = [Detail::Both, Detail::One, Detail::Share].into_iter();
        let mut ways = details.map(|detail| {
            let all = shown.iter();
            all.map(|it| (it.name.clone(), it.parts(app.clock, detail)))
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
    let alone = first.map(|it| (it.name.clone(), it.parts_alone(app, width, is_only_one)));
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
    ui.hits.push((rest, Does::Action(KeyAction::Usage)));
    let theme = ui.theme();
    let name = if ui.look.is_over(rest) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Dim)
    };
    for (kind, parts) in &all {
        ui.put_next(&mut rest, kind, name);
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

/// Says the usage above the last row of the window in `area`, which is open in place of the board,
/// and how much is `out_of_view` before it. While a message is there, that has the row.
pub(crate) fn in_a_window(app: &App, ui: &mut Ui<'_>, area: Rect, out_of_view: &str) {
    let is_free = match app.bottom {
        Bottom::Keys => true,
        // Without hints, there is only one row for all of it.
        Bottom::Waits(_) | Bottom::Find(_) | Bottom::Command(_) => ui.look.has_hints,
        Bottom::Message(_) | Bottom::Done { .. } | Bottom::Wrong(_) | Bottom::Leave(_) => false,
    };
    // A window without a body has where the task stands in that row.
    if !is_free || area.height <= 4 {
        return;
    }
    let mut row = area.row(area.height - ui.last_rows());
    on_the_board(app, ui, &mut row);
    ui.put_last(&mut row.inset(), out_of_view, ui.theme().fg(Hue::Dim));
}

/// One row of the dialog.
enum Line<'a> {
    /// The kind of the agent, and at the right how old the numbers of the account are that new
    /// agents use.
    Head(Kind, String),
    /// One account, with its usage in short.
    Account(&'a AccountReport, Vec<Part>),
    /// Adds an account of this kind.
    Add(Kind),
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

/// What the head of a kind says that cannot tell its usage.
const NOT_KNOWN: &str = "Nook does not know its usage";

impl Line<'_> {
    /// What the row is as a choice, if the keys can be on it.
    fn choice(&self) -> Option<Choice> {
        match self {
            Self::Account(account, _) => Some(Choice::Account(account.key)),
            Self::Add(kind) => Some(Choice::Add(*kind)),
            Self::Head(..) | Self::Limit(_) | Self::Credits(_) | Self::Text(..) => None,
        }
    }
}

/// What the row of the account `key` says of its usage. The first part is about the 5 hours, or
/// that a limit is reached, and the second one about the week.
fn of_account(app: &App, key: AccountKey) -> Vec<Part> {
    let usage = usage_of(app, key);
    let report = usage.and_then(|it| it.numbers(app.clock)).map(|it| it.1);
    let until = reached_until(app, key);
    let limits = [("5h", LimitKind::FiveHours), ("week", LimitKind::Week)];
    let parts = limits.into_iter().filter_map(|(name, kind)| {
        let mut limits = report?.limits.iter();
        let limit = limits.find(|it| it.kind == kind && !it.is_over(app.clock))?;
        // The limit that is reached says so itself.
        let is_shown = until.is_none() || (kind == LimitKind::Week && limit.percent < 100);
        let mark = if limit.is_near { "! " } else { "" };
        let percent = format!("{mark}{}%", limit.percent);
        let at = limit.resets_at.map_or_default(|at| left(at, app.clock));
        is_shown.then(|| (format!("{name} {percent:>5} {at}"), limit.is_near))
    });
    let parts: Vec<_> = parts.collect();
    if let Some((_, until)) = until {
        let reached = (format!("! limit until {until}"), true);
        return [reached].into_iter().chain(parts).collect();
    }
    if !parts.is_empty() {
        return parts;
    }
    let Some(usage) = usage else {
        return Vec::new();
    };
    let why = match &usage.answer {
        _ if usage.asking => "asking…",
        None => "not asked yet",
        Some(answer) => match answer.finding {
            Finding::Unavailable { .. } => UNAVAILABLE,
            Finding::Reported(_) | Finding::NotUsed => return Vec::new(),
        },
    };
    vec![(why.to_owned(), false)]
}

/// What the dialog says: a section for each kind that is used or has several accounts, and then
/// which limits are reached. Only a kind that `is_detailed` has every limit of the account that
/// new agents use.
fn lines(
    app: &App,
    look: Look,
    room: usize,
    is_detailed: impl Fn(Kind) -> bool,
) -> Vec<(u16, Line<'_>)> {
    let theme = look.theme;
    let text = |text: &str| (0, Line::Text(text.to_owned(), theme.fg(Hue::Text)));
    let own = usize::from(INDENT);
    let mut all = Vec::new();
    if let Some(problem) = &app.accounts.problem {
        let said = failure("accounts unavailable", problem, look, room);
        all.extend(said.into_iter().map(|line| (0, line)));
    }
    if let Some(usages) = &app.usage {
        for kind in Kind::all().filter(|kind| app.shows_accounts_of(*kind)) {
            if !all.is_empty() {
                all.push(text(""));
            }
            let chosen = app.accounts.chosen(kind);
            let usage = usage_of(app, chosen);
            let hint = if kind.usage().is_none() {
                NOT_KNOWN.to_owned()
            } else {
                usage.map_or_default(|it| hint(it, app))
            };
            all.push((0, Line::Head(kind, hint)));
            let details = usage.filter(|_| is_detailed(kind));
            let mut details =
                details.map_or_default(|it| details_of(it, app.clock, look, room - own));
            for account in app.accounts.of(kind) {
                let is_chosen = account.key == chosen;
                let parts = if account.is_left_over {
                    vec![("! left over".to_owned(), true)]
                } else {
                    of_account(app, account.key)
                };
                all.push((0, Line::Account(account, parts)));
                if is_chosen {
                    all.extend(details.drain(..).map(|line| (INDENT, line)));
                }
            }
            all.extend(details.into_iter().map(|line| (INDENT, line)));
            if app.accounts.of(kind).next().is_some() {
                all.push((0, Line::Add(kind)));
            }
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
        let said = failure(UNAVAILABLE, reason, look, room);
        all.extend(said.into_iter().map(|line| (0, line)));
    }
    // The numbers can be from before the limit. Of several accounts, the row of each says it.
    let used = used(app);
    for it in used.iter().filter(|it| !app.accounts.has_several(it.kind)) {
        if let Some((_, until)) = &it.until {
            let who = if used.len() == 1 && app.accounts.without_usage.is_empty() {
                "No agent".to_owned()
            } else {
                format!("No agent of {}", it.kind.title())
            };
            let text = format!("{who} can work until {until}.");
            all.push((0, Line::Text(text, theme.bold(Hue::Yellow))));
        }
    }
    all
}

/// How old the numbers of `usage` are, and whether they are asked for now.
fn hint(usage: &Usage, app: &App) -> String {
    let numbers = usage.numbers(app.clock);
    // The numbers have an age of their own if a later try failed.
    let answered = usage.answer.as_ref().map(|answer| answer.at);
    let updated = numbers.map(|(at, _)| at).or(answered);
    let updated = updated.map(|at| format!("updated {} ago", age(at, app.clock)));
    match updated {
        Some(updated) if usage.asking && numbers.is_some() => format!("{updated}, asking…"),
        _ if usage.asking => "asking…".to_owned(),
        updated => updated.unwrap_or_default(),
    }
}

/// Everything that is known of the usage of the account that new agents use.
fn details_of(usage: &Usage, now: SystemTime, look: Look, room: usize) -> Vec<Line<'_>> {
    let theme = look.theme;
    let numbers = usage.numbers(now);
    let mut all = Vec::new();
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

/// What is below the accounts: what the question says and the rows of its field, or what the
/// row with the keys means. All rows get as much room, so that nothing moves with the keys. The
/// dialog has at most `most` rows, and the accounts come first.
fn below(app: &App, look: Look, room: usize, most: u16) -> (Vec<Said>, u16) {
    if let Some(question) = &app.account_dialog.question {
        let said = app.about_question(question, look, room);
        return (said, question.field_rows());
    }
    let accounts = lines(app, look, room, |_| false).len();
    // An empty row is between them.
    let rows = usize::from(most.saturating_sub(AROUND + 1)).saturating_sub(accounts);
    let about = |choice| app.about_choice(choice, look, (room, rows));
    let mut said = app.account_choice().map_or_else(Vec::new, about);
    let all = app.account_choices().into_iter();
    let most = all.map(|choice| about(choice).len()).max();
    said.resize(most.unwrap_or(0), Said::default());
    (said, 0)
}

/// Draws the dialog in the middle of `screen`, if it is open, or the sign-in that is over it.
/// Returns where the cursor is.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    if !app.shows_usage {
        return None;
    }
    if let Some(sign_in) = &app.sign_in {
        return sign_in::draw(sign_in, app.selection.as_mut(), ui, screen);
    }
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4).max(INDENT));
    let most = screen.height.saturating_sub(FREE_ROWS);
    let (said, field_rows) = below(app, ui.look, room, most);
    let mut below_rows = u16::try_from(said.len()).unwrap_or(0) + field_rows;
    // The one above it is empty.
    below_rows += u16::from(below_rows > 0);
    let around = below_rows + AROUND;
    let choice = app.account_choice();
    let fits = |lines: &Vec<_>| lines.len() + usize::from(around) <= usize::from(most);
    let has_keys = |kind| choice.is_some_and(|choice| choice.kind() == kind);
    let lines = Some(lines(app, ui.look, room, |_| true)).filter(fits);
    let is_whole = lines.is_some();
    let lines = lines.unwrap_or_else(|| {
        let fewer = self::lines(app, ui.look, room, has_keys);
        // The accounts are what the keys are for.
        Some(fewer).filter(fits).unwrap_or_else(|| {
            let is_only = app.account_choices().is_empty();
            self::lines(app, ui.look, room, |_| is_only)
        })
    });
    let wanted = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let height = wanted.saturating_add(around).min(most);
    let frame = centered(screen, width, height);
    let mut inner = ui.dialog(screen, frame, ("Usage and accounts", Hue::Blue));
    let buttons = match &app.account_dialog.question {
        Some(question) => question.buttons().to_vec(),
        None => app.buttons_of_choice(choice),
    };
    ui.buttons(inner.take_bottom(1).inset(), &buttons);
    inner.take_bottom(1);
    inner.take_left(1);
    if !is_whole {
        ui.hint(frame, "a larger window shows more");
    }
    let mut about = inner.take_bottom(below_rows);
    about.take_right(1);
    about.take_top(1);
    let field = about.take_bottom(field_rows);
    for ((text, style), row) in said.iter().zip(about.rows()) {
        ui.put(row, text, *style);
    }
    let names = app.accounts.accounts.iter().map(|it| columns(&it.name));
    let parts_at = NAME_AT + names.max().unwrap_or(0) + 2;
    // The row with the keys is there also if not all of them fit.
    let has_keys = |(_, line): &(u16, Line<'_>)| choice.is_some() && line.choice() == choice;
    let last = lines.iter().position(has_keys).map_or(0, |at| at + 1);
    let (above, shown) = lines.split_at(last.saturating_sub(inner.height.into()));
    let choices = above.iter().filter_map(|(_, line)| line.choice());
    let mut at = choices.count();
    for ((indent, line), mut row) in shown.iter().zip(inner.rows()) {
        if let Some(own) = line.choice() {
            draw_choice(ui, row, (at, choice == Some(own)));
            at += 1;
        }
        row.take_left(*indent);
        match line {
            Line::Head(kind, hint) => {
                row.take_right(1);
                ui.put_last(&mut row, hint, dim);
                ui.put(row, kind.title(), theme.bold(Hue::Text));
            }
            Line::Account(account, parts) => draw_account(ui, row, (account, parts), parts_at),
            Line::Add(_) => {
                row.take_left(NAME_AT);
                ui.put(row, "+ add an account", dim);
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
    let question = app.account_dialog.question.as_mut();
    question.and_then(|question| question.draw_field(ui, field))
}

/// Draws the ground of the row that is the choice at the place `at`, and its mark if it
/// `has_keys`.
fn draw_choice(ui: &mut Ui<'_>, mut row: Rect, (at, has_keys): (usize, bool)) {
    row.take_right(1);
    ui.row_ground(row, has_keys);
    ui.hits.push((row, Does::Pick(at)));
    if has_keys {
        ui.put(row, "›", ui.theme().bold(Hue::Blue));
    }
}

/// Draws an account and its usage in short, which begins at the column `parts_at`.
fn draw_account(
    ui: &mut Ui<'_>,
    mut row: Rect,
    (account, parts): (&AccountReport, &[Part]),
    parts_at: u16,
) {
    let theme = ui.theme();
    let mut name = row.take_left(parts_at);
    name.take_left(2);
    let mark = if account.is_chosen { "●" } else { " " };
    ui.put_next(&mut name, mark, theme.fg(Hue::Green));
    name.take_left(1);
    ui.put(name, &account.name, theme.fg(Hue::Text));
    for (text, stands_out) in parts {
        let style = if *stands_out {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Dim)
        };
        let used = ui.put_next(&mut row, text, style).width;
        row.take_left(PART_WIDTH.saturating_sub(used).max(2));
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
    if let Some(time) = resets.and_then(|at| app.now().clock(at)) {
        ui.put(row, &time, dim);
    }
}

#[cfg(test)]
mod tests;
