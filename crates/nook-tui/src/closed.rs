//! The list of the closed tasks, as a dialog over the board.

use nook_client::clock::Now;
use nook_core::task::{Task, TaskId};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::card::{Standing, age, reason, title};
use crate::dialog::frame_in;
use crate::number::Numbered;
use crate::parts::{Button, out_of_view, scrolled};
use crate::project_group::Card;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::view::{project_width, widths};

/// The list, while it is open. The details of a task can be open over it.
#[derive(Debug, Default)]
pub(crate) struct Closed {
    pub(crate) selected: Option<Card>,
    /// Where the selected task was, to choose the one that takes its place if it
    /// runs again.
    at: usize,
    /// The first task that is shown.
    scroll: usize,
    /// How many tasks there is room for.
    room: usize,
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
        self.chosen_card().map(|card| card.task)
    }

    /// The same, with its project.
    pub(crate) fn chosen_card(&self) -> Option<Card> {
        match &self.closed {
            Some(closed) => closed.selected,
            None => self.spaces.selected(),
        }
    }

    /// Makes the choice in the list fit the tasks.
    pub(crate) fn keep_a_closed_selection(&mut self) {
        let Some(closed) = &mut self.closed else {
            return;
        };
        let tasks = self.spaces.closed();
        let found = tasks
            .iter()
            .position(|(card, _)| Some(*card) == closed.selected);
        closed.at = found.unwrap_or(closed.at.min(tasks.len().saturating_sub(1)));
        closed.selected = tasks.get(closed.at).map(|(card, _)| *card);
    }

    pub(crate) fn select_closed(&mut self, card: Card) {
        if let Some(closed) = &mut self.closed {
            closed.selected = Some(card);
        }
        self.keep_a_closed_selection();
    }

    /// Moves the choice by `steps` tasks. It stops at the ends.
    pub(crate) fn step_closed(&mut self, steps: isize) {
        if let Some(closed) = &mut self.closed {
            let last = self.spaces.closed().len().saturating_sub(1);
            closed.at = closed.at.saturating_add_signed(steps).min(last);
            closed.selected = None;
        }
        self.keep_a_closed_selection();
    }

    /// Moves the choice by half of the tasks in view.
    pub(crate) fn half_page_closed(&mut self, down: bool) {
        let room = self.closed.as_ref().map_or(0, |closed| closed.room);
        let half = isize::try_from((room / 2).max(1)).unwrap_or(1);
        self.step_closed(if down { half } else { -half });
    }

    /// Does what `key` does in the list.
    pub(crate) fn closed_key(&mut self, key: KeyEvent) {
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
            code => self.common_key(code),
        }
    }
}

/// Draws the list over the faded `screen`. Returns the last row in the frame, with an
/// empty one above it for a message. Draws nothing if there is no room or the list is
/// not open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let (closed, space) = (app.closed.as_mut()?, app.spaces.shown());
    let frame = frame_in(screen, app.layout, &space.link)?;
    let theme = ui.theme();
    let tasks = app.spaces.closed();
    let plural = if tasks.len() == 1 { "" } else { "s" };
    let heading = format!("closed  {} task{plural}", tasks.len());
    let mut inner = ui.window(screen, frame, (&heading, Hue::Blue));
    // Above the last row is an empty one for a message, and one is below the note.
    let last = inner.take_bottom(1);
    inner.take_bottom(1);
    let note = inner.take_top(2).row(0).inset();
    let (said, moves) = if tasks.is_empty() {
        ("No task is closed yet.", "")
    } else {
        let said = "Their worktrees are gone. A dropped task can run again from its branch.";
        (said, "j k move  / find")
    };
    ui.put(note, said, theme.fg(Hue::Dim));

    closed.room = usize::from(inner.height);
    let kept = Some(closed.at..=closed.at);
    let first = scrolled(closed.scroll, kept, closed.room, tasks.len());
    closed.scroll = first;
    let widths = widths(tasks.iter().map(|&(_, overview)| overview), app.clock);
    let name_width = project_width(&app.spaces, inner.width);
    let now = Now {
        at: app.clock,
        zone: &app.zone,
    };
    for (&(card, overview), row) in tasks.iter().skip(first).zip(inner.rows()) {
        ui.hits.push((row, Does::Task(card)));
        let is_chosen = closed.selected == Some(card);
        let project = app.spaces.find(card).map_or("", |(space, _)| &space.label);
        let project = (project, name_width);
        closed_row(ui, row, (overview, project), is_chosen, widths, now);
    }
    ui.hint(frame, &out_of_view(first, closed.room, tasks.len()));

    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let mut all = vec![
            Button::new(KeyCode::Char(' '), "space", "keys"),
            Button::new(KeyCode::Char('q'), "q", "close"),
        ];
        let chosen = closed.selected.and_then(|card| app.spaces.find(card));
        if let Some((_, overview)) = chosen {
            all.push(Button::new(KeyCode::Enter, "enter", "open"));
            let actions = Action::offered(overview).into_iter();
            all.extend(actions.map(|action| action.button(overview)));
        }
        if app.search.is_some() {
            all.push(Button::new(KeyCode::Char('n'), "n", "next match"));
        }
        ui.foot(last, &all, moves);
    }
    Some(last)
}

