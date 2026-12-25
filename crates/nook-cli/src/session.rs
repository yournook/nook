//! Talking to an interactive agent: the terminal of the user shows the one that
//! the daemon runs the agent on.
//!
//! What the agent prints never goes to the user's terminal as it is. It is the
//! recording of the whole session, with questions to the terminal that were
//! answered long ago. It goes to a `vt100` parser, and the screen of that is drawn.

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Read, Write};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use nook_client::text::one_line;
use nook_client::{self as client, Attempt, Connection, SessionWriter, Subscription, unexpected};
use nook_core::account::{AccountName, AccountReport};
use nook_core::config::Kind;
use nook_core::protocol::{ErrorCode, Response};
use nook_core::task::TaskId;
use nook_core::terminal::TerminalSize;
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;
use vt100::{Parser, Screen};

use crate::{Here, host};

/// How long the screen may stay as it is while more output keeps arriving.
const REDRAW: Duration = Duration::from_millis(50);

/// The key `ctrl+g`, the only one that does not go to the agent.
const PREFIX: u8 = 0x07;

/// Fails if the user cannot see or type in a session here.
pub fn ensure_terminal() -> anyhow::Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "talking to an agent needs a terminal for both input and output"
    );
    Ok(())
}

/// Lets the user sign in to the new account `name` of the agents of `kind`, and returns it.
pub fn sign_in(
    connection: Connection,
    kind: Kind,
    name: AccountName,
) -> anyhow::Result<AccountReport> {
    println!(
        "{} signs in, and gets every key but ctrl+g: ctrl+g q cancels it",
        kind.title()
    );
    match show(connection.sign_in(kind, name, window_size())?)? {
        Left::Ended(last) => match *last {
            Response::AccountAdded(account) => Ok(account),
            other => Err(unexpected(other)),
        },
        Left::Detached => bail!("the sign-in was cancelled"),
    }
}

/// Shows the session of the task `id` until it ends or the user leaves, and says
/// how the task goes on.
pub fn attach(here: Here, id: TaskId) -> anyhow::Result<()> {
    let project = here.name();
    let again = host::command_for(&here.daemon, &format!("task attach {id}"));
    println!(
        "the agent of task {id} gets every key but ctrl+g: ctrl+g q leaves it running, and \
         ctrl+g ctrl+g sends ctrl+g\n\
         `{again}` comes back to it"
    );
    let session = here.connection.attach(project.clone(), id, window_size())?;
    match show(session)? {
        Left::Detached => println!("left the agent of task {id}, which goes on"),
        // Not `connect`, which would start a daemon if this one has stopped.
        Left::Ended(_) => match client::attempt(&here.daemon)? {
            Attempt::Ready(mut connection) => {
                let task = connection.task_details(project, id)?.task;
                println!(
                    "the session has ended; task {id} is {}: {}",
                    task.state,
                    one_line(&task.reason)
                );
            }
            _ => println!("the session has ended; the daemon has stopped"),
        },
    }
    Ok(())
}

/// How [`show`] ended.
enum Left {
    /// With the last message, which is about how it ended.
    Ended(Box<Response>),
    Detached,
}

/// Shows the session until it ends or the user leaves. If the agent ended a sign-in without a
/// login, its last screen stays on the terminal, because only the agent has said why.
fn show((mut session, writer): (Subscription, SessionWriter)) -> anyhow::Result<Left> {
    // Until the agent starts, the terminal stays as it is, so ctrl+c ends nook.
    let size = match session.next().context("lost the daemon")? {
        Response::SessionResized(size) => size,
        // The agent was never started, for example because setup failed.
        last @ Response::SessionEnded => return Ok(Left::Ended(Box::new(last))),
        other => return Err(unexpected(other)),
    };
    let mut display = Display::open(size)?;
    let writer = Arc::new(writer);
    let detached = Arc::new(AtomicBool::new(false));
    follow_signals(&writer, &detached)?;
    follow_keys(&writer, &detached);
    let mut drawn = Instant::now();
    loop {
        match session.next() {
            Ok(Response::SessionResized(TerminalSize { rows, cols })) => {
                display.parser.screen_mut().set_size(rows, cols);
            }
            Ok(Response::SessionOutput(output)) => display.parser.process(&output.bytes),
            Ok(last @ (Response::SessionEnded | Response::AccountAdded(_))) => {
                return Ok(Left::Ended(Box::new(last)));
            }
            Ok(other) => {
                // If something else ended the sign-in, the screen can have a code that is still
                // valid.
                let code = match &other {
                    Response::Error { code, .. } => Some(code),
                    _ => None,
                };
                if code == Some(&ErrorCode::SignInFailed) {
                    display.leaves = text_of(display.parser.screen());
                }
                return Err(unexpected(other));
            }
            Err(_) if detached.load(Ordering::SeqCst) => return Ok(Left::Detached),
            Err(error) => return Err(anyhow::Error::from(error).context("lost the daemon")),
        }
        if !session.has_more() || drawn.elapsed() >= REDRAW {
            display.draw().context("could not draw the session")?;
            drawn = Instant::now();
        }
    }
}

