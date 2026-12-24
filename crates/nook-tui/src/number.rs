//! The numbers of pull requests and issues, which can be clicked, and the dialog with what
//! Nook knows about one of them.
//!
//! Only a number that Nook itself writes can be clicked. One in a text that an agent or a
//! person wrote can be about anything.

use nook_client::text::one_line;
use nook_core::dependency::BlockerStatus;
use nook_core::event::NoteIssue;
use nook_core::issue::Issue;
use nook_core::issue::known::IssueRef;
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::app::{App, Bottom};
use crate::asked::all_lines;
use crate::canvas::Canvas;
use crate::details::{Details, KnownPullRequest, pull_request_text};
use crate::dialog::{pager_rows, silence};
use crate::doc::{Breaks, Doc, LineKind, Pager};
use crate::form_view::{WIDTH, centered};
use crate::input::LETTER_HINT;
use crate::issues::GITHUB;
use crate::parts::{Button, Look, columns};
use crate::text::fit_end;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// The rows on the screen that the dialog leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// The rows of the dialog that are not for the text: the border, the link, the keys, and an
/// empty row above each of these two.
const OTHER_ROWS: u16 = 6;

/// What is said about the text of an issue that a task is from.
const RECORDED: &str = "Nook recorded this text when the task started. It can be old.";

/// What a number on the screen names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Numbered {
    /// The pull request of a task, with its number.
    PullRequest(TaskId, u64),
    /// The issue that a task is from, with its number.
    Asked(TaskId, u64),
    /// The issue that was opened from a note of a task.
    FromNote(TaskId, NoteIssue),
    /// An issue without a task that blocks the issue of a task.
    Blocker(TaskId, IssueRef),
    /// An open issue to start a task from, as GitHub has just given it.
    Listed(Issue),
}

/// What the dialog says about a number.
pub(crate) struct About {
    lines: Vec<(LineKind, String)>,
    /// Its page on GitHub.
    url: String,
}

/// The dialog, while it is open.
#[derive(Debug)]
pub(crate) struct NumberDialog {
    pub(crate) about: Numbered,
    lines: Vec<(LineKind, String)>,
    pager: Pager,
}

impl Numbered {
    pub(crate) fn pull_request_of(overview: &Task) -> Option<Self> {
        let open = overview.pull_request.as_ref()?;
        Some(Self::PullRequest(overview.id, open.number))
    }

    pub(crate) fn issue_of(overview: &Task) -> Option<Self> {
        let issue = overview.issue.as_ref()?;
        Some(Self::Asked(overview.id, issue.number))
    }

    /// The pull request, if the reason of the task can name it. Only a reason that Nook
    /// wrote names it, and before anything that is not from Nook.
    pub(crate) fn in_reason(overview: &Task) -> Option<Self> {
        let names_it = matches!(overview.state, TaskState::Passed | TaskState::Merged);
        Self::pull_request_of(overview).filter(|_| names_it)
    }

    fn number(&self) -> u64 {
        match self {
            Self::PullRequest(_, number) | Self::Asked(_, number) => *number,
            Self::FromNote(_, issue) => issue.number,
            Self::Blocker(_, issue) => issue.number,
            Self::Listed(issue) => issue.number,
        }
    }

    /// How it is called in the few words of a message.
    pub(crate) fn name(&self) -> String {
        let kind = match self {
            Self::PullRequest(..) => "PR",
            _ => "issue",
        };
        format!("{kind} #{}", self.number())
    }

    /// How it is called at the top of the dialog.
    fn title(&self) -> String {
        match self {
            Self::PullRequest(_, number) => format!("pull request #{number}"),
            _ => self.name(),
        }
    }
}

/// Makes the number of `of` a link where it is first in `text`, which was drawn from
/// (`x`, `y`) on. The word before it that says what it is belongs to the link. A number
/// that was cut is none.
pub(crate) fn link(
    canvas: &mut Canvas<'_>,
    look: Look,
    (x, y, text): (u16, u16, &str),
    of: &Numbered,
    hits: &mut Vec<(Rect, Does)>,
) {
    let number = format!("#{}", of.number());
    let Some(at) = text.find(&number) else {
        return;
    };
    let words = ["PR ", "issue ", "Issue ", "sync ", "pull request "];
    let mut before = words.iter().filter_map(|it| text[..at].strip_suffix(it));
    let start = before.next().map_or(at, str::len);
    let area = Rect {
        x: x + columns(&text[..start]),
        y,
        width: columns(&text[start..at + number.len()]),
        height: 1,
    };
    let area = canvas.underline(area, look.is_over(area));
    if !area.is_empty() {
        hits.push((area, Does::Number(of.clone())));
    }
}

/// The same for a number in the `title` of `frame`, as [`titled`] has drawn it.
pub(crate) fn link_in_title(ui: &mut Ui<'_>, (frame, title): (Rect, &str), of: &Numbered) {
    let shown = fit_end(title, usize::from(frame.width).saturating_sub(6));
    link(
        &mut ui.canvas,
        ui.look,
        (frame.x + 3, frame.y, &shown),
        of,
        ui.hits,
    );
}

/// The same for `issue` in the lines of `pager` that name it, as they were drawn in `area`.
pub(crate) fn link_lines(ui: &mut Ui<'_>, area: Rect, pager: &mut Pager, issue: &Numbered) {
    let rows = pager.view(usize::from(area.width), usize::from(area.height), None);
    for (row, y) in rows.iter().zip(area.y..) {
        // The rest of a long line can be the title of the issue.
        if row.from == 0 && pager.doc.line_kind(row.line) == LineKind::Issue {
            let text = (area.x, y, row.text.as_str());
            link(&mut ui.canvas, ui.look, text, issue, ui.hits);
        }
    }
}

fn blank() -> (LineKind, String) {
    (LineKind::Plain, String::new())
}

fn quiet(text: &str) -> (LineKind, String) {
    (LineKind::Quiet, text.to_owned())
}

/// The title and the text of `issue`, with `note` between them if there is one.
fn issue_lines(issue: &Issue, note: Option<&str>) -> Vec<(LineKind, String)> {
    let mut lines = vec![(LineKind::Plain, one_line(&issue.title))];
    lines.extend(note.map(quiet));
    lines.push(blank());
    if issue.body.trim().is_empty() {
        lines.push(quiet("It has no text."));
    } else {
        lines.extend(all_lines(LineKind::Plain, &issue.body));
    }
    lines
}

/// The page of `issue`, which blocks that of `overview`. One that does not name its
/// repository is in that of the issue of the task. Empty if that is not known.
fn page_of(issue: &IssueRef, overview: &Task) -> String {
    let number = issue.number;
    if let Some(repository) = &issue.repository {
        return format!("{GITHUB}{repository}/issues/{number}");
    }
    let own = overview.issue.as_ref();
    let list = own.and_then(|own| own.url.rsplit_once('/'));
    list.map_or_else(String::new, |(list, _)| format!("{list}/{number}"))
}

fn doc_of(lines: &[(LineKind, String)]) -> Doc {
    let lines = lines.iter().map(|(kind, text)| (*kind, text.as_str()));
    Doc::styled(lines).broken(Breaks::BetweenWords)
}

