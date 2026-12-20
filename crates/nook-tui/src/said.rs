//! A message that only confirms what was done goes away on its own.
//!
//! Its time begins with the first drawing that has it, so a message that waits until a
//! dialog is closed has all of it. The message has that time with it, so one that
//! replaces another begins anew, also if both say the same.

use std::time::{Duration, SystemTime};

use crate::app::{App, Bottom};

/// How long such a message stays.
pub(crate) const STAYS: Duration = Duration::from_secs(4);

impl Bottom {
    /// Confirms what was done, and asks nothing of the user.
    pub(crate) fn done(text: impl Into<String>) -> Self {
        Self::Done {
            text: text.into(),
            since: None,
        }
    }
}

impl App {
    /// How long it is until the message that is shown goes away on its own, if it does.
    pub(crate) fn message_goes_in(&self) -> Option<Duration> {
        let Bottom::Done {
            since: Some(since), ..
        } = self.bottom
        else {
            return None;
        };
        let shown = self.clock.duration_since(since).unwrap_or_default();
        Some(STAYS.saturating_sub(shown))
    }

    /// Sets the time of the screen, and takes the message away if its time is over. What
    /// waited is said then.
    pub(crate) fn set_clock(&mut self, now: SystemTime) {
        self.clock = now;
        if self.message_goes_in() == Some(Duration::ZERO) {
            self.bottom = Bottom::Keys;
            self.say_what_waited();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{Event, KeyCode};
    use unicode_segmentation::UnicodeSegmentation;

    use super::STAYS;
    use crate::app::{App, Bottom, LeaveKey};
    use crate::field::Field;
    use crate::fixtures::{LANGUAGES, app, managing, now, render_at, task, text, usage};
    use crate::projects::LIST_WIDTH;
    use crate::text::width;
    use crate::theme::Scheme;
    use crate::{TICK, patience};

    const SIZE: (u16, u16) = (120, 34);
    const SAID: &str = "The project is now called api.";
    const MILLI: Duration = Duration::from_millis(1);
    /// Just before the time is over.
    const ALMOST: Duration = STAYS.saturating_sub(MILLI);

    fn board() -> App {
        let waits = task(1, TaskState::NeedsReview, "nothing changed", 60);
        app(Scheme::Plain, vec![waits])
    }

    /// The screen so long after [`now`].
    fn screen(app: &mut App, after: Duration) -> String {
        text(render_at(app, now() + after, SIZE).backend().buffer())
    }

    fn press(app: &mut App, key: KeyCode) {
        app.event(Event::Key(key.into()));
    }

    /// What can be on the screen when something is said, and where that is then.
    #[derive(Debug, Clone, Copy)]
    struct Place {
        size: (u16, u16),
        /// Opens it.
        key: KeyCode,
        /// The row from the top, and the columns of it that are free.
        y: u16,
        free: (u16, u16),
        has_usage: bool,
    }

    const PLACES: [Place; 6] = {
        let board = Place {
            size: (120, 34),
            // It hides the list of projects.
            key: KeyCode::Char('b'),
            y: 32,
            free: (0, 120),
            has_usage: true,
        };
        let list = Place {
            key: KeyCode::Char('w'),
            free: (LIST_WIDTH, 120),
            ..board
        };
        let details = Place {
            key: KeyCode::Enter,
            y: 29,
            free: (5, 115),
            has_usage: false,
            ..board
        };
        let small = Place {
            size: (80, 24),
            // The list is not there before it is opened.
            key: KeyCode::Null,
            y: 22,
            free: (0, 80),
            has_usage: true,
        };
        let small_list = Place {
            key: KeyCode::Char('w'),
            free: (LIST_WIDTH, 80),
            ..small
        };
        let small_details = Place {
            key: KeyCode::Enter,
            y: 20,
            free: (2, 78),
            has_usage: false,
            ..small
        };
        [board, list, details, small, small_list, small_details]
    };

    impl Place {
        fn open(self) -> App {
            let mut app = managing(Scheme::Plain);
            app.usage = Some(usage([5, 49]));
            render_at(&mut app, now(), self.size);
            press(&mut app, self.key);
            app
        }

        /// What is before the free columns of the row, what is in them, and what is
        /// after them.
        fn row(self, app: &mut App, after: Duration) -> [String; 3] {
            let terminal = render_at(app, now() + after, self.size);
            let buffer = terminal.backend().buffer();
            let (from, to) = self.free;
            [0..from, from..to, to..self.size.0]
                .map(|columns| columns.map(|x| buffer[(x, self.y)].symbol()).collect())
        }
    }

    #[test]
    fn it_is_at_the_right_end_and_what_stays_is_at_the_left() {
        for place in PLACES {
            let mut app = place.open();
            let without = place.row(&mut app, STAYS);
            assert_eq!(without[1].ends_with("49% 1d7h "), place.has_usage);
            let room = usize::from(place.free.1 - place.free.0) - 2;
            let beside = |said: String| [without[0].clone(), said, without[2].clone()];

            app.bottom = Bottom::Message(SAID.to_owned());
            let stays = place.row(&mut app, Duration::ZERO);
            assert_eq!(stays, beside(format!(" {SAID:<room$} ")), "{place:?}");
            app.bottom = Bottom::done(SAID);
            let goes = place.row(&mut app, Duration::ZERO);
            assert_eq!(goes, beside(format!(" {SAID:>room$} ")), "{place:?}");

            assert_eq!(place.row(&mut app, STAYS), without, "{place:?}");
        }
    }

    #[test]
    fn a_message_that_is_too_long_is_cut_at_its_end() {
        let long = "0123456789".repeat(20);
        for place in PLACES {
            let mut app = place.open();
            let room = usize::from(place.free.1 - place.free.0) - 2;
            let cut = format!(" {}… ", &long[..room - 1]);
            for bottom in [Bottom::Message(long.clone()), Bottom::done(long.as_str())] {
                app.bottom = bottom;
                let [_, said, _] = place.row(&mut app, Duration::ZERO);
                assert_eq!(said, cut, "{place:?}");
            }
        }
    }

    #[test]
    fn text_in_any_language_ends_where_the_usage_does() {
        for (language, said) in LANGUAGES {
            let mut app = board();
            app.bottom = Bottom::done(said);
            let terminal = render_at(&mut app, now(), SIZE);
            let buffer = terminal.backend().buffer();
            let start = SIZE.0 - 1 - u16::try_from(width(said)).unwrap();
            let first = said.graphemes(true).next().unwrap();
            let y = SIZE.1 - 2;
            assert_eq!(buffer[(start, y)].symbol(), first, "{language}");
            assert_eq!(buffer[(start - 1, y)].symbol(), " ", "{language}");
        }
    }

    #[test]
    fn a_message_that_replaces_another_has_its_whole_time() {
        for second in [SAID, "Stopped task 1."] {
            let mut app = board();
            app.tell(Bottom::done(SAID));
            assert!(screen(&mut app, Duration::ZERO).contains(SAID));
            assert!(screen(&mut app, ALMOST).contains(SAID));

            app.tell(Bottom::done(second));

            assert!(screen(&mut app, ALMOST).contains(second));
            assert!(screen(&mut app, ALMOST + ALMOST).contains(second));
            assert!(!screen(&mut app, ALMOST + STAYS).contains(second));
        }
    }

    #[test]
    fn the_next_key_still_takes_the_message_away_at_once() {
        let mut app = board();
        app.tell(Bottom::done(SAID));
        screen(&mut app, Duration::ZERO);

        press(&mut app, KeyCode::Char('j'));

        assert!(!screen(&mut app, MILLI).contains(SAID));
    }

    #[test]
    fn everything_else_stays_until_the_user_does_something() {
        for stays in [
            Bottom::Wrong("Task 1 was not stopped: it has ended".to_owned()),
            Bottom::Message("Rejected task 1. t runs the agent again.".to_owned()),
            Bottom::Leave(LeaveKey::Q),
            Bottom::Find(Field::line()),
            Bottom::Command(Field::line()),
        ] {
            let mut app = board();
            app.bottom = stays;
            let first = screen(&mut app, Duration::ZERO);
            // A field takes its width from the first drawing.
            let stays = app.bottom.clone();
            assert_ne!(stays, Bottom::Keys);
            for after in [STAYS, STAYS * 10] {
                assert_eq!(patience(&app, Instant::now()), TICK);
                let later = screen(&mut app, after);
                let rows = |screen: &str| -> Vec<String> {
                    screen.lines().skip(32).map(str::to_owned).collect()
                };
                assert_eq!(rows(&later), rows(&first));
                assert_eq!(app.bottom, stays);
            }
        }
    }

    #[test]
    fn a_message_that_waited_for_a_dialog_has_its_whole_time() {
        let mut app = board();
        press(&mut app, KeyCode::Char('n'));
        app.tell(Bottom::done(SAID));
        assert!(!screen(&mut app, Duration::ZERO).contains(SAID));
        let closed = STAYS * 10;
        assert!(!screen(&mut app, closed).contains(SAID));

        press(&mut app, KeyCode::Esc);

        assert!(screen(&mut app, closed).contains(SAID));
        assert!(screen(&mut app, closed + ALMOST).contains(SAID));
        assert!(!screen(&mut app, closed + STAYS).contains(SAID));
    }

    #[test]
    fn what_waited_is_said_once_the_message_before_it_is_gone() {
        let mut app = board();
        app.bottom = Bottom::done(SAID);
        let wrong = "No new task: the daemon does not run";
        app.later = Some(Bottom::Wrong(wrong.to_owned()));
        assert!(!screen(&mut app, Duration::ZERO).contains(wrong));

        let after = screen(&mut app, STAYS);

        assert!(after.contains(wrong) && !after.contains(SAID), "{after}");
    }

    #[test]
    fn a_clock_that_is_set_back_does_not_keep_the_message() {
        let mut app = board();
        app.tell(Bottom::done(SAID));
        let before = Duration::from_hours(1);
        screen(&mut app, before);

        assert!(screen(&mut app, Duration::ZERO).contains(SAID));
        assert!(!screen(&mut app, STAYS).contains(SAID));
    }

    /// When the loop draws if nothing comes in, from a drawing at `first` until one at
    /// `end` or later.
    fn drawings(app: &mut App, first: Duration, end: Duration) -> Vec<(Duration, bool)> {
        let mut drawings = Vec::new();
        let mut at = first;
        while at <= end {
            let has_it = screen(app, at).contains(SAID);
            drawings.push((at, has_it));
            at += patience(app, Instant::now());
        }
        drawings
    }

    #[test]
    fn the_screen_is_drawn_when_the_time_is_over_and_once_a_second_until_then() {
        let seconds = |all: &[(f64, bool)]| -> Vec<_> {
            let all = all.iter();
            all.map(|&(at, has_it)| (Duration::from_secs_f64(at), has_it))
                .collect()
        };
        let mut app = board();
        app.tell(Bottom::done(SAID));
        screen(&mut app, Duration::ZERO);
        // A drawing for something else, such as news from the daemon, comes between.
        let drawn = drawings(&mut app, Duration::from_millis(500), STAYS + TICK);

        let expected = [
            (0.5, true),
            (1.5, true),
            (2.5, true),
            (3.5, true),
            (4.0, false),
            (5.0, false),
        ];
        assert_eq!(drawn, seconds(&expected));
    }
}
