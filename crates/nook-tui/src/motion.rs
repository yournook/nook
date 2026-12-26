//! The mark that turns while something runs, and how long it has been running.
//!
//! Both follow from the time of the drawing alone. So all marks of a drawing are the
//! same, and a drawing of a given time is always the same.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_client::text::age;

/// How long the mark stays as it is. It goes around once a second.
const STEP: Duration = Duration::from_millis(100);

/// What the mark goes through. Each is one cell wide.
pub(crate) const TURN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The mark of what runs while the motion is turned off.
const AT_REST: &str = "▸";

/// The mark in front of something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// It is always this one.
    Still(&'static str),
    /// Nook runs it now, so the mark turns.
    Runs,
}

/// What moves in a drawing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Motion {
    /// The time of the drawing.
    pub(crate) now: SystemTime,
    /// Whether the mark of what runs turns.
    pub(crate) is_on: bool,
}

impl Motion {
    /// How `mark` is drawn now.
    pub(crate) fn symbol(self, mark: Mark) -> &'static str {
        match mark {
            Mark::Still(symbol) => symbol,
            Mark::Runs if self.is_on => {
                let steps = self.since_epoch().as_millis() / STEP.as_millis();
                let at = steps % TURN.len() as u128;
                usize::try_from(at).map_or(AT_REST, |at| TURN[at])
            }
            Mark::Runs => AT_REST,
        }
    }

    /// How long it is until the mark of what runs is another one.
    pub(crate) fn next_turn(self) -> Duration {
        let into_the_step = self.since_epoch().as_nanos() % STEP.as_nanos();
        let into_the_step = u64::try_from(into_the_step).unwrap_or(0);
        STEP.saturating_sub(Duration::from_nanos(into_the_step))
    }

    /// How long something has been running that began at `since`: `45s`, `1m 20s`, or
    /// `1h 5m`. A time in the future is `0s`.
    pub(crate) fn running_for(self, since: SystemTime) -> String {
        let seconds = self
            .now
            .duration_since(since)
            .map_or(0, |ago| ago.as_secs());
        match seconds {
            0..60 => format!("{seconds}s"),
            60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
            _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
        }
    }

    /// How long ago something was found out, such as `3m ago`.
    pub(crate) fn ago(self, since: SystemTime) -> String {
        format!("{} ago", age(since, self.now))
    }

    fn since_epoch(self) -> Duration {
        self.now.duration_since(UNIX_EPOCH).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use nook_core::task::{Task, TaskId, TaskState};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    use super::{AT_REST, Mark, Motion, TURN};
    use crate::app::App;
    use crate::fixtures::*;
    use crate::projects::LIST_WIDTH;
    use crate::screen::Screen;
    use crate::text::width;
    use crate::theme::Scheme;
    use crate::{TICK, patience, view};

    const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

    /// The screen so long after [`now`].
    fn screen(app: &mut App, millis: u64, size: (u16, u16)) -> Buffer {
        let at = now() + Duration::from_millis(millis);
        render_at(app, at, size).backend().buffer().clone()
    }

    /// What each cell that is not the same showed, and what it shows now.
    fn changes(before: &Buffer, after: &Buffer) -> Vec<(String, String)> {
        assert_eq!(before.area, after.area);
        let cells = before.content.iter().zip(&after.content);
        let others = cells.filter(|(before, after)| before != after);
        others
            .map(|(before, after)| {
                assert_eq!(before.style(), after.style(), "the colors stay");
                (before.symbol().to_owned(), after.symbol().to_owned())
            })
            .collect()
    }

    /// Every mark of what runs that is on the screen.
    fn marks(screen: &Buffer) -> Vec<&str> {
        let symbols = screen.content.iter().map(Cell::symbol);
        symbols.filter(|symbol| TURN.contains(symbol)).collect()
    }

    /// The only row with `what` in it.
    fn row_with(screen: &Buffer, what: &str) -> String {
        let screen = text(screen);
        let rows: Vec<&str> = screen.lines().filter(|row| row.contains(what)).collect();
        assert_eq!(rows.len(), 1, "{what}: {screen}");
        rows[0].to_owned()
    }

    fn three_working_tasks() -> Vec<Task> {
        vec![
            task(1, TaskState::Running, "setup finished", 60),
            task(2, TaskState::Preparing, "a slot became free", 60),
            verifying(3, (2, 4, "lint"), 60),
        ]
    }

    /// The details of task 19 while its third gate runs.
    fn details(size: (u16, u16)) -> App {
        let (overview, results) = third_gate_runs();
        let mut app = app(Scheme::Dark, vec![overview]);
        screen(&mut app, 0, size);
        open(&mut app, results, &named);
        app
    }

    #[test]
    fn of_a_working_card_only_the_mark_changes_and_the_other_cards_stay() {
        for size in SIZES {
            for working in three_working_tasks() {
                let mut app = app(
                    Scheme::Dark,
                    vec![
                        task(4, TaskState::Queued, "waits for a slot", 60),
                        task(5, TaskState::NeedsReview, "nothing changed", 60),
                        task(6, TaskState::Failed, "test: exit code 1", 60),
                        task(7, TaskState::Error, "agent: exit code 1", 60),
                        task(8, TaskState::Passed, "every check passed", 60),
                        working,
                    ],
                );
                let first = screen(&mut app, 0, size);
                assert_ne!(marks(&first), [""; 0]);
                for (step, mark) in (0..).zip(TURN) {
                    let later = screen(&mut app, step * 100, size);
                    let turned = (TURN[0].to_owned(), mark.to_owned());
                    let expected = if step == 0 { 0 } else { marks(&first).len() };
                    assert_eq!(changes(&first, &later), vec![turned; expected]);
                }
            }
        }
    }

    #[test]
    fn the_gate_that_runs_shows_how_long_and_the_other_gates_do_not_change() {
        for size in SIZES {
            let mut app = details(size);
            // The rows of the gates in the list, up to its border.
            let gates = |screen: &Buffer| {
                ["✓ format", "✓ lint", "1m 2"].map(|what| {
                    let row = row_with(screen, what);
                    let part = row.split('│').find(|part| part.contains(what));
                    part.unwrap().trim().to_owned()
                })
            };
            let first = screen(&mut app, 0, size);
            let turned = screen(&mut app, 100, size);
            let second = screen(&mut app, 1000, size);

            let [format, lint, test] = gates(&first);
            assert!(format.contains("✓ format") && format.ends_with("2.3s"));
            assert!(test.contains("⠋ test"), "{test}");
            assert!(test.ends_with(" 1m 20s"), "{test}");
            let only = |test: String| [format.clone(), lint.clone(), test];
            assert_eq!(gates(&turned), only(test.replace('⠋', "⠙")));
            assert_eq!(gates(&second), only(test.replace("20s", "21s")));
        }
    }

    #[test]
    fn the_box_below_shows_how_long_the_gate_runs() {
        let size = (120, 34);
        let (overview, results) = third_gate_runs();
        let mut app = app(Scheme::Dark, vec![overview.clone()]);
        screen(&mut app, 0, size);
        app.settle_details();
        give_results(&mut app, results.clone());
        let mut row = |millis| row_with(&screen(&mut app, millis, size), " gates  ");

        assert!(row(0).contains(" gates  ✓ format  ✓ lint  ⠋ test 1m 20s  "));
        assert!(row(300).contains(" gates  ✓ format  ✓ lint  ⠸ test 1m 20s  "));
        assert!(row(1000).contains(" gates  ✓ format  ✓ lint  ⠋ test 1m 21s  "));

        // The results are those of a gate before this one.
        let next = Task {
            running_check: verifying(19, (4, 4, "mutants"), 1).running_check,
            ..overview
        };
        let mut app = crate::fixtures::app(Scheme::Dark, vec![next]);
        screen(&mut app, 0, size);
        app.settle_details();
        give_results(&mut app, results);
        let row = row_with(&screen(&mut app, 0, size), " gates  ");
        assert!(row.contains("⠋ mutants  "), "{row}");
        assert!(!row.contains("1m 20s"), "{row}");
        assert!(!row.contains("· mutants"), "it began: {row}");
    }

    #[test]
    fn the_box_below_cuts_a_gate_only_if_there_is_no_room_and_never_its_time() {
        let mut fewest = None;
        for columns in (100..200).rev() {
            let (mut overview, mut results) = third_gate_runs();
            let name = "every test of the whole workspace";
            overview.running_check.as_mut().unwrap().name = name.to_owned();
            results.running_gate.as_mut().unwrap().name = name.to_owned();
            for check in &mut results.details.checks {
                check.result.name = format!("a gate with a long name, {}", check.result.name);
            }
            let mut app = app(Scheme::Plain, vec![overview]);
            screen(&mut app, 0, (columns, 34));
            app.settle_details();
            give_results(&mut app, results);

            let row = row_with(&screen(&mut app, 0, (columns, 34)), " gates  ");
            assert!(row.contains(" 1m 20s  "), "{columns}: {row}");
            assert!(row.contains(" 1 commit, 1 file"), "{columns}: {row}");
            if row.contains(" more") {
                fewest.get_or_insert(columns + 1);
            } else {
                assert!(fewest.is_none(), "{columns}: {row}");
                assert!(row.contains(&format!("{name} 1m 20s  ")), "{row}");
            }
        }
        // Where all gates just fit, nothing is left between them and the changes.
        let columns = fewest.expect("some screen is too narrow");
        let used = width("gates  ")
            + width("✓ a gate with a long name, format  ")
            + width("✓ a gate with a long name, lint  ")
            + width("⠋ every test of the whole workspace 1m 20s  ")
            + width("· mutants  ")
            + width("1 commit, 1 file");
        let inside = usize::from(columns - LIST_WIDTH) - 5;
        assert_eq!(inside, used);
    }

    #[test]
    fn a_gate_with_a_name_that_does_not_fit_still_shows_its_time() {
        let size = (100, 34);
        let (mut overview, mut results) = third_gate_runs();
        let name = "a very long name ".repeat(9);
        overview
            .running_check
            .as_mut()
            .unwrap()
            .name
            .clone_from(&name);
        results.running_gate.as_mut().unwrap().name = name;
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app, 0, size);
        app.settle_details();
        give_results(&mut app, results);

        let row = row_with(&screen(&mut app, 0, size), " gates  ");
        assert!(row.contains("… 1m 20s  +3 more"), "{row}");
        assert!(row.contains(" more 1 commit, 1 file"), "{row}");
    }

    #[test]
    fn all_marks_on_the_screen_are_the_same_at_any_time() {
        for size in SIZES {
            let mut board = app(Scheme::Dark, three_working_tasks());
            let mut details = details(size);
            for millis in (0..2000).step_by(50) {
                let expected = TURN[usize::try_from(millis / 100 % 10).unwrap()];
                // The three cards, and then the step, the state, and the gate.
                for app in [&mut board, &mut details] {
                    let shown = screen(app, millis, size);
                    let marks = marks(&shown);
                    assert!(marks.len() >= 3, "{}", text(&shown));
                    assert!(marks.iter().all(|&mark| mark == expected), "{marks:?}");
                }
                let steps = text(&screen(&mut details, millis, size));
                assert!(steps.contains(&format!("{expected} gates ")), "{steps}");
            }
        }
    }

    /// How long the loop waits after a drawing 30 ms after a turn.
    fn waits(app: &mut App, size: (u16, u16)) -> Duration {
        screen(app, 30, size);
        patience(app, Instant::now())
    }

    #[test]
    fn nothing_is_redrawn_more_often_while_no_task_works() {
        let idle = [
            (TaskState::Queued, "waits for a slot"),
            (TaskState::NeedsReview, "nothing changed"),
            (TaskState::Passed, "every check passed"),
            // This one only looks like a mark that turns.
            (TaskState::Failed, "⠋"),
            (TaskState::Error, "agent: exit code 1"),
        ];
        let idle: Vec<_> = (1..)
            .zip(idle)
            .map(|(id, (state, reason))| task(id, state, reason, 60))
            .collect();
        for size in SIZES {
            assert_eq!(waits(&mut app(Scheme::Dark, vec![]), size), TICK);
            let mut app = app(Scheme::Dark, idle.clone());
            assert_ne!(marks(&screen(&mut app, 30, size)), [""; 0]);
            assert_eq!(waits(&mut app, size), TICK);

            let working = [idle.clone(), vec![task(9, TaskState::Running, "", 60)]];
            let mut app = crate::fixtures::app(Scheme::Dark, working.concat());
            assert_eq!(waits(&mut app, size), Duration::from_millis(70));
            app.has_motion = false;
            assert_eq!(waits(&mut app, size), TICK);
        }
    }

    #[test]
    fn a_gate_that_waits_does_not_turn_and_shows_no_time() {
        for size in SIZES {
            let (overview, results) = last_gate_waits(None);
            let mut board = app(Scheme::Dark, vec![overview.clone()]);
            screen(&mut board, 0, size);
            board.settle_details();
            give_results(&mut board, results.clone());
            let mut details = app(Scheme::Dark, vec![overview]);
            screen(&mut details, 0, size);
            open(&mut details, results, &named);
            for app in [&mut board, &mut details] {
                let first = screen(app, 0, size);
                assert_eq!(marks(&first), [""; 0], "{}", text(&first));
                for millis in [100, 1000, 30_000] {
                    assert_eq!(changes(&first, &screen(app, millis, size)), []);
                }
                assert_eq!(waits(app, size), TICK);
            }
        }
    }

    #[test]
    fn nothing_is_redrawn_more_often_while_the_working_tasks_are_out_of_view() {
        let size = (80, 24);
        let mut tasks: Vec<_> = (1..=40)
            .map(|id| task(id, TaskState::Failed, "test: exit code 1", 60))
            .collect();
        tasks.push(task(50, TaskState::Running, "setup finished", 60));
        let mut app = app(Scheme::Dark, tasks);
        screen(&mut app, 0, size);
        app.spaces.shown_mut().select(TaskId::new(1).unwrap());
        assert_eq!(marks(&screen(&mut app, 30, size)), [""; 0]);
        assert_eq!(waits(&mut app, size), TICK);

        app.spaces.shown_mut().select(TaskId::new(50).unwrap());
        assert_eq!(waits(&mut app, size), Duration::from_millis(70));
    }

    #[test]
    fn without_the_motion_the_mark_of_what_runs_stands_still() {
        for size in SIZES {
            let mut board = app(Scheme::Dark, three_working_tasks());
            let mut details = details(size);
            for app in [&mut board, &mut details] {
                app.has_motion = false;
                let first = screen(app, 0, size);
                assert_eq!(marks(&first), [""; 0]);
                assert!(text(&first).contains('▸'));
                for millis in [100, 250, 900] {
                    assert_eq!(changes(&first, &screen(app, millis, size)), []);
                }
            }
            // The time of the gate goes on.
            let later = text(&screen(&mut details, 1000, size));
            assert!(later.contains("1m 21s"), "{later}");
        }
    }

    #[test]
    fn a_turn_sends_only_the_marks_to_the_terminal() {
        let sent = RefCell::new(Vec::new());
        let viewport = Viewport::Fixed(Rect::new(0, 0, 120, 34));
        let screen = Screen::new(Writes(&sent));
        let mut terminal = Terminal::with_options(screen, TerminalOptions { viewport }).unwrap();
        let mut app = app(Scheme::Dark, three_working_tasks());
        let mut turn = |millis| {
            let at = now() + Duration::from_millis(millis);
            sent.borrow_mut().clear();
            terminal
                .draw(|frame| view::draw(&mut app, at, frame))
                .unwrap();
            String::from_utf8(sent.borrow().clone()).unwrap()
        };

        assert!(turn(0).len() > 1000);
        let after = turn(100);
        let printed: String = after.chars().filter(|char| !char.is_ascii()).collect();
        assert!(printed.chars().count() >= 3, "{printed}");
        assert!(printed.chars().all(|char| char == '⠙'), "{after:?}");
        assert!(after.len() < 400, "{} bytes: {after:?}", after.len());
        assert!(!turn(150).contains('⠙'), "nothing has turned");
    }

    struct Writes<'a>(&'a RefCell<Vec<u8>>);

    impl std::io::Write for Writes<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn after(millis: u64) -> Motion {
        Motion {
            now: now() + Duration::from_millis(millis),
            is_on: true,
        }
    }

    #[test]
    fn the_mark_of_what_runs_goes_around_once_a_second() {
        let seen: String = (0..20)
            .map(|step| after(step * 100).symbol(Mark::Runs))
            .collect();

        assert_eq!(seen, "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏");
        assert_eq!(after(99).symbol(Mark::Runs), "⠋");
        assert_eq!(after(199).symbol(Mark::Runs), "⠙");
    }

    #[test]
    fn every_mark_of_what_runs_is_one_cell_wide() {
        for mark in TURN.into_iter().chain([AT_REST]) {
            assert_eq!(width(mark), 1, "{mark}");
        }
    }

    #[test]
    fn nothing_turns_while_the_motion_is_off_and_no_other_mark_ever_does() {
        for millis in [0, 100, 250, 900] {
            let off = Motion {
                is_on: false,
                ..after(millis)
            };
            assert_eq!(off.symbol(Mark::Runs), "▸");
            assert_eq!(after(millis).symbol(Mark::Still("✓")), "✓");
        }
    }

    #[test]
    fn the_next_turn_is_when_the_mark_changes() {
        assert_eq!(after(0).next_turn(), Duration::from_millis(100));
        assert_eq!(after(30).next_turn(), Duration::from_millis(70));
        assert_eq!(after(1099).next_turn(), Duration::from_millis(1));
    }

    #[test]
    fn the_time_that_something_runs_is_in_its_two_largest_units() {
        let ran = |seconds| after(0).running_for(now() - Duration::from_secs(seconds));

        assert_eq!(ran(0), "0s");
        assert_eq!(ran(59), "59s");
        assert_eq!(ran(60), "1m 0s");
        assert_eq!(ran(80), "1m 20s");
        assert_eq!(ran(3599), "59m 59s");
        assert_eq!(ran(3600), "1h 0m");
        assert_eq!(ran(3 * 3600 + 5 * 60 + 59), "3h 5m");
        assert_eq!(after(0).running_for(now() + Duration::from_secs(90)), "0s");
    }
}