impl App {
    /// What is known about `number`, or `None` if its task does not have it anymore.
    /// GitHub is not asked for it.
    pub(crate) fn about(&self, number: &Numbered) -> Option<About> {
        let task = |id| self.spaces.shown().live.task(id);
        Some(match number {
            Numbered::PullRequest(id, number) => {
                let overview = task(*id)?;
                let open = overview.pull_request.as_ref();
                let open = open.filter(|open| open.number == *number)?;
                let known = KnownPullRequest {
                    open,
                    status: overview.pull_request_status.as_ref(),
                    problems: overview.pull_request_problems(),
                    readiness: overview.pull_request_readiness(),
                    other_commits: overview.about_other_commits(),
                    issue: overview.issue.as_ref(),
                    branch: &overview.branch,
                    commits: 0,
                };
                let silent = overview.pull_request_unreachable.as_ref();
                let silent = silent.map(|it| one_line(&silence(it, self.clock)));
                let silent = silent.map(|said| (LineKind::Waits, said));
                About {
                    lines: silent
                        .into_iter()
                        .chain(pull_request_text(&known))
                        .collect(),
                    url: open.url.clone(),
                }
            }
            Numbered::Asked(id, number) => {
                let issue = task(*id)?.issue.as_ref();
                let issue = issue.filter(|issue| issue.number == *number)?;
                About {
                    lines: issue_lines(issue, Some(RECORDED)),
                    url: issue.url.clone(),
                }
            }
            Numbered::FromNote(id, issue) => {
                task(*id)?;
                let said = "It was opened from a note of the agent.";
                let known = "Nook knows no more than its number and its page.";
                About {
                    lines: vec![(LineKind::Plain, said.to_owned()), quiet(known)],
                    url: issue.url.clone(),
                }
            }
            Numbered::Blocker(id, issue) => {
                let overview = task(*id)?;
                let mut blockers = overview.blocked_by.iter();
                let blocker = blockers.find(|blocker| blocker.issue == *issue)?;
                if matches!(blocker.status, BlockerStatus::Task { .. }) {
                    return None;
                }
                let why = format!("It blocks the issue of task {id}, and no task is from it.");
                let known = "Nook knows no more than its number, its state, and its page.";
                About {
                    lines: vec![
                        (LineKind::Plain, one_line(&blocker.to_string())),
                        (LineKind::Plain, why),
                        quiet(known),
                    ],
                    url: page_of(issue, overview),
                }
            }
            Numbered::Listed(issue) => About {
                lines: issue_lines(issue, None),
                url: issue.url.clone(),
            },
        })
    }

    /// Opens the dialog about `number`, over everything else.
    pub(crate) fn show_number(&mut self, number: Numbered) {
        let Some(About { lines, .. }) = self.about(&number) else {
            return;
        };
        self.bottom = Bottom::Keys;
        self.number = Some(Box::new(NumberDialog {
            about: number,
            pager: Pager::new(doc_of(&lines), false),
            lines,
        }));
    }

    /// What `P` shows: the number of what is chosen in the details, or else the pull
    /// request of the current task, or else its issue.
    pub(crate) fn current_number(&self) -> Option<Numbered> {
        let overview = self.spaces.shown().live.task(self.current()?)?;
        let details = self.details.as_ref().filter(|_| self.talk.is_none());
        let chosen = details.and_then(Details::current);
        let chosen = chosen.and_then(|item| item.number.clone());
        chosen
            .or_else(|| Numbered::pull_request_of(overview))
            .or_else(|| Numbered::issue_of(overview))
    }

    pub(crate) fn show_current_number(&mut self) {
        match self.current_number() {
            Some(number) => self.show_number(number),
            None => self.say_that_there_is_no_page(),
        }
    }

    /// Opens the page of what the dialog is about in the browser.
    pub(crate) fn open_page_of_number(&mut self) {
        let Some(number) = self.number.as_ref().map(|open| open.about.clone()) else {
            return;
        };
        match self.about(&number) {
            // Nothing but a page is ever passed to the program that opens it.
            Some(About { url, .. }) if url.starts_with(GITHUB) => {
                self.open_in_the_browser(&number.name(), url);
            }
            _ => {
                let name = number.name();
                self.bottom = Bottom::Wrong(format!("The address of {name} is not on GitHub."));
            }
        }
    }

    /// Does what `key` does while the dialog is open.
    pub(crate) fn number_key(&mut self, key: KeyEvent) {
        let Some(open) = &mut self.number else {
            return;
        };
        if key.modifiers == KeyModifiers::CONTROL {
            match key.code {
                KeyCode::Char('d') => open.pager.half_page(true),
                KeyCode::Char('u') => open.pager.half_page(false),
                _ => {}
            }
            return;
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'P') => self.number = None,
            KeyCode::Enter | KeyCode::Char('O') => self.open_page_of_number(),
            KeyCode::Char('j') | KeyCode::Down => open.pager.scroll(1),
            KeyCode::Char('k') | KeyCode::Up => open.pager.scroll(-1),
            KeyCode::Char('g') | KeyCode::Home => open.pager.go_to_start(),
            KeyCode::Char('G') | KeyCode::End => open.pager.go_to_end(),
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    pub(crate) fn scroll_number(&mut self, rows: isize) {
        if let Some(open) = &mut self.number {
            open.pager.scroll(rows);
        }
    }
}

/// Draws the dialog in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(mut open) = app.number.take() else {
        return;
    };
    if let Some(about) = app.about(&open.about) {
        // While the dialog is taken out, nothing covers what is drawn.
        ui.look = app.look_on_top();
        draw_dialog(app, &mut open, about, ui, screen);
    }
    app.number = Some(open);
}

