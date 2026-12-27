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
use crate::doc::{Doc, LineKind, Pager};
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
#[cfg_attr(test, derive(Clone))]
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
                    reruns: &[],
                    drop_rules: overview.drop_rules(),
                    takes_a_comment: overview.takes_a_comment(),
                    put_off: overview.rule_put_off.as_deref(),
                    left: { overview.closing.as_ref() }.map_or(&[], |closing| &closing.left),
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
            pager: Pager::new(Doc::written(&lines), false),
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
        let url = self.about(&number).map_or_default(|about| about.url);
        self.open_if_on_github(&number.name(), url);
    }

    /// Does what `key` does while the dialog is open.
    pub(crate) fn number_key(&mut self, key: KeyEvent) {
        let Some(open) = &mut self.number else {
            return;
        };
        let is_control = key.modifiers == KeyModifiers::CONTROL;
        if !is_control && !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            _ if is_control => open.pager.key(key),
            KeyCode::Esc | KeyCode::Char('q' | 'P') => self.number = None,
            KeyCode::Enter | KeyCode::Char('O') => self.open_page_of_number(),
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => open.pager.key(key),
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
        open.pager.replace(Doc::written(&lines));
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
mod tests;
