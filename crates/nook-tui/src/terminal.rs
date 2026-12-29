//! Taking the terminal over, and giving it back.

use std::cell::Cell;
use std::ffi::OsStr;
use std::io::{self, Stdout};
use std::mem::ManuallyDrop;
use std::panic::{self, AssertUnwindSafe};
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
    /// As terminals always did. `shift+enter` is the same as `enter`, and `ctrl` with some
    /// digits is that digit alone, `esc`, or another key.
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
        if CATCHES.get() {
            return;
        }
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

thread_local! {
    /// Whether a panic of this thread is no reason to give the terminal back.
    static CATCHES: Cell<bool> = const { Cell::new(false) };
}

/// Does `work`, whose panic is not the end of the UI. It is `None` then.
pub(crate) fn catching<T>(work: impl FnOnce() -> T) -> Option<T> {
    let before = CATCHES.replace(true);
    let done = panic::catch_unwind(AssertUnwindSafe(work));
    CATCHES.set(before);
    done.ok()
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
mod tests;
