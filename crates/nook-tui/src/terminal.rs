//! Taking the terminal over, and giving it back.

use std::io::{self, Stdout};
use std::mem::ManuallyDrop;
use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

/// The terminal that the UI draws on.
pub(crate) type Tui = Terminal<CrosstermBackend<Stdout>>;

/// Whether the terminal is taken over and not yet given back.
static TAKEN: AtomicBool = AtomicBool::new(false);

type Hook = dyn Fn(&panic::PanicHookInfo<'_>) + Sync + Send + 'static;

/// Runs `run` on the terminal in raw mode, on the alternate screen, with the
/// mouse and bracketed paste on. When `run` returns, fails, or panics, all of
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
    run: impl FnOnce(&mut Tui) -> anyhow::Result<T>,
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
        EnableBracketedPaste
    )?;
    // Its own drop would show the cursor a second time, after a panic has
    // already given the terminal back.
    let mut terminal = ManuallyDrop::new(Terminal::new(CrosstermBackend::new(io::stdout()))?);
    run(&mut terminal)
}

/// Whether the terminal is still taken over. It is not once something gave it
/// back, such as a panic of another thread.
pub(crate) fn is_taken() -> bool {
    TAKEN.load(Ordering::SeqCst)
}

/// Undoes what [`with_terminal`] did. Only the first call does anything, so
/// that leaving the alternate screen a second time cannot move the cursor to
/// where it was saved, over a message.
fn give_back() {
    if TAKEN.swap(false, Ordering::SeqCst) {
        // Nothing can be done about a terminal that cannot be written to.
        let _ = execute!(
            io::stdout(),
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
        let result = with_terminal(|_| {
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
        let home = TempHome::new();
        let record = SettingsRecord::new(home.path());
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "terminal::tests::child_runs_with_terminal"])
            .args(["--nocapture", "--test-threads=1"])
            .env(CASE, case);
        let mut terminal = Terminal::spawn(record.wrap(&command), &TerminalOptions::default());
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
        }
    }
}