fn draw_dialog(
    app: &App,
    open: &mut NumberDialog,
    About { lines, url }: About,
    ui: &mut Ui<'_>,
    screen: Rect,
) {
    if lines != open.lines {
        // The task went on meanwhile. The user stays where they read.
        open.pager.replace(doc_of(&lines));
        open.lines = lines;
    }
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let most = screen.height.saturating_sub(FREE_ROWS + OTHER_ROWS);
    let room = usize::from(width.saturating_sub(4));
    let rows = open.pager.view(room, usize::from(most), None).len();
    let rows = u16::try_from(rows).unwrap_or(most);
    let height = (rows + OTHER_ROWS).min(screen.height);
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut rest = ui.dialog(screen, frame, (&open.about.title(), Hue::Blue));
    let text = rest.take_top(rows);
    let hint = pager_rows(&mut ui, text, &mut open.pager, (None, None));
    ui.hint(frame, &hint);
    if let Numbered::PullRequest(id, _) = open.about
        && let Some(overview) = app.spaces.shown().live.task(id)
        && let Some(issue) = Numbered::issue_of(overview)
    {
        link_lines(&mut ui, text.inset(), &mut open.pager, &issue);
    }
    let mut link = rest.row(1).inset();
    ui.page_link(link.take_left(columns(&url)), &[&url]);

    let all = [
        Button::new(KeyCode::Enter, "enter", "open on GitHub").filled(Hue::Blue),
        Button::new(KeyCode::Esc, "esc", "close"),
    ];
    let moves = if hint.is_empty() {
        ""
    } else {
        "j k scroll  g G first, last"
    };
    ui.foot(rest.row(3), &all, moves);
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;
    use nook_core::dependency::Blocker;
    use nook_core::event::PullRequest;
    use nook_core::protocol::Response;
    use nook_core::pull_request::PullRequestCheckOutcome;
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::{Event, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Position;
    use ratatui::style::Modifier;

    use super::*;

    use crate::canvas::THIN;
    use crate::card;
    use crate::fixtures::*;
    use crate::parts::{self, control};
    use crate::relations::Relations;
    use crate::session::What;
    use crate::text::width;
    use crate::theme::{Depth, Scheme, Theme};

    const WIDE: (u16, u16) = (120, 34);
    const NARROW: (u16, u16) = (80, 24);
    const PULL_REQUEST: &str = "https://github.com/yournook/app/pull/40";

    fn id(id: u64) -> TaskId {
        TaskId::new(id).unwrap()
    }

    fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
        app.event(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn click(app: &mut App, at: (u16, u16)) {
        mouse(app, MouseEventKind::Down(MouseButton::Left), at);
        mouse(app, MouseEventKind::Up(MouseButton::Left), at);
    }

    fn press(app: &mut App, code: KeyCode) {
        app.event(Event::Key(code.into()));
    }

    /// The screen while the pointer is nowhere.
    fn drawn(app: &mut App, size: (u16, u16)) -> Buffer {
        app.pointer = None;
        render(app, size.0, size.1)
    }

    fn screen(app: &mut App, size: (u16, u16)) -> String {
        text(&drawn(app, size))
    }

    fn cells(buffer: &Buffer, area: Rect) -> String {
        area.positions().map(|at| buffer[at].symbol()).collect()
    }

    /// Where `number` can be clicked, and what is drawn there.
    fn places(app: &mut App, size: (u16, u16), number: &Numbered) -> Vec<(Rect, String)> {
        let buffer = drawn(app, size);
        let found = app.hits.numbers().into_iter();
        found
            .filter(|(_, about)| about == number)
            .map(|(area, _)| (area, cells(&buffer, area)))
            .collect()
    }

    fn said_at(app: &mut App, size: (u16, u16), number: &Numbered) -> Vec<String> {
        let places = places(app, size, number).into_iter();
        places.map(|(_, said)| said).collect()
    }

    /// Clicks the first and the last cell of each place of `number`. Each click opens the
    /// dialog, which has `says`, and changes nothing else.
    #[track_caller]
    fn each_place_opens(app: &mut App, size: (u16, u16), number: &Numbered, says: &[&str]) {
        let before = drawn(app, size);
        let chosen = app.spaces.shown().selected;
        let details = app.details.as_ref().map(|details| details.task);
        let places = places(app, size, number);
        assert!(!places.is_empty(), "{number:?}: {}", text(&before));
        for (area, _) in places {
            for x in [area.x, area.right() - 1] {
                click(app, (x, area.y));
                let open = app.number.as_ref().map(|open| &open.about);
                assert_eq!(open, Some(number));
                assert_eq!(app.spaces.shown().selected, chosen);
                assert_eq!(app.details.as_ref().map(|it| it.task), details);
                let shown = screen(app, size);
                for says in says {
                    assert!(shown.contains(says), "no {says:?} on:\n{shown}");
                }
                press(app, KeyCode::Esc);
                assert_eq!(drawn(app, size), before);
            }
        }
    }

    /// The board of some tasks that have a pull request, an issue, both, or none, with
    /// task 18 chosen. Every card is in view.
    fn board(size: (u16, u16)) -> App {
        let mut tasks = like_the_design_with_pull_requests();
        tasks.retain(|overview| [10, 12, 18, 20, 25].contains(&overview.id.get()));
        let mut app = app(Scheme::Dark, tasks);
        render(&mut app, size.0, size.1);
        choose(&mut app, 18);
        app
    }

    fn choose(app: &mut App, task: u64) {
        app.spaces.shown_mut().select(id(task));
        app.settle_details();
    }

    /// The board with the dialog about the pull request of task 12.
    fn shown(size: (u16, u16)) -> App {
        let mut app = board(size);
        app.show_number(Numbered::PullRequest(id(12), 40));
        drawn(&mut app, size);
        app
    }

    /// The board of one task, which is chosen.
    fn board_of(overview: Task, size: (u16, u16)) -> App {
        let mut app = app(Scheme::Dark, vec![overview]);
        render(&mut app, size.0, size.1);
        app
    }

    /// The dialog about an issue with this text, over the board.
    fn with_text(body: &str, size: (u16, u16)) -> App {
        let overview = Task {
            issue: Some(Issue {
                body: body.to_owned(),
                ..issue(52)
            }),
            ..task(1, TaskState::Failed, "why", 1)
        };
        let mut app = board_of(overview, size);
        press(&mut app, KeyCode::Char('P'));
        drawn(&mut app, size);
        app
    }

    fn frame(app: &App) -> Rect {
        app.hits.window().0
    }

    /// What is in the row `row` of the dialog, where 0 is its border.
    fn row(app: &mut App, size: (u16, u16), row: u16) -> String {
        let frame = frame(app);
        let inside = Rect {
            x: frame.x + 1,
            y: frame.y + row,
            width: frame.width - 2,
            height: 1,
        };
        cells(&drawn(app, size), inside).trim().to_owned()
    }

    fn opened(app: &mut App) -> Vec<String> {
        let asks = app
            .asks
            .drain(..)
            .map(answers::asked)
            .filter_map(|ask| match ask {
                (_, Asked::Open(url)) => Some(url),
                _ => None,
            });
        asks.collect()
    }

    /// Where the button with `code` is in the dialog.
    fn button(app: &App, code: KeyCode) -> (u16, u16) {
        let area = app.hits.button(code).unwrap();
        (area.x, area.y)
    }

    #[test]
    fn a_click_on_the_pull_request_of_a_card_shows_it_and_does_not_choose_the_card() {
        let number = Numbered::PullRequest(id(12), 40);
        let says = [
            "─ pull request #40 ─",
            "Delete accounts never confirmed",
            "changes requested, nook/12 into main",
            "closes issue #47",
            "✓ build",
            "changes requested by mika",
            "Two things before this can go in.",
            PULL_REQUEST,
        ];
        for (size, says) in [(WIDE, &says[..]), (NARROW, &says[..4])] {
            let mut app = board(size);
            // Another card is chosen.
            each_place_opens(&mut app, size, &number, says);
            // Nor does it open the card that is chosen.
            choose(&mut app, 12);
            each_place_opens(&mut app, size, &number, says);
        }
    }

    #[test]
    fn a_click_on_the_issue_of_a_card_shows_what_nook_recorded() {
        let says = [
            "─ issue #52 ─",
            "Login has no rate limit",
            "Nook recorded this text when the task started. It can be old.",
            "Limit the attempts per email address.",
            "https://github.com/yournook/app/issues/52",
        ];
        for size in [WIDE, NARROW] {
            for chosen in [12, 18] {
                let mut app = board(size);
                choose(&mut app, chosen);
                each_place_opens(&mut app, size, &Numbered::Asked(id(18), 52), &says);
            }
        }
    }

    #[test]
    fn a_number_that_nook_writes_is_a_link_on_the_board_and_in_the_lists() {
        let open = Numbered::PullRequest(id(12), 40);
        let asked = Numbered::Asked(id(12), 47);
        // In the steps on the card, and in the reason in the box below.
        let mut wide = board(WIDE);
        assert_eq!(said_at(&mut wide, WIDE, &open), ["PR #40"]);
        choose(&mut wide, 12);
        assert_eq!(said_at(&mut wide, WIDE, &open), ["PR #40", "PR #40"]);
        let places = said_at(&mut wide, WIDE, &asked);
        assert_eq!(places, ["issue #47", "issue #47"]);
        // In the list.
        let mut narrow = board(NARROW);
        assert_eq!(said_at(&mut narrow, NARROW, &open), ["PR #40"]);
        assert_eq!(said_at(&mut narrow, NARROW, &asked), ["#47"]);
        // Among the closed tasks, where nothing behind them can be clicked.
        for size in [WIDE, NARROW] {
            let mut app = board(size);
            press(&mut app, KeyCode::Char('v'));
            let merged = Numbered::PullRequest(id(25), 38);
            assert_eq!(said_at(&mut app, size, &merged), ["PR #38"]);
            assert_eq!(app.hits.numbers().len(), 1);
            let says = ["─ pull request #38 ─", "GitHub was not asked yet"];
            each_place_opens(&mut app, size, &merged, &says);
            assert!(app.closed.is_some());
        }
    }

    #[test]
    fn an_issue_without_a_task_that_blocks_another_opens_from_the_details() {
        let number = Numbered::Blocker(id(8), blocker(9, BlockerStatus::Open).issue);
        let says = [
            "─ issue #9 ─",
            "#9 (open)",
            "It blocks the issue of task 8, and no task is from it.",
        ];
        for size in [WIDE, NARROW] {
            let mut app = related_details(Scheme::Dark, 8);
            press_keys(&mut app, "j");
            each_place_opens(&mut app, size, &number, &says);
            press(&mut app, KeyCode::Enter);
            assert_eq!(app.number.as_ref().unwrap().about, number);
            press(&mut app, KeyCode::Char('O'));
            let page = issue(52).url.replace("/52", "/9");
            assert_eq!(opened(&mut app), [page]);

            // Once it has a task, that is what the task depends on.
            let mut later = app.spaces.shown().live.task(id(8)).unwrap().clone();
            later.blocked_by = vec![blocker(9, BlockerStatus::Task { task: id(6) })];
            put(&mut app, later);
            assert!(app.number.is_none());
            press_keys(&mut app, "j\n");
            assert_eq!(app.details.as_ref().unwrap().task, id(6));
        }
    }

    #[test]
    fn the_details_tell_what_became_of_an_issue_without_a_task() {
        let why = "no answer".to_owned();
        let elsewhere = Blocker {
            issue: IssueRef {
                repository: Some("acme/api".to_owned()),
                number: 5,
            },
            status: BlockerStatus::Open,
        };
        let overview = Task {
            blocked_by: vec![
                elsewhere,
                blocker(6, BlockerStatus::Completed { base_commit: None }),
                blocker(7, BlockerStatus::NotPlanned),
                blocker(8, BlockerStatus::Unreadable { why }),
            ],
            ..waits_for(1, &[], None)
        };
        let shown = results(&overview);
        let mut app = board_of(overview, WIDE);
        open(&mut app, shown, &named);
        let shown = screen(&mut app, WIDE);
        for says in [
            "· issue acme/api#5                  open │",
            "✓ issue #6                        closed │",
            "- issue #7                   not planned │",
            "! issue #8                     not known │",
        ] {
            assert!(shown.contains(says), "{says}\n{shown}");
        }

        // One of another repository has its page there. That of the others is not known.
        for (keys, page) in [
            ("jj", None),
            ("k", Some("https://github.com/acme/api/issues/5")),
        ] {
            press_keys(&mut app, keys);
            press_keys(&mut app, "\n");
            press(&mut app, KeyCode::Char('O'));
            assert_eq!(opened(&mut app).first().map(String::as_str), page);
            press(&mut app, KeyCode::Esc);
        }
    }

    #[test]
    fn a_card_has_the_pull_request_once_in_its_steps_or_else_in_its_reason() {
        let overview = with_status(1, github(), 60);
        let app = app(Scheme::Dark, vec![]);
        for (columns, row) in [(30, 2), (40, 3)] {
            let area = Rect::new(0, 0, columns, 4);
            let mut buffer = Buffer::empty(area);
            let hits = draw_in(&mut buffer, app.look(), |ui| {
                card::draw(ui, area, &overview, false, Relations::default(), now());
            });
            assert_eq!(hits.len(), 1, "{}", text(&buffer));
            assert_eq!(hits[0].0.y, row, "{columns}");
            assert_eq!(hits[0].1, Does::Number(Numbered::PullRequest(id(1), 40)));
            assert_eq!(cells(&buffer, hits[0].0), "PR #40");
        }
    }

    #[test]
    fn a_number_of_a_pull_request_in_the_details_shows_it_and_chooses_nothing() {
        let number = Numbered::PullRequest(id(12), 40);
        let says = ["─ pull request #40 ─", "✓ build"];
        for size in [WIDE, NARROW] {
            let mut app = review_details(Scheme::Dark, size, mika_asks_for_changes());
            // In the status line, in the list, and in the title of the text.
            let places = said_at(&mut app, size, &number);
            assert_eq!(places, ["PR #40", "#40", "pull request #40"]);
            each_place_opens(&mut app, size, &number, &says);
        }
        let mut app = review_details(Scheme::Dark, WIDE, mika_asks_for_changes());
        press(&mut app, KeyCode::Char('G'));
        let places = said_at(&mut app, WIDE, &number);
        assert_eq!(places, ["PR #40", "#40"], "something else is chosen");
        each_place_opens(&mut app, WIDE, &number, &says);
    }

    #[test]
    fn a_number_of_an_issue_in_the_details_shows_it_and_chooses_nothing() {
        for size in [WIDE, NARROW] {
            let (tasks, results) = like_the_design();
            let mut app = app(Scheme::Dark, tasks);
            render(&mut app, size.0, size.1);
            choose(&mut app, 18);
            open(&mut app, results, &text_like_the_design);
            press(&mut app, KeyCode::Char('o'));
            let number = Numbered::Asked(id(18), 52);
            // In the list, in the title of the text, and in its first line.
            let places = said_at(&mut app, size, &number);
            assert_eq!(places, ["#52", "issue #52", "#52"]);
            let says = ["─ issue #52 ─", "Login has no rate limit", "It can be old."];
            each_place_opens(&mut app, size, &number, &says);
        }
        // The pull request says which issue it closes.
        let mut app = review_details(Scheme::Dark, WIDE, github());
        let number = Numbered::Asked(id(12), 47);
        let places = said_at(&mut app, WIDE, &number);
        assert!(places.contains(&"issue #47".to_owned()), "{places:?}");
        each_place_opens(&mut app, WIDE, &number, &["After 30 days."]);
    }

    #[test]
    fn a_number_in_the_title_or_the_text_of_an_issue_is_no_link() {
        let (tasks, mut results) = like_the_design();
        let mut app = app(Scheme::Dark, tasks);
        render(&mut app, WIDE.0, WIDE.1);
        choose(&mut app, 18);
        results.details.issue = Some(Issue {
            // The title goes on in the next row, where the number is.
            title: format!("{} #52", "long ".repeat(12)),
            body: "The same as #52".to_owned(),
            ..issue(52)
        });
        open(&mut app, results, &text_like_the_design);
        press(&mut app, KeyCode::Char('o'));
        let shown = screen(&mut app, WIDE);
        assert!(shown.contains("The same as #52"), "{shown}");
        let places = places(&mut app, WIDE, &Numbered::Asked(id(18), 52));
        let said: Vec<&str> = places.iter().map(|(_, said)| said.as_str()).collect();
        assert_eq!(said, ["#52", "issue #52", "#52"]);
        // The last one is the number before the title.
        assert_eq!(places[2].0.y, places[1].0.y + 1);
    }

    #[test]
    fn the_issue_from_a_note_is_a_link_but_not_a_number_in_the_note() {
        let (overview, mut results) = with_a_note();
        let issue = NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        };
        let run = &mut results.details.agent_runs[0];
        run.issue = Some(issue.clone());
        run.note = Some(note("It hangs, see #61\n\nThis is like #61."));
        let mut app = board_of(overview, WIDE);
        open(&mut app, results, &text_like_the_design);
        let number = Numbered::FromNote(id(11), issue);
        // Beside the note in the list, and above its text.
        let places = said_at(&mut app, WIDE, &number);
        assert_eq!(places, ["issue #61", "Issue #61"]);
        let says = [
            "─ issue #61 ─",
            "It was opened from a note of the agent.",
            "Nook knows no more than its number and its page.",
            "https://github.com/yournook/app/issues/61",
        ];
        each_place_opens(&mut app, WIDE, &number, &says);

        // Once the task is decided, the note is no signal anymore, but still in the list.
        let (overview, mut results) = with_a_note();
        results.details.agent_runs[0].issue = Some(NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        });
        results.details.signals.clear();
        let mut app = board_of(overview, WIDE);
        open(&mut app, results, &text_like_the_design);
        assert_eq!(said_at(&mut app, WIDE, &number)[0], "issue #61");
        each_place_opens(&mut app, WIDE, &number, &says);
    }

    #[test]
    fn a_number_in_the_reason_that_an_agent_or_a_person_wrote_is_no_link() {
        let overview = Task {
            pull_request: Some(pull_request(1)),
            ..task(1, TaskState::Dropped, "PR #40 broke it", 60)
        };
        let mut app = board_of(overview, WIDE);
        press(&mut app, KeyCode::Char('v'));
        let shown = screen(&mut app, WIDE);
        assert!(shown.contains("PR #40 broke it"), "{shown}");
        assert_eq!(app.hits.numbers(), []);
    }

    #[test]
    fn the_status_of_a_conversation_has_the_number_of_the_pull_request() {
        let number = Numbered::PullRequest(id(18), 40);
        let mut app = talking_like_the_design(Scheme::Dark, WIDE);
        assert_eq!(places(&mut app, WIDE, &number), []);
        let running = Task {
            interactive: true,
            ..task(18, TaskState::Running, "", 4)
        };
        let mut app = board_of(running, WIDE);
        talk_to(&mut app, 18, WIDE, b"ready");
        tell(&mut app, What::Message(Response::SessionEnded));
        put(&mut app, with_status(18, github(), 60));
        assert!(app.talk.is_some());
        assert_eq!(said_at(&mut app, WIDE, &number), ["PR #40"]);
        each_place_opens(&mut app, WIDE, &number, &["─ pull request #40 ─"]);
    }

    #[test]
    fn a_number_in_a_dialog_is_a_link_and_the_dialog_is_still_there_afterwards() {
        let number = Numbered::PullRequest(id(12), 40);
        for (key, status, place) in [
            ('m', github(), "pull request #40"),
            ('X', github(), "pull request #40"),
            ('t', mika_asks_for_changes(), "PR #40"),
        ] {
            let mut app = review_details(Scheme::Dark, WIDE, status);
            press_keys(&mut app, &key.to_string());
            // What is behind the dialog cannot be clicked.
            assert_eq!(said_at(&mut app, WIDE, &number), [place], "{key}");
            each_place_opens(&mut app, WIDE, &number, &["─ pull request #40 ─"]);
            assert!(app.form.is_some(), "{key}");
        }
        // The issues to start a task from, and the one that was chosen.
        let mut app = board(WIDE);
        press_keys(&mut app, "n\u{14}");
        let number = Numbered::Listed(issue(63));
        assert_eq!(said_at(&mut app, WIDE, &number), ["#63"]);
        let says = ["─ issue #63 ─", "Add a BOM, or let the user choose"];
        each_place_opens(&mut app, WIDE, &number, &says);
        press(&mut app, KeyCode::Enter);
        let places = said_at(&mut app, WIDE, &number);
        assert_eq!(places, ["issue #63", "issue #63"]);
        // It was just read, so it is not old.
        app.show_number(number);
        assert!(!screen(&mut app, WIDE).contains("It can be old."));
    }

    #[test]
    fn a_push_into_an_open_pull_request_names_it_with_a_link() {
        let overview = Task {
            commit: Some("1a7e".to_owned()),
            ..with_status(11, github(), 60)
        };
        let mut app = board_of(overview, WIDE);
        press(&mut app, KeyCode::Char('p'));
        let Some((form, Asked::PullRequest(..))) = app.asks.pop().map(answers::asked) else {
            panic!("no plan was asked for");
        };
        let plan = Ok(plan(11, Some(40)));
        app.answered(answers::plan(form, plan));
        let number = Numbered::PullRequest(id(11), 40);
        let places = said_at(&mut app, WIDE, &number);
        assert_eq!(places, ["pull request #40", "#40"]);
        each_place_opens(&mut app, WIDE, &number, &["─ pull request #40 ─"]);
    }

    #[test]
    fn every_way_out_leaves_the_screen_as_it_was() {
        let number = Numbered::PullRequest(id(12), 40);
        for size in [WIDE, NARROW] {
            for way in ["esc", "q", "P", "button", "cross", "outside", "above"] {
                let mut app = board(size);
                choose(&mut app, 12);
                let before = drawn(&mut app, size);
                press(&mut app, KeyCode::Char('P'));
                assert_eq!(app.number.as_ref().unwrap().about, number);
                drawn(&mut app, size);
                let (frame, cross) = (frame(&app), app.hits.window().1);
                click(&mut app, (frame.x, frame.y));
                click(&mut app, (frame.right() - 1, frame.bottom() - 1));
                assert!(app.number.is_some(), "a click inside does nothing");
                match way {
                    "esc" => press(&mut app, KeyCode::Esc),
                    "button" => {
                        let at = button(&app, KeyCode::Esc);
                        click(&mut app, at);
                    }
                    "cross" => click(&mut app, (cross.x + 1, cross.y)),
                    "outside" => click(&mut app, (frame.right(), frame.y)),
                    "above" => click(&mut app, (frame.x, frame.y - 1)),
                    key => press_keys(&mut app, key),
                }
                assert!(app.number.is_none(), "{way}");
                assert_eq!(drawn(&mut app, size), before, "{way}");
            }
        }
    }

    #[test]
    fn the_page_on_github_opens_with_a_click_and_with_a_key_and_the_dialog_stays() {
        for size in [WIDE, NARROW] {
            for way in ["enter", "O", "link", "end of link", "button"] {
                let mut app = shown(size);
                let link = app.hits.place(&Does::Page).unwrap();
                assert_eq!(cells(&drawn(&mut app, size), link), PULL_REQUEST);
                match way {
                    "enter" => press(&mut app, KeyCode::Enter),
                    "O" => press(&mut app, KeyCode::Char('O')),
                    "link" => click(&mut app, (link.x, link.y)),
                    "end of link" => click(&mut app, (link.right() - 1, link.y)),
                    _ => {
                        let at = button(&app, KeyCode::Enter);
                        click(&mut app, at);
                    }
                }
                assert_eq!(opened(&mut app), [PULL_REQUEST], "{way}");
                assert!(app.number.is_some(), "{way}");
                let shown = screen(&mut app, size);
                assert!(shown.contains("Opening PR #40 in the browser."), "{shown}");
                click(&mut app, (link.right(), link.y));
                assert!(opened(&mut app).is_empty(), "beside the link");
            }
        }
        let mut app = board(WIDE);
        press(&mut app, KeyCode::Char('P'));
        press(&mut app, KeyCode::Enter);
        let page = "https://github.com/yournook/app/issues/52";
        assert_eq!(opened(&mut app), [page]);
    }

    #[test]
    fn an_address_that_is_not_on_github_is_not_opened() {
        for url in ["file:///etc/passwd", "https://github.com.evil.example/1"] {
            let mut app = app(Scheme::Dark, vec![]);
            app.show_number(Numbered::Listed(Issue {
                url: url.to_owned(),
                ..issue(52)
            }));
            press(&mut app, KeyCode::Enter);
            assert!(opened(&mut app).is_empty(), "{url}");
            let shown = screen(&mut app, WIDE);
            let says = "The address of issue #52 is not on GitHub.";
            assert!(shown.contains(says), "{shown}");
        }
    }

    #[test]
    fn the_key_shows_what_is_chosen_or_the_pull_request_or_the_issue() {
        let about = |app: &mut App| {
            press(app, KeyCode::Char('P'));
            app.number.take().map(|open| open.about.name())
        };
        let mut app = board(WIDE);
        assert_eq!(about(&mut app).as_deref(), Some("issue #52"));
        choose(&mut app, 12);
        assert_eq!(about(&mut app).as_deref(), Some("PR #40"));
        // Without both, it says the same as `O`.
        choose(&mut app, 20);
        assert_eq!(about(&mut app), None);
        let says = "Task 20 has no issue and no pull request on GitHub.";
        assert!(matches!(&app.bottom, Bottom::Wrong(said) if said == says));
        let mut app = review_details(Scheme::Dark, WIDE, github());
        assert_eq!(about(&mut app).as_deref(), Some("PR #40"));
        press(&mut app, KeyCode::Char('o'));
        assert_eq!(about(&mut app).as_deref(), Some("issue #47"));
    }

    #[test]
    fn a_number_is_underlined_without_color_and_bold_under_the_pointer() {
        let is = |app: &mut App, at: (u16, u16), modifier| {
            let buffer = render(app, WIDE.0, WIDE.1);
            buffer[at].modifier.contains(modifier)
        };
        for scheme in [Scheme::Dark, Scheme::Light, Scheme::Plain] {
            let mut app = board(WIDE);
            app.theme = Theme::new(scheme, Depth::Exact);
            let number = Numbered::Asked(id(12), 47);
            let (area, _) = places(&mut app, WIDE, &number)[0];
            for x in area.left()..area.right() {
                assert!(is(&mut app, (x, area.y), Modifier::UNDERLINED));
            }
            for beside in [area.x - 1, area.right()] {
                assert!(!is(&mut app, (beside, area.y), Modifier::UNDERLINED));
            }
            let first = (area.x, area.y);
            assert!(!is(&mut app, first, Modifier::BOLD));
            app.pointer = Some(Position::new(area.right() - 1, area.y));
            assert!(is(&mut app, first, Modifier::BOLD));
            app.pointer = Some(Position::new(area.right(), area.y));
            assert!(!is(&mut app, first, Modifier::BOLD));
        }
        let mut app = shown(WIDE);
        let link = app.hits.place(&Does::Page).unwrap();
        let at = (link.x, link.y);
        assert_eq!(drawn(&mut app, WIDE)[at].modifier, Modifier::UNDERLINED);
        app.pointer = Some(Position::new(link.x, link.y));
        let buffer = render(&mut app, WIDE.0, WIDE.1);
        assert_eq!(buffer[at].modifier, Modifier::UNDERLINED | Modifier::BOLD);
    }

    #[test]
    fn nothing_behind_the_dialog_is_under_the_pointer_or_can_be_clicked() {
        let mut app = board(WIDE);
        let number = Numbered::Asked(id(12), 47);
        let (area, _) = places(&mut app, WIDE, &number)[0];
        app.show_number(number);
        let without = drawn(&mut app, WIDE);
        app.pointer = Some(area.as_position());
        assert_eq!(render(&mut app, WIDE.0, WIDE.1), without);

        // It is also over a dialog that asks before something is done.
        let mut app = board(NARROW);
        press_keys(&mut app, "n\u{14}");
        drawn(&mut app, NARROW);
        let (_, cross) = app.hits.window();
        app.show_number(Numbered::Listed(issue(61)));
        let without = drawn(&mut app, NARROW);
        let frame = frame(&app);
        assert!(!frame.contains(cross.as_position()), "both can be seen");
        app.pointer = Some(cross.as_position());
        assert_eq!(render(&mut app, NARROW.0, NARROW.1), without);
        let buttons = app.hits.buttons().into_iter().map(|(area, _)| area);
        let numbers = app.hits.numbers().into_iter().map(|(area, _)| area);
        for area in buttons.chain(numbers) {
            assert!(frame.contains(area.as_position()), "{area}");
        }
        // The first click closes only what is on top.
        click(&mut app, (cross.x + 1, cross.y));
        assert!(app.number.is_none() && app.form.is_some());
    }

    #[test]
    fn a_link_is_where_the_number_is_after_text_in_any_language() {
        let of = Numbered::PullRequest(id(1), 40);
        let app = app(Scheme::Dark, vec![]);
        let found = |said: &str, clip: u16| {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 1));
            let mut hits = Vec::new();
            let mut canvas = Canvas::new(&mut buffer);
            let mut canvas = canvas.within(Rect::new(0, 0, clip, 1));
            link(&mut canvas, app.look(), (3, 0, said), &of, &mut hits);
            let areas = hits.into_iter().map(|(area, _)| (area.x, area.width));
            areas.collect::<Vec<_>>()
        };
        assert_eq!(found("検索 PR #40 ok", 60), [(8, 6)]);
        assert_eq!(found("✓PR #40", 60), [(4, 6)]);
        assert_eq!(found("#40", 60), [(3, 3)]);
        assert_eq!(found("pull request #40", 60), [(3, 16)]);
        assert_eq!(found("Issue #40 was", 60), [(3, 9)]);
        assert_eq!(found("closes issue #40", 60), [(10, 9)]);
        // A part that cannot be seen cannot be clicked.
        assert_eq!(found("PR #40", 8), [(3, 5)]);
        assert_eq!(found("PR #40", 3), []);
        // A number that was cut, and another one.
        assert_eq!(found("PR #4…", 60), []);
        assert_eq!(found("PR #41", 60), []);
    }

    #[test]
    fn a_title_that_was_cut_has_its_link_where_the_number_is() {
        let of = Numbered::Asked(id(1), 52);
        let area = Rect::new(2, 1, 20, 3);
        let app = app(Scheme::Dark, vec![]);
        for title in ["issue #52", "New issue #52?", "A new issue #52?"] {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 24, 5));
            let mut hits = Vec::new();
            let mut canvas = Canvas::new(&mut buffer);
            let style = app.theme.fg(Hue::Line);
            parts::titled(&mut canvas, area, &THIN, style, (title, style));
            let mut ui = Ui {
                canvas,
                look: app.look(),
                hits: &mut hits,
            };
            link_in_title(&mut ui, (area, title), &of);
            assert_eq!(hits.len(), 1, "{title}");
            let found = cells(&buffer, hits[0].0);
            assert_eq!(found, "issue #52", "{title}: {}", text(&buffer));
        }
    }

    #[test]
    fn the_dialog_is_76_columns_wide_and_as_high_as_its_text() {
        for (columns, wide, x) in [(120, 76, 22), (80, 76, 2), (79, 75, 2), (40, 36, 2)] {
            let frame = frame(&with_text("One line.", (columns, 34)));
            assert_eq!((frame.width, frame.x), (wide, x), "{columns}");
        }
        // Three rows are above the text, 6 are around it, and 3 of the screen stay free.
        for (lines, height) in [(1, 10), (2, 11), (12, 21), (13, 21), (100, 21)] {
            let mut app = with_text(&vec!["line"; lines].join("\n"), NARROW);
            let shown = screen(&mut app, NARROW);
            assert_eq!(frame(&app).height, height, "{lines}: {shown}");
            let scrolls = shown.contains("j k scroll  g G first, last");
            assert_eq!(scrolls, lines > 12, "{lines}: {shown}");
        }
        let mut app = with_text("One line.", NARROW);
        let rows: Vec<String> = (1..9).map(|at| row(&mut app, NARROW, at)).collect();
        assert_eq!(
            rows,
            [
                "Login has no rate limit",
                "Nook recorded this text when the task started. It can be old.",
                "",
                "One line.",
                "",
                "https://github.com/yournook/app/issues/52",
                "",
                "enter open on GitHub   esc close",
            ]
        );
        // A small window has what fits.
        for size in [(1, 1), (4, 3), (12, 5), (30, 8), (40, 12)] {
            let mut app = with_text("One line.", WIDE);
            drawn(&mut app, size);
        }
    }

    #[test]
    fn a_long_text_scrolls_with_the_keys_and_with_the_wheel() {
        let lines: Vec<String> = (1..=100).map(|line| format!("line {line}.")).collect();
        let mut app = with_text(&lines.join("\n"), NARROW);
        // Three rows are above the text, and 15 are shown.
        let title = "Login has no rate limit";
        assert_eq!(row(&mut app, NARROW, 1), title);
        for (keys, says) in [
            ("jjj", "line 1."),
            ("j", "line 2."),
            ("k", "line 1."),
            ("G", "line 86."),
            ("g", title),
        ] {
            press_keys(&mut app, keys);
            assert_eq!(row(&mut app, NARROW, 1), says, "{keys}");
        }
        for (code, says) in [
            (KeyCode::End, "line 86."),
            (KeyCode::Up, "line 85."),
            (KeyCode::Down, "line 86."),
            (KeyCode::Home, title),
        ] {
            press(&mut app, code);
            assert_eq!(row(&mut app, NARROW, 1), says, "{code:?}");
        }
        for (key, says) in [('d', "line 5."), ('u', title)] {
            app.event(Event::Key(control(key)));
            assert_eq!(row(&mut app, NARROW, 1), says, "{key}");
        }
        for (kind, says) in [
            (MouseEventKind::ScrollDown, "line 1."),
            (MouseEventKind::ScrollDown, "line 4."),
            (MouseEventKind::ScrollUp, "line 1."),
        ] {
            mouse(&mut app, kind, (40, 12));
            assert_eq!(row(&mut app, NARROW, 1), says);
        }
        // Other keys do nothing, also those of the dialog with a modifier.
        let alt = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT);
        for key in [control('j'), control('q'), alt, KeyCode::Char('n').into()] {
            app.event(Event::Key(key));
            assert_eq!(row(&mut app, NARROW, 1), "line 1.");
        }
        assert!(app.form.is_none());
        // `shift` is one that a terminal can tell for a capital letter.
        let shift = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        app.event(Event::Key(shift));
        assert_eq!(row(&mut app, NARROW, 1), "line 86.");
    }

    #[test]
    fn keys_and_pasted_text_do_not_go_to_what_is_behind_the_dialog() {
        let mut app = board(WIDE);
        press_keys(&mut app, "nFix it");
        let number = Numbered::Asked(id(18), 52);
        app.show_number(number.clone());
        app.event(Event::Paste("pasted".to_owned()));
        press(&mut app, KeyCode::Char('x'));
        // A full width letter is a key here, and not text.
        press(&mut app, KeyCode::Char('ｑ'));
        assert!(app.number.is_none());
        assert_eq!(app.form.as_ref().unwrap().text.text(), "Fix it");
        app.show_number(number.clone());
        press(&mut app, KeyCode::Char('й'));
        let says = "The keys are English letters. Switch the input to English.";
        assert!(matches!(&app.bottom, Bottom::Wrong(said) if said == says));
        // The next key takes that away, also an English letter that does nothing.
        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(app.bottom, Bottom::Keys));

        // `esc` first takes back the question whether to leave.
        let mut app = shown(WIDE);
        app.event(Event::Key(control('c')));
        assert!(matches!(app.bottom, Bottom::Leave(_)));
        press(&mut app, KeyCode::Esc);
        assert!(app.number.is_some());
        press(&mut app, KeyCode::Esc);
        assert!(app.number.is_none());
        // Another key does what it always does.
        let mut app = shown(WIDE);
        app.event(Event::Key(control('c')));
        press(&mut app, KeyCode::Char('q'));
        assert!(app.number.is_none() && !app.leave);
    }

    #[test]
    fn esc_takes_back_the_question_whether_to_leave_and_keeps_the_help_and_the_usage() {
        for key in ['?', 'u'] {
            let is_open = |app: &App| app.help.is_some() || app.shows_usage;
            let mut app = board(WIDE);
            press(&mut app, KeyCode::Char(key));
            assert!(is_open(&app), "{key}");
            app.event(Event::Key(control('c')));
            press(&mut app, KeyCode::Esc);
            assert!(is_open(&app) && !app.leave, "{key}");
            press(&mut app, KeyCode::Esc);
            assert!(!is_open(&app), "{key}");
        }
    }

    #[test]
    fn the_issue_on_a_card_is_a_link_also_if_the_task_ran_again() {
        let app = app(Scheme::Dark, vec![]);
        let overview = Task {
            issue: Some(issue(52)),
            runs: 52,
            ..task(1, TaskState::Failed, "why", 60)
        };
        for (columns, says) in [(40, "issue #52"), (30, "#52")] {
            let area = Rect::new(0, 0, columns, 4);
            let mut buffer = Buffer::empty(area);
            let hits = draw_in(&mut buffer, app.look(), |ui| {
                card::draw(ui, area, &overview, false, Relations::default(), now());
            });
            assert!(text(&buffer).contains("run 52"), "{}", text(&buffer));
            assert_eq!(hits.len(), 1);
            assert_eq!(cells(&buffer, hits[0].0), says);
        }
    }

    #[test]
    fn no_cursor_of_a_field_is_drawn_through_the_dialog() {
        let mut app = board(WIDE);
        press_keys(&mut app, "nFix it");
        let cursor = |app: &mut App| {
            let mut terminal = crate::fixtures::render_at(app, now(), WIDE);
            let backend = terminal.backend_mut();
            backend.cursor_visible()
        };
        assert!(cursor(&mut app));
        app.show_number(Numbered::Asked(id(18), 52));
        assert!(!cursor(&mut app));
    }

    #[test]
    fn the_dialog_follows_the_task_and_closes_with_it() {
        let status = (0..9).fold(mika_asks_for_changes(), |status, _| {
            with_comment(status, "mika", None, "One more thing.")
        });
        let mut app = shown(NARROW);
        observe(&mut app, 12, status.clone());
        drawn(&mut app, NARROW);
        press(&mut app, KeyCode::Char('j'));
        let place = row(&mut app, NARROW, 1);
        assert_eq!(place, "changes requested, nook/12 into main");
        let failed = PullRequestCheckOutcome::Failed;
        observe(&mut app, 12, with_check(status, "deploy", failed));
        // It stays where the user reads.
        assert!(screen(&mut app, NARROW).contains("deploy"));
        assert!(row(&mut app, NARROW, 1).contains("nook/12 into main"));

        // Another pull request is not the one that the user looks at.
        let mut overview = app.spaces.shown().live.task(id(12)).unwrap().clone();
        overview.pull_request = Some(PullRequest {
            number: 41,
            ..pull_request(12)
        });
        put(&mut app, overview);
        assert!(app.number.is_none());
        for gone in [
            Numbered::PullRequest(id(12), 40),
            Numbered::Asked(id(12), 48),
            Numbered::Asked(id(20), 47),
        ] {
            app.show_number(gone);
            assert!(app.number.is_none());
        }
        app.show_number(Numbered::Asked(id(12), 47));
        assert!(app.number.is_some());
        app.leave_the_board();
        assert!(app.number.is_none());
    }

    #[test]
    fn it_says_that_github_does_not_answer_and_that_an_issue_has_no_text() {
        let overview = unreachable_for(with_status(1, github(), 60), 3600);
        let mut app = board_of(overview, WIDE);
        press(&mut app, KeyCode::Char('P'));
        drawn(&mut app, WIDE);
        let says = "GitHub does not answer since 1h: gh: could not resolve host";
        assert_eq!(row(&mut app, WIDE, 1), says);
        for (body, says) in [
            ("", "It has no text."),
            (" \n\n", "It has no text."),
            ("Some.", "Some."),
        ] {
            let mut app = with_text(body, WIDE);
            assert_eq!(row(&mut app, WIDE, 4), says);
        }
    }

    #[test]
    fn it_says_that_the_pull_request_has_commits_that_nook_did_not_push() {
        let mut app = board_of(with_status(1, other_commits(), 60), WIDE);
        press(&mut app, KeyCode::Char('P'));
        let shown = screen(&mut app, WIDE);
        for says in [
            "has other commits, ✓ checks passed, nook/1 into main",
            "other commits     no gate checked them, so merge it on GitHub",
        ] {
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        }
    }

    #[test]
    fn what_came_from_github_cannot_control_the_terminal() {
        let evil = "evil\u{1b}[2J\u{202e}\r\u{7}end";
        let mut overview = with_status(1, github(), 60);
        overview.pull_request.as_mut().unwrap().title = evil.to_owned();
        overview.issue = Some(Issue {
            title: evil.to_owned(),
            body: format!("{evil}\n{evil}"),
            url: format!("https://github.com/{evil}"),
            ..issue(52)
        });
        for number in [Numbered::PullRequest(id(1), 40), Numbered::Asked(id(1), 52)] {
            let mut app = board_of(overview.clone(), WIDE);
            app.show_number(number);
            let buffer = drawn(&mut app, WIDE);
            assert!(text(&buffer).contains("evil"));
            for cell in buffer.content() {
                assert!(!cell.symbol().chars().any(controls), "{cell:?}");
            }
        }
    }

    #[test]
    fn a_text_in_any_language_stays_inside_the_dialog() {
        for (_, said) in LANGUAGES {
            let mut app = with_text(&[said; 9].join(" "), NARROW);
            let buffer = drawn(&mut app, NARROW);
            let frame = frame(&app);
            for y in frame.y + 1..frame.bottom() - 1 {
                // Nothing reaches the empty column before the border, nor covers it.
                let x = frame.right() - 2;
                let last = &buffer[(x - 1, y)];
                assert!(width(last.symbol()) <= 1, "{}", text(&buffer));
                let end = [x, x + 1].map(|x| buffer[(x, y)].symbol());
                assert_eq!(end, [" ", "│"], "{}", text(&buffer));
            }
        }
    }

    #[test]
    fn the_issue_in_the_dialog_of_a_pull_request_leads_to_its_own_dialog() {
        let mut app = shown(WIDE);
        let number = Numbered::Asked(id(12), 47);
        let (area, said) = places(&mut app, WIDE, &number).remove(0);
        assert_eq!(said, "issue #47");
        click(&mut app, (area.x, area.y));
        assert_eq!(app.number.as_ref().unwrap().about, number);
        assert!(screen(&mut app, WIDE).contains("After 30 days."));
    }

    #[test]
    fn a_click_on_a_number_closes_an_open_field_and_asks_nobody() {
        let mut app = board(WIDE);
        press_keys(&mut app, "/log");
        let number = Numbered::Asked(id(18), 52);
        let (area, _) = places(&mut app, WIDE, &number)[0];
        click(&mut app, (area.x, area.y));
        assert!(app.number.is_some());
        assert!(matches!(app.bottom, Bottom::Keys));
        assert!(app.asks.is_empty());
    }
}
