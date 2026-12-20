//! Taking the terminal over, and giving it back.

use std::ffi::OsStr;
use std::io::{self, Stdout};
use std::mem::ManuallyDrop;
use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use ratatui::Terminal;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, supports_keyboard_enhancement,
};

use crate::screen::Screen;

/// The terminal that the UI draws on.
pub(crate) type Tui = Terminal<Screen<Stdout>>;

/// Whether the terminal is taken over and not yet given back.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Whether the terminal was told to report keys exactly.
static EXACT_KEYS: AtomicBool = AtomicBool::new(false);

/// How the terminal reports keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keyboard {
    /// Every key with its modifiers, by the kitty keyboard protocol.
    Exact,
    /// As terminals always did. `shift+enter` is the same as `enter`.
    Plain,
}

impl Keyboard {
    /// Asks the terminal, which has to be in raw mode. One that does not
    /// answer, or is called `dumb`, has a plain keyboard.
    fn detect(term: Option<&OsStr>) -> Self {
        if term.is_none_or(|term| term != "dumb")
            && matches!(supports_keyboard_enhancement(), Ok(true))
        {
            Self::Exact
        } else {
            Self::Plain
        }
    }

    /// The key to name for a new line. The others work too where the terminal
    /// reports them. `alt+enter` is not named for a plain keyboard, because on
    /// macOS many terminals send it as `enter`.
    pub(crate) fn new_line(self) -> &'static str {
        match self {
            Self::Exact => "shift+enter",
            Self::Plain => "ctrl+j",
        }
    }
}

type Hook = dyn Fn(&panic::PanicHookInfo<'_>) + Sync + Send + 'static;

/// Runs `run` on the terminal in raw mode, on the alternate screen, with the
/// mouse, bracketed paste, and reports of the focus on, and with exact keys if
/// the terminal can report them. When `run` returns, fails, or panics, all of
/// it is undone and the cursor is shown, once.
///
/// A panic restores the terminal before its message is printed, so that the
/// message stays on the screen of the shell. The previous panic hook then runs.
///
/// # Errors
///
/// Returns the error of `run`, and the error if the terminal cannot be taken
/// over.
pub(crate) fn with_terminal<T>(
    run: impl FnOnce(&mut Tui, Keyboard) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let previous: Arc<Hook> = Arc::from(panic::take_hook());
    let for_panics = Arc::clone(&previous);
    panic::set_hook(Box::new(move |info| {
        give_back();
        for_panics(info);
    }));
    let _guard = Guard { previous };

    enable_raw_mode()?;
    TAKEN.store(true, Ordering::SeqCst);
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        // For a terminal that has no alternate screen and keeps its text.
        Clear(ClearType::All),
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    let keyboard = Keyboard::detect(std::env::var_os("TERM").as_deref());
    if keyboard == Keyboard::Exact {
        EXACT_KEYS.store(true, Ordering::SeqCst);
        execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )?;
    }
    // Its own drop would show the cursor a second time, after a panic has
    // already given the terminal back.
    let mut terminal = ManuallyDrop::new(Terminal::new(Screen::new(io::stdout()))?);
    run(&mut terminal, keyboard)
}

/// Whether the terminal is still taken over. It is not once something gave it
/// back, such as a panic of another thread.
pub(crate) fn is_taken() -> bool {
    TAKEN.load(Ordering::SeqCst)
}

/// Undoes what [`with_terminal`] did. Only the first call does anything, so
/// that leaving the alternate screen a second time cannot move the cursor to
/// where it was saved, over a message.
pub(crate) fn give_back() {
    if TAKEN.swap(false, Ordering::SeqCst) {
        // Nothing can be done about a terminal that cannot be written to.
        // The alternate screen has its own setting of the keys.
        if EXACT_KEYS.swap(false, Ordering::SeqCst) {
            let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            io::stdout(),
            DisableFocusChange,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            Show
        );
        let _ = disable_raw_mode();
    }
}

struct Guard {
    previous: Arc<Hook>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        give_back();
        // The hook cannot be changed by a thread that panics.
        if !thread::panicking() {
            let previous = Arc::clone(&self.previous);
            panic::set_hook(Box::new(move |info| previous(info)));
        }
    }
}

#[cfg(test)]
mod tests {
    //! The tests that need a real terminal run this test binary again on a
    //! pseudo-terminal, with the name of one of the `child_*` tests, which do
    //! nothing in a normal run.

    use std::process::Command;
    use std::time::Duration;

    use nook_test_support::{Modes, SettingsRecord, TempHome, Terminal, TerminalOptions};

    use super::with_terminal;

    const LONG: Duration = Duration::from_secs(60);

