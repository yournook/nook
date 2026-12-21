//! The list of the closed tasks, as a dialog over the board.

use std::time::SystemTime;

use nook_core::subscription::{LiveTasks, TaskOverview};
use nook_core::task::TaskId;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::action::Action;
use crate::app::{App, Bottom, Layout};
use crate::canvas::{Canvas, THICK};
use crate::card::{age, mark, reason, state_hue, title};
use crate::dialog::frame_in;
use crate::number::{NumberHits, link_in_reason};
use crate::parts::{Button, Look, edge_hint, foot, help_and_cross, row_ground, titled};
use crate::text::{fit, width};
use crate::theme::Hue;

/// The rows in the frame that are not for tasks: the note and an empty row above
/// them, and a message and the keys below.
const OTHER_ROWS: u16 = 4;

/// The list, while it is open. The details of a task can be open over it.
#[derive(Debug, Default)]
pub(crate) struct Closed {
    selected: Option<TaskId>,
    /// Where the selected task was, to choose the one that takes its place if it
    /// runs again.
    at: usize,
    /// The first task that is shown.
    scroll: usize,
}

/// Where things were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct ClosedHits {
    frame: Rect,
    cross: Rect,
    rows: Vec<(Rect, TaskId)>,
    /// How many tasks there is room for.
    room: usize,
}

/// The closed tasks, with the one that was closed last first.
pub(crate) fn closed_tasks(live: &LiveTasks) -> Vec<&TaskOverview> {
    let mut all: Vec<_> = live
        .tasks()
        .filter(|overview| overview.task.state.is_closed())
        .collect();
    all.sort_by_key(|overview| std::cmp::Reverse((overview.state_since, overview.task.id)));
    all
}

impl App {
    /// Shows the list in place of what is open over the board.
    pub(crate) fn open_closed(&mut self) {
        self.details = None;
        self.close_talk();
        self.closed = Some(Closed::default());
        self.keep_a_closed_selection();
    }

    /// The task that is chosen in the list, if it is open, or else on the board.
    pub(crate) fn chosen(&self) -> Option<TaskId> {
        match &self.closed {
            Some(closed) => closed.selected,
            None => self.spaces.shown().selected,
        }
    }

    /// Makes the choice in the list fit the tasks.
    pub(crate) fn keep_a_closed_selection(&mut self) {
        let Some(closed) = &mut self.closed else {
            return;
        };
        let tasks = closed_tasks(&self.spaces.shown().live);
        let found = tasks
            .iter()
            .position(|overview| Some(overview.task.id) == closed.selected);
        closed.at = found.unwrap_or(closed.at.min(tasks.len().saturating_sub(1)));
        closed.selected = tasks.get(closed.at).map(|overview| overview.task.id);
    }

    pub(crate) fn select_closed(&mut self, id: TaskId) {
        if let Some(closed) = &mut self.closed {
            closed.selected = Some(id);
        }
        self.keep_a_closed_selection();
    }

    /// Moves the choice by `steps` tasks. It stops at the ends.
    fn step_closed(&mut self, steps: isize) {
        if let Some(closed) = &mut self.closed {
            let last = closed_tasks(&self.spaces.shown().live)
                .len()
                .saturating_sub(1);
            closed.at = closed.at.saturating_add_signed(steps).min(last);
            closed.selected = None;
        }
        self.keep_a_closed_selection();
    }

    /// Moves the choice by half of the tasks in view.
    pub(crate) fn half_page_closed(&mut self, down: bool) {
        let room = self.hits.closed.as_ref().map_or(0, |hits| hits.room);
        let half = isize::try_from((room / 2).max(1)).unwrap_or(1);
        self.step_closed(if down { half } else { -half });
    }