/// Passes a change of the window size on, and leaves the session when the process
/// is asked to end, so that the terminal is given back.
fn follow_signals(writer: &Arc<SessionWriter>, detached: &Arc<AtomicBool>) -> anyhow::Result<()> {
    let mut signals =
        Signals::new([SIGWINCH, SIGTERM, SIGHUP]).context("could not listen for signals")?;
    // The window may have changed before the signals were listened for.
    let _ = writer.resize(window_size());
    let (writer, detached) = (Arc::clone(writer), Arc::clone(detached));
    thread::spawn(move || {
        for signal in signals.forever() {
            if signal == SIGWINCH {
                // It fails if the session has ended, which the main thread notices.
                let _ = writer.resize(window_size());
            } else {
                detach(&writer, &detached);
            }
        }
    });
    Ok(())
}

/// Sends what the user types.
fn follow_keys(writer: &Arc<SessionWriter>, detached: &Arc<AtomicBool>) {
    let (writer, detached) = (Arc::clone(writer), Arc::clone(detached));
    thread::spawn(move || {
        let mut keys = Keys::default();
        let mut buffer = [0; 4096];
        loop {
            let typed = match io::stdin().read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) | Err(_) => break,
                Ok(read) => keys.take(&buffer[..read]),
            };
            if writer.input(&typed.for_agent).is_err() {
                // The connection has ended, which the main thread notices.
                return;
            }
            if typed.leaves {
                break;
            }
        }
        detach(&writer, &detached);
    });
}

fn detach(writer: &SessionWriter, detached: &AtomicBool) {
    detached.store(true, Ordering::SeqCst);
    writer.detach();
}

/// Tells the keys for the agent from those for nook.
#[derive(Default)]
struct Keys {
    /// Whether the last key was [`PREFIX`].
    after_prefix: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Typed {
    for_agent: Vec<u8>,
    leaves: bool,
}

impl Keys {
    fn take(&mut self, bytes: &[u8]) -> Typed {
        let mut for_agent = Vec::new();
        for &byte in bytes {
            match (std::mem::take(&mut self.after_prefix), byte) {
                (false, PREFIX) => self.after_prefix = true,
                (true, b'q') => {
                    return Typed {
                        for_agent,
                        leaves: true,
                    };
                }
                _ => for_agent.push(byte),
            }
        }
        Typed {
            for_agent,
            leaves: false,
        }
    }
}

/// The size of the user's terminal, or the usual one if it does not tell.
fn window_size() -> TerminalSize {
    let (rows, cols) = tcgetwinsize(io::stdout()).map_or((0, 0), |size| (size.ws_row, size.ws_col));
    TerminalSize {
        rows: NonZeroU16::new(rows).unwrap_or(TerminalSize::DEFAULT.rows),
        cols: NonZeroU16::new(cols).unwrap_or(TerminalSize::DEFAULT.cols),
    }
}

fn blank(rows: NonZeroU16, cols: NonZeroU16) -> Parser {
    Parser::new(rows, cols, 0)
}

/// The user's terminal while it shows a session: in raw mode and on the alternate
/// screen. Both are undone when the value is dropped.
struct Display {
    /// The terminal of the agent.
    parser: Parser,
    /// What the user's terminal shows, and the size that it had then.
    shown: Option<(Screen, TerminalSize)>,
    settings: Termios,
    /// What is written to the user's own screen at the end, for a terminal in raw mode.
    leaves: String,
}

impl Display {
    fn open(size: TerminalSize) -> anyhow::Result<Self> {
        let settings =
            tcgetattr(io::stdin()).context("could not read the settings of the terminal")?;
        let mut raw = settings.clone();
        raw.make_raw();
        // Made first, so that it undoes what the next steps did if one fails.
        let display = Self {
            parser: blank(size.rows, size.cols),
            shown: None,
            settings,
            leaves: String::new(),
        };
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)
            .context("could not change the settings of the terminal")?;
        write("\x1b[?1049h").context("could not draw the session")?;
        Ok(display)
    }