/// One task, with the name of its project in a column of its own, if that has a width. Half of
/// the row is for the title, and the rest for how it ended.
fn closed_row(
    ui: &mut Ui<'_>,
    row: Rect,
    (overview, (project, name_width)): (&Task, (&str, u16)),
    is_chosen: bool,
    (id_width, age_width): (usize, usize),
    now: Now<'_>,
) {
    let theme = ui.theme();
    let standing = Standing::of(overview);
    let (dim, hue) = (theme.fg(Hue::Dim), theme.fg(standing.hue));
    ui.row_ground(row, is_chosen);
    let mut right = row;
    let mut left = right.take_left(row.width / 2);
    left.take_left(1);
    if is_chosen {
        ui.put(left, "▌", hue);
    }
    left.take_left(1);
    let mark = ui.look.motion.symbol(standing.mark);
    ui.put_next(&mut left, mark, hue);
    left.take_left(1);
    let id = format!("{:>id_width$}", overview.id);
    ui.put_next(&mut left, &id, dim);
    if name_width > 0 {
        ui.put(
            left.take_left(3 + name_width),
            &format!(" · {project}"),
            dim,
        );
    }
    left.take_left(2);
    let name = if is_chosen {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    ui.put(left, title(overview), name);

    let mut right = right.inset();
    let age = format!("{:>age_width$}", age(overview.state_since, now.at));
    ui.put_last(&mut right, &age, dim);
    right.take_right(1);
    let state = right.take_left(9).take_left(7);
    ui.put(state, overview.state.as_str(), hue);
    let to = Numbered::in_reason(overview);
    ui.put_linked(&mut right, &reason(overview, now), dim, to.as_ref());
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;
    use nook_core::protocol::{Request, Response};
    use nook_core::task::{Task, TaskState};
    use nook_core::worktree::{DropOutcome, Ended};
    use ratatui::crossterm::event::KeyCode;
    use ratatui::layout::Rect;

    use crate::app::{App, Bottom};

    use crate::fixtures::*;
    use crate::theme::Scheme;

    const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

    fn click_on(app: &mut App, area: Rect) {
        click(app, (area.x, area.y));
    }

    fn dropped(number: u64, seconds: u64) -> Task {
        let overview = task(number, TaskState::Dropped, "not needed", seconds);
        Task {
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
                        let (_, cross) = app.hits.window();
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
            let count = app.hits.button(KeyCode::Char('v')).unwrap();
            click_on(&mut app, count);
            assert!(app.closed.is_some());
            render(&mut app, size.0, size.1);
            let row = app.hits.tasks()[2];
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
            assert_eq!(app.hits.tasks().last().unwrap().1, id(60));
            assert!(shown.contains("↓ 0 more"), "{shown}");
            press_keys(&mut app, "g");
            render(&mut app, size.0, size.1);
            assert_eq!(app.hits.tasks()[0].1, id(1));
        }
    }

    #[test]
    fn a_window_without_room_for_a_row_shows_none() {
        for columns in [80, 120] {
            for rows in 1..=12 {
                let mut app = board((columns, rows));
                press_keys(&mut app, "vG");
                let chosen = app.chosen();
                render(&mut app, columns, rows);
                assert_eq!(app.chosen(), chosen);
            }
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
        match app.asks.pop().map(answers::asked) {
            Some((form, Asked::Do(_, purpose, request))) => (form, purpose, *request),
            other => panic!("nothing was asked: {other:?}"),
        }
    }

    #[test]
    fn a_run_from_the_list_goes_back_to_the_board_with_the_task_chosen() {
        for (keys, resumes) in [("vT", false), ("vt", true)] {
            let mut app = board(SIZES[0]);
            press_keys(&mut app, keys);
            render(&mut app, 120, 34);
            let (form, purpose, request) = confirm(&mut app);
            let is_resume = match request {
                Request::RetryTask { task, .. } if task == id(3) => false,
                Request::ResumeTask { task, .. } if task == id(3) => true,
                other => panic!("{other:?}"),
            };
            assert_eq!(is_resume, resumes);
            let running = task(3, TaskState::Preparing, "a slot became free", 0);
            let report = running.clone().into();
            let result = Ok(Box::new(Response::Task(report)));
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                result,
            ));
            put(&mut app, running);
            assert!(app.closed.is_none(), "{keys}");
            assert_eq!(app.spaces.shown().selected, Some(id(3)), "{keys}");
        }
    }

    #[test]
    fn a_cleaned_task_cannot_run_again() {
        for keys in ["vGt", "vGT"] {
            let mut app = board(SIZES[0]);
            press_keys(&mut app, keys);
            assert_eq!(app.chosen(), Some(id(4)));
            assert!(app.form.is_none(), "{keys}");
            assert!(matches!(app.bottom, Bottom::Wrong(_)), "{keys}");
        }
    }

    #[test]
    fn dropping_an_open_task_sends_the_note_and_goes_back_to_the_board() {
        let failure = "the teardown exited with code 1, see its log".to_owned();
        let left = "Nook could not delete /w/file: Operation not permitted".to_owned();
        let cases = [
            ("", None, None, Some(left)),
            ("too slow", Some("too slow".to_owned()), Some(failure), None),
        ];
        for (typed, note, teardown_failure, left) in cases {
            let mut app = board(SIZES[0]);
            app.spaces.shown_mut().select(id(1));
            app.settle_details();
            open_chosen(&mut app);
            press_keys(&mut app, &format!("D{typed}"));
            render(&mut app, 120, 34);
            let (form, purpose, request) = confirm(&mut app);
            let Request::DropTask {
                task, note: sent, ..
            } = request
            else {
                panic!("{request:?}");
            };
            assert_eq!((task, sent), (id(1), note));
            let closed = dropped(1, 0);
            let result = Ok(Box::new(Response::TaskDropped(Ended {
                task: Box::new(closed.clone().into()),
                worktree: "/w".into(),
                outcome: DropOutcome::WorktreeRemoved {
                    saved: Some("0123456789abcdef".to_owned()),
                },
                teardown_failure: teardown_failure.clone(),
                left: left.clone(),
            })));
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                result,
            ));
            put(&mut app, closed);
            assert!(app.details.is_none());
            assert_eq!(app.spaces.shown().selected, Some(id(2)));
            let Bottom::Message(said) = &app.bottom else {
                panic!("{:?}", app.bottom);
            };
            assert!(said.contains("commit 0123456789ab."), "{said}");
            let but = "But the teardown exited with code 1, see its log.";
            assert_eq!(said.contains(but), teardown_failure.is_some(), "{said}");
            let but = "But Nook could not delete /w/file: Operation not permitted.";
            assert_eq!(said.contains(but), left.is_some(), "{said}");
        }
    }

    #[test]
    fn a_merged_task_is_in_the_list_with_its_pull_request() {
        let merged = Task {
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