    /// Does what `key` does in the list. Returns whether it has a meaning of its own
    /// there.
    pub(crate) fn closed_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc if self.search.is_some() => self.search = None,
            KeyCode::Char('q' | 'v') | KeyCode::Esc => self.closed = None,
            KeyCode::Char('j') | KeyCode::Down => self.step_closed(1),
            KeyCode::Char('k') | KeyCode::Up => self.step_closed(-1),
            // The second `g` of `g g` changes nothing.
            KeyCode::Char('g') | KeyCode::Home => self.step_closed(isize::MIN),
            KeyCode::Char('G') | KeyCode::End => self.step_closed(isize::MAX),
            KeyCode::Enter => self.open_details(),
            KeyCode::Char('n') if self.search.is_some() => self.find_again(true),
            KeyCode::Char('N') => self.find_again(false),
            _ => return false,
        }
        true
    }

    pub(crate) fn closed_mouse(&mut self, kind: MouseEventKind, position: Position) {
        let Some(hits) = &self.hits.closed else {
            return;
        };
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if hits.cross.contains(position) || !hits.frame.contains(position) {
                    self.closed = None;
                    return;
                }
                let mut rows = hits.rows.iter();
                let hit = rows.find(|(area, _)| area.contains(position));
                match hit.map(|&(_, id)| id) {
                    Some(id) if self.chosen() == Some(id) => self.open_details(),
                    Some(id) => self.select_closed(id),
                    None => {}
                }
            }
            MouseEventKind::ScrollUp => self.step_closed(-1),
            MouseEventKind::ScrollDown => self.step_closed(1),
            _ => {}
        }
    }
}

/// Draws the list over the faded `screen`. Returns the last row in the frame, with an
/// empty one above it for a message. Draws nothing if there is no room or the list is
/// not open.
pub(crate) fn draw(
    app: &mut App,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    screen: Rect,
) -> Option<Rect> {
    let look = app.look();
    let theme = look.theme;
    let frame = frame_in(screen, app.layout == Layout::List, &app.spaces.shown().link);
    let closed = app.closed.as_mut()?;
    if frame.width < 4 || frame.height < 4 {
        return None;
    }
    let tasks = closed_tasks(&app.spaces.shown().live);
    canvas.fill(frame, theme.ground(Hue::Ground));
    let mut canvas = canvas.within(frame);
    let plural = if tasks.len() == 1 { "" } else { "s" };
    let heading = format!("closed  {} task{plural}", tasks.len());
    let heading = (&*heading, theme.bold(Hue::Blue));
    titled(&mut canvas, frame, &THICK, theme.edge(Hue::Blue), heading);
    let mut hits = ClosedHits {
        frame,
        cross: help_and_cross(&mut canvas, look, frame, &mut app.hits.buttons),
        ..ClosedHits::default()
    };

    let inner = Rect {
        x: frame.x + 1,
        y: frame.y + 1,
        width: frame.width - 2,
        height: frame.height - 2,
    };
    let dim = theme.fg(Hue::Dim);
    let note = if tasks.is_empty() {
        "No task is closed yet."
    } else {
        "Their worktrees are gone. A dropped task can run again from its branch."
    };
    let room = usize::from(inner.width);
    canvas.put(inner.x + 1, inner.y, &fit(note, room - 2), dim);

    hits.room = usize::from(inner.height.saturating_sub(OTHER_ROWS));
    let first = closed
        .scroll
        .min(tasks.len().saturating_sub(hits.room))
        .clamp((closed.at + 1).saturating_sub(hits.room), closed.at);
    closed.scroll = first;
    let shown = tasks.iter().skip(first).take(hits.room);
    let widths = widths(&tasks, now);
    for (overview, y) in shown.zip(inner.y + 2..) {
        let row = Rect {
            y,
            height: 1,
            ..inner
        };
        let is_chosen = closed.selected == Some(overview.task.id);
        let numbers = closed_row(&mut canvas, row, overview, is_chosen, widths, now, look);
        app.hits.numbers.extend(numbers);
        hits.rows.push((row, overview.task.id));
    }
    let below = tasks.len().saturating_sub(first + hits.room);
    if first > 0 || below > 0 {
        edge_hint(
            &mut canvas,
            frame,
            &format!("↑ {first}  ↓ {below} more"),
            theme,
        );
    }

    let last = Rect {
        y: inner.bottom() - 1,
        height: 1,
        ..inner
    };
    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let mut all = vec![
            Button::new(KeyCode::Char(' '), "space", "keys"),
            Button::new(KeyCode::Char('q'), "q", "close"),
        ];
        let chosen = closed
            .selected
            .and_then(|id| app.spaces.shown().live.task(id));
        if let Some(overview) = chosen {
            all.push(Button::new(KeyCode::Enter, "enter", "open"));
            all.extend(Action::offered(overview).into_iter().map(Action::button));
        }
        if app.search.is_some() {
            all.push(Button::new(KeyCode::Char('n'), "n", "next match"));
        }
        let moves = if tasks.is_empty() {
            ""
        } else {
            "j k move  / find"
        };
        foot(&mut canvas, look, last, &all, moves, &mut app.hits.buttons);
    }
    app.hits.closed = Some(hits);
    Some(last)
}