    /// Draws what has changed. If another client made the terminal of the agent
    /// larger than the window, the rest is cut off.
    fn draw(&mut self) -> io::Result<()> {
        let window = window_size();
        let mut screen = self.parser.screen().clone();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.min(window.rows), cols.min(window.cols));
        screen.set_size(rows, cols);

        let mut out = String::from("\x1b[?25l");
        let blank = blank(rows, cols).screen().clone();
        let (contents, modes) = match self.shown.take() {
            Some((shown, was)) if shown.size() == (rows, cols) && was == window => {
                (shown.clone(), shown)
            }
            before => {
                out += "\x1b[m\x1b[2J";
                let modes = before.map_or_else(|| blank.clone(), |(shown, _)| shown);
                (blank, modes)
            }
        };
        for (row, changes) in screen.rows_diff(&contents, 0, cols.get()).enumerate() {
            if !changes.is_empty() {
                let _ = write!(out, "\x1b[m\x1b[{};1H{changes}", row + 1);
            }
        }
        out += &screen.input_mode_diff(&modes);
        let (row, col) = screen.cursor_position();
        // After the last column, the cursor of the parser is outside of the row.
        let _ = write!(out, "\x1b[{};{}H", row + 1, (col + 1).min(cols.get()));
        if !screen.hide_cursor() {
            out += "\x1b[?25h";
        }
        self.shown = Some((screen, window));
        write(&out)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let mut out = String::new();
        if let Some((shown, _)) = &self.shown {
            let (rows, cols) = shown.size();
            out += &blank(rows, cols).screen().input_mode_diff(shown);
        }
        out += "\x1b[m\x1b[?25h\x1b[?1049l";
        out += &self.leaves;
        // Nothing can be done about a terminal that is gone.
        let _ = write(&out);
        let _ = tcsetattr(io::stdin(), OptionalActions::Flush, &self.settings);
    }
}

/// What `screen` shows, without the empty rows below it, for a terminal in raw mode.
fn text_of(screen: &Screen) -> String {
    let contents = screen.contents();
    contents.lines().flat_map(|row| [row, "\r\n"]).collect()
}

fn write(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use nook_core::terminal::TerminalSize;

    use super::{Keys, Typed, blank, text_of};

    #[test]
    fn the_text_of_a_screen_has_its_rows_without_colors_and_empty_ones_below() {
        let size = TerminalSize::DEFAULT;
        let mut parser = blank(size.rows, size.cols);
        assert_eq!(text_of(parser.screen()), "");
        parser.process(b"\x1b[31mnot valid\x1b[m\r\n\r\ncode > ");
        let text = text_of(parser.screen());
        assert_eq!(text.replace(" \r", "\r"), "not valid\r\n\r\ncode >\r\n");
    }

    fn typed(for_agent: &[u8], leaves: bool) -> Typed {
        Typed {
            for_agent: for_agent.to_vec(),
            leaves,
        }
    }

    #[test]
    fn only_the_prefix_and_what_follows_it_is_kept_from_the_agent() {
        let take = |bytes: &[u8]| Keys::default().take(bytes);

        assert_eq!(take(b"\x03\x1bq\xff\r"), typed(b"\x03\x1bq\xff\r", false));
        assert_eq!(take(b"a\x07\x07b"), typed(b"a\x07b", false));
        assert_eq!(take(b"a\x07xq"), typed(b"axq", false));
        assert_eq!(take(b"a\x07qb"), typed(b"a", true));
    }

    #[test]
    fn the_prefix_works_in_a_read_of_its_own() {
        let mut keys = Keys::default();

        assert_eq!(keys.take(b"\x07"), typed(b"", false));
        assert_eq!(keys.take(b"q"), typed(b"", true));
    }
}