    /// What `with_terminal` is made to do in the child.
    const CASE: &str = "NOOK_TUI_TERMINAL_CASE";

    fn case() -> Option<String> {
        std::env::var(CASE).ok()
    }

    #[test]
    fn child_runs_with_terminal() {
        let Some(case) = case() else { return };
        let result = with_terminal(|_, _| {
            println!("inside");
            match case.as_str() {
                "return" => Ok(()),
                "error" => anyhow::bail!("the helper fails"),
                "panic" => panic!("the helper panics"),
                other => panic!("no case {other}"),
            }
        });
        if let Err(error) = result {
            println!("error: {error}");
            std::process::exit(3);
        }
    }

    /// Runs the case in a terminal and returns what it showed, with the
    /// settings before and after.
    fn run(case: &str) -> (Terminal, SettingsRecord, TempHome) {
        run_on(case, &TerminalOptions::default())
    }

    fn run_on(case: &str, options: &TerminalOptions) -> (Terminal, SettingsRecord, TempHome) {
        let home = TempHome::new();
        let record = SettingsRecord::new(home.path());
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "terminal::tests::child_runs_with_terminal"])
            .args(["--nocapture", "--test-threads=1"])
            .env(CASE, case);
        let mut terminal = Terminal::spawn(record.wrap(&command), options);
        terminal.wait_for_exit(LONG);
        (terminal, record, home)
    }

    #[test]
    fn the_terminal_is_given_back_when_the_work_returns() {
        let (terminal, record, _home) = run("return");

        assert_eq!(record.exit_code(), 0);
        assert_eq!(record.before(), record.after());
        assert_eq!(terminal.modes(), Modes::PLAIN);
        // What was drawn on the alternate screen is gone.
        assert!(!terminal.screen_text().contains("inside"));
    }

    #[test]
    fn the_terminal_is_given_back_when_the_work_fails() {
        let (terminal, record, _home) = run("error");

        assert_eq!(record.exit_code(), 3);
        assert_eq!(record.before(), record.after());
        assert_eq!(terminal.modes(), Modes::PLAIN);
        assert!(terminal.screen_text().contains("error: the helper fails"));
    }

    #[test]
    fn the_terminal_is_given_back_before_the_message_of_a_panic_is_printed() {
        let (terminal, record, _home) = run("panic");

        assert_eq!(record.exit_code(), 101);
        assert_eq!(record.before(), record.after());
        assert_eq!(terminal.modes(), Modes::PLAIN);
        let screen = terminal.screen_text();
        assert!(screen.contains("the helper panics"), "{screen}");
        assert!(!screen.contains("inside"), "{screen}");
    }

    /// How often `sequence` is in what the program printed.
    fn times(terminal: &Terminal, sequence: &str) -> usize {
        let output = String::from_utf8_lossy(&terminal.output()).into_owned();
        output.matches(sequence).count()
    }

    #[test]
    fn the_terminal_is_given_back_once_whatever_the_way_out() {
        for case in ["return", "error", "panic"] {
            let (terminal, _record, _home) = run(case);

            // Leaving the alternate screen twice would move the cursor to where
            // it was saved, over the message that follows.
            assert_eq!(times(&terminal, "\x1b[?1049h"), 1, "{case}: entered");
            assert_eq!(times(&terminal, "\x1b[?1049l"), 1, "{case}: left");
            assert_eq!(times(&terminal, "\x1b[?25h"), 1, "{case}: cursor shown");
            assert_eq!(times(&terminal, "\x1b[?2004l"), 1, "{case}: paste off");
            assert_eq!(times(&terminal, "\x1b[?1004h"), 1, "{case}: focus on");
            assert_eq!(times(&terminal, "\x1b[?1004l"), 1, "{case}: focus off");
        }
    }

    #[test]
    fn exact_keys_are_turned_on_only_where_the_terminal_has_them_and_off_on_every_way_out() {
        for case in ["return", "error", "panic"] {
            let options = TerminalOptions::default().exact_keys(true);
            let (terminal, _record, _home) = run_on(case, &options);

            assert_eq!(times(&terminal, "\x1b[>1u"), 1, "{case}: on");
            assert_eq!(terminal.modes(), Modes::PLAIN, "{case}");
        }
        let (terminal, _record, _home) = run("return");
        assert_eq!(times(&terminal, "\x1b[>1u"), 0, "a terminal without them");

        let dumb = TerminalOptions::default().env("TERM", "dumb");
        let (terminal, _record, _home) = run_on("return", &dumb);
        assert_eq!(times(&terminal, "\x1b[?u"), 0, "a dumb one is not asked");
    }
}