/// How wide the longest number and the longest age are.
fn widths(tasks: &[&TaskOverview], now: SystemTime) -> (usize, usize) {
    let ids = tasks.iter();
    let ids = ids.map(|overview| overview.task.id.to_string().len());
    let ages = tasks.iter();
    let ages = ages.map(|overview| width(&age(overview.state_since, now)));
    (ids.max().unwrap_or(1), ages.max().unwrap_or(2))
}

/// One task. Half of the row is for the title, and the rest for how it ended. Returns
/// the numbers in the row that can be clicked.
fn closed_row(
    canvas: &mut Canvas<'_>,
    row: Rect,
    overview: &TaskOverview,
    is_chosen: bool,
    (id_width, age_width): (usize, usize),
    now: SystemTime,
    look: Look,
) -> NumberHits {
    let theme = look.theme;
    let state = overview.task.state;
    let (dim, hue) = (theme.fg(Hue::Dim), theme.fg(state_hue(overview)));
    let room = usize::from(row.width);
    row_ground(canvas, look, row, is_chosen);
    let mut put = |x: usize, text: &str, room: usize, style| {
        let x = row.x + u16::try_from(x).unwrap_or(u16::MAX);
        canvas.put(x, row.y, &fit(text, room), style);
    };
    if is_chosen {
        put(1, "▌", 1, hue);
    }
    put(2, look.motion.symbol(mark(overview)), 1, hue);
    let id = format!("{:>id_width$}", overview.task.id);
    put(4, &id, id_width, dim);
    let (title_at, state_at) = (6 + id_width, room / 2 + 1);
    let name = if is_chosen {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let title_room = state_at.saturating_sub(title_at + 1);
    put(title_at, title(overview), title_room, name);
    put(state_at, state.as_str(), 7, hue);
    let why_at = state_at + 9;
    let age_at = room.saturating_sub(1 + age_width);
    let why = fit(&reason(overview, now), age_at.saturating_sub(why_at + 1));
    put(why_at, &why, room, dim);
    let age = format!("{:>age_width$}", age(overview.state_since, now));
    put(age_at, &age, age_width, dim);
    let mut numbers = NumberHits::new();
    let why_at = row.x + u16::try_from(why_at).unwrap_or(u16::MAX);
    link_in_reason(canvas, look, (why_at, row.y, &why), overview, &mut numbers);
    numbers
}

#[cfg(test)]
mod tests {
    use nook_core::protocol::{DropTask, Request, Response, TaskDropped};
    use nook_core::subscription::TaskOverview;
    use nook_core::task::{TaskId, TaskState};
    use nook_core::worktree::DropOutcome;
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;

    use crate::app::{App, Bottom};
    use crate::asker::{Answer, Ask};
    use crate::fixtures::{app, named, open, press_keys, put, render, results, task, text};
    use crate::theme::Scheme;

    const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    fn press(app: &mut App, code: KeyCode) {
        app.event(Event::Key(code.into()));
    }

    fn click_on(app: &mut App, area: Rect) {
        app.event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn screen(app: &mut App, size: (u16, u16)) -> String {
        text(&render(app, size.0, size.1))
    }

    fn dropped(number: u64, seconds: u64) -> TaskOverview {
        let overview = task(number, TaskState::Dropped, "not needed", seconds);
        TaskOverview {
            previous_state: Some(TaskState::Failed),
            ..overview
        }
    }

    /// Two open tasks, and three closed ones that were closed in the order 4, 5, 3.
    fn board(size: (u16, u16)) -> App {
        let tasks = vec![
            task(1, TaskState::Failed, "why", 5),
            task(2, TaskState::NeedsReview, "why", 5),
            dropped(3, 10),
            task(4, TaskState::Cleaned, "merged", 30),
            dropped(5, 20),
        ];
        let mut app = app(Scheme::Plain, tasks);
        render(&mut app, size.0, size.1);
        app
    }

    fn open_chosen(app: &mut App) {
        let chosen = app.chosen().unwrap();
        let overview = app.spaces.shown().live.task(chosen).unwrap().clone();
        open(app, results(&overview), &named);
    }

    #[test]
    fn v_lists_the_closed_tasks_with_the_last_one_first() {
        for size in SIZES {
            let mut app = board(size);
            let before = app.spaces.shown().selected;
            press_keys(&mut app, "v");
            let shown = screen(&mut app, size);
            assert!(shown.contains("closed  3 tasks"), "{shown}");
            let mut seen = Vec::new();
            for _ in 0..4 {
                seen.push(app.chosen().unwrap().get());
                press_keys(&mut app, "j");
            }
            assert_eq!(seen, [3, 5, 4, 4]);
            press_keys(&mut app, "q");
            assert!(app.closed.is_none());
            assert_eq!(app.chosen(), before);
        }
    }

    #[test]
    fn a_task_opened_from_the_list_goes_back_to_the_list() {
        for size in SIZES {
            for way_back in ["q", "esc", "the cross"] {
                let mut app = board(size);
                press_keys(&mut app, "vj");
                render(&mut app, size.0, size.1);
                press(&mut app, KeyCode::Enter);
                open_chosen(&mut app);
                let details = screen(&mut app, size);
                assert!(!details.contains("closed  3 tasks"), "{details}");
                assert!(details.contains("not needed"), "{details}");

                match way_back {
                    "q" => press_keys(&mut app, "q"),
                    "esc" => press(&mut app, KeyCode::Esc),
                    _ => {
                        let cross = app.hits.dialog.as_ref().unwrap().cross;
                        click_on(&mut app, cross);
                    }
                }

                assert!(app.details.is_none(), "{way_back}");
                let shown = screen(&mut app, size);
                assert!(shown.contains("closed  3 tasks"), "{way_back}: {shown}");
                assert_eq!(app.chosen(), Some(id(5)));
            }
        }
    }

    #[test]
    fn a_click_on_the_count_opens_the_list_and_one_outside_closes_it() {
        for size in SIZES {
            let mut app = board(size);
            let key = KeyCode::Char('v').into();
            let mut buttons = app.hits.buttons.iter();
            let count = buttons.find(|(_, other)| *other == key).unwrap().0;
            click_on(&mut app, count);
            assert!(app.closed.is_some());
            render(&mut app, size.0, size.1);
            let row = app.hits.closed.as_ref().unwrap().rows[2];
            click_on(&mut app, row.0);
            assert_eq!(app.chosen(), Some(row.1));
            click_on(&mut app, Rect::new(0, 0, 1, 1));
            assert!(app.closed.is_none());
        }
    }

    #[test]
    fn more_tasks_than_rows_scroll_to_the_chosen_one() {
        for size in SIZES {
            let closed = (1..=60).map(|number| dropped(number, number)).collect();
            let mut app = app(Scheme::Plain, closed);
            press_keys(&mut app, "vG");
            let shown = screen(&mut app, size);
            assert_eq!(app.chosen(), Some(id(60)));
            let hits = app.hits.closed.as_ref().unwrap();
            assert_eq!(hits.rows.last().unwrap().1, id(60));
            assert!(shown.contains("↓ 0 more"), "{shown}");
            press_keys(&mut app, "g");
            render(&mut app, size.0, size.1);
            let hits = app.hits.closed.as_ref().unwrap();
            assert_eq!(hits.rows[0].1, id(1));
        }
    }

    #[test]
    fn a_search_finds_only_closed_tasks_while_the_list_is_open() {
        let mut app = board(SIZES[0]);
        press_keys(&mut app, "v/why");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.bottom, Bottom::Wrong(_)));
        press_keys(&mut app, "/merged");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.chosen(), Some(id(4)));
    }

    /// What the daemon was asked to do, with how to answer.
    fn confirm(app: &mut App) -> (u64, crate::form::Purpose, Request) {
        press(app, KeyCode::Enter);
        match app.asks.pop() {
            Some(Ask::Do {
                form,
                project: _,
                purpose,
                request,
            }) => (form, purpose, request),
            other => panic!("nothing was asked: {other:?}"),
        }
    }

    #[test]
    fn a_retry_from_the_list_goes_back_to_the_board_with_the_task_chosen() {
        let mut app = board(SIZES[0]);
        press_keys(&mut app, "vt");
        render(&mut app, 120, 34);
        let (form, purpose, request) = confirm(&mut app);
        assert!(matches!(request, Request::RetryTask(retry) if retry.task == id(3)));
        let running = task(3, TaskState::Preparing, "a slot became free", 0);
        let report = running.task.clone();
        let result = Ok(Box::new(Response::Task(report)));
        app.answered(Answer::Done {
            project: app.spaces.shown().project.clone(),
            form,
            purpose,
            result,
        });
        put(&mut app, running);
        assert!(app.closed.is_none());
        assert_eq!(app.spaces.shown().selected, Some(id(3)));
    }

    #[test]
    fn a_cleaned_task_cannot_run_again() {
        let mut app = board(SIZES[0]);
        press_keys(&mut app, "vGt");
        assert_eq!(app.chosen(), Some(id(4)));
        assert!(app.form.is_none());
        assert!(matches!(app.bottom, Bottom::Wrong(_)));
    }

    #[test]
    fn dropping_an_open_task_sends_the_note_and_goes_back_to_the_board() {
        for (typed, note) in [("", None), ("too slow", Some("too slow".to_owned()))] {
            let mut app = board(SIZES[0]);
            app.spaces.shown_mut().select(id(1));
            app.settle_details();
            open_chosen(&mut app);
            press_keys(&mut app, &format!("D{typed}"));
            render(&mut app, 120, 34);
            let (form, purpose, request) = confirm(&mut app);
            let Request::DropTask(DropTask {
                task, note: sent, ..
            }) = request
            else {
                panic!("{request:?}");
            };
            assert_eq!((task, sent), (id(1), note));
            let closed = dropped(1, 0);
            let result = Ok(Box::new(Response::TaskDropped(TaskDropped {
                task: Box::new(closed.task.clone()),
                worktree: "/w".into(),
                outcome: DropOutcome::WorktreeRemoved {
                    saved: Some("0123456789abcdef".to_owned()),
                },
            })));
            app.answered(Answer::Done {
                project: app.spaces.shown().project.clone(),
                form,
                purpose,
                result,
            });
            put(&mut app, closed);
            assert!(app.details.is_none());
            assert_eq!(app.spaces.shown().selected, Some(id(2)));
            let Bottom::Message(said) = &app.bottom else {
                panic!("{:?}", app.bottom);
            };
            assert!(said.contains("commit 0123456789ab."), "{said}");
        }
    }

    #[test]
    fn a_merged_task_is_in_the_list_with_its_pull_request() {
        let merged = TaskOverview {
            previous_state: Some(TaskState::Passed),
            pull_request: Some(crate::fixtures::pull_request(9)),
            prompt: Some("Add a dark mode".to_owned()),
            ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
        };
        let open = task(1, TaskState::Failed, "why", 5);
        for size in SIZES {
            let mut app = app(Scheme::Plain, vec![open.clone(), merged.clone()]);
            render(&mut app, size.0, size.1);
            assert_eq!(app.spaces.shown().board().closed, 1);

            press_keys(&mut app, "v");
            let shown = screen(&mut app, size);

            assert!(shown.contains("closed  1 task"), "{shown}");
            let row = shown.lines().find(|line| line.contains("Add a dark mode"));
            let row = row.unwrap().split('┃').nth(1).unwrap().trim();
            assert!(row.starts_with("▌✓ 9  Add a dark mode"), "{row}");
            assert!(row.contains("merged   PR #38"), "{row}");
            assert!(row.ends_with("2d"), "{row}");
        }
    }
}
