//! What the agent prints never goes to the user's terminal as it is. It is the recording of the
//! whole session, with questions to the terminal that were answered long ago. It goes to a `vt100`
//! parser, and the screen of that is drawn.

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use nook_client::text::one_line;
use nook_client::{self as client, Attempt, Connection, SessionWriter, Subscription, unexpected};
use nook_core::records::config::Kind;
use nook_core::records::task::TaskId;
use nook_core::run::account::{AccountName, AccountReport};
use nook_core::run::terminal::TerminalSize;
use nook_core::service::protocol::{ErrorCode, Response};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;
use vt100::{Parser, Screen};

use crate::{Here, host, terminal};

/// How long the screen may stay as it is while more output keeps arriving.
const REDRAW: Duration = Duration::from_millis(50);

/// `ctrl+g`, the only key that does not go to the agent.
const PREFIX: u8 = 0x07;

pub fn ensure_terminal() -> anyhow::Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "this needs a terminal for both input and output"
    );
    Ok(())
}

pub fn sign_in(
    connection: Connection,
    kind: Kind,
    name: AccountName,
) -> anyhow::Result<AccountReport> {
    println!(
        "{} signs in, and gets every key but ctrl+g: ctrl+g q cancels it",
        kind.title()
    );
    match show(
        connection.sign_in(kind, name, window_size())?,
        Below(None),
        false,
    )? {
        Left::Ended(last) => match *last {
            Response::AccountAdded(account) => Ok(account),
            other => Err(unexpected(other)),
        },
        Left::Detached => bail!("the sign-in was cancelled"),
    }
}

pub fn attach(here: Here, id: TaskId) -> anyhow::Result<()> {
    let project = here.name();
    let again = host::command_for(&here.daemon, &format!("task attach {id}"));
    println!(
        "the agent of task {id} gets every key but ctrl+g: ctrl+g q leaves it running, and \
         ctrl+g ctrl+g sends ctrl+g\n\
         `{again}` comes back to it"
    );
    let session = here.connection.attach(project.clone(), id, window_size())?;
    match show(session, Below(None), false)? {
        Left::Detached => println!("left the agent of task {id}, which goes on"),
        // Not `connect`, which would start a daemon if this one has stopped.
        Left::Ended(_) => match client::attempt(&here.daemon)? {
            Attempt::Ready(mut connection) => {
                let task = connection.recorded_details(project, id)?.task;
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

/// What the last row of the window says while the session is shown, if there is something. The
/// session has the rows above, so that it gets each click where it was.
#[derive(Clone, Copy)]
pub struct Below(pub Option<&'static str>);

impl Below {
    /// What the session has of the window.
    pub fn room(self) -> TerminalSize {
        self.room_in(window_size())
    }

    fn room_in(self, window: TerminalSize) -> TerminalSize {
        let rows = NonZeroU16::new(window.rows.get() - 1).filter(|_| self.0.is_some());
        TerminalSize {
            rows: rows.unwrap_or(window.rows),
            ..window
        }
    }

    /// What of it fits in the last row of the `window`.
    fn draw(self, window: TerminalSize) -> String {
        let Some(says) = self.0.filter(|_| self.room_in(window) != window) else {
            return String::new();
        };
        // The rows after the first one have the rest.
        let mut parser = blank(TerminalSize::DEFAULT.rows, window.cols);
        parser.process(says.as_bytes());
        let row = { parser.screen().rows(0, window.cols.get()) }.next();
        format!("\x1b[{};1H\x1b[7m{}", window.rows, row.unwrap_or_default())
    }
}

pub enum Left {
    Ended(Box<Response>),
    Detached,
}

/// If the agent ended a sign-in without a login, its last screen stays on the terminal, because
/// only the agent has said why. So it does after every end if it `stays`.
pub fn show(
    (mut session, writer): (Subscription, SessionWriter),
    below: Below,
    stays: bool,
) -> anyhow::Result<Left> {
    // Until the agent starts, the terminal stays as it is, so ctrl+c ends nook.
    let size = match session.next().context("lost the daemon")? {
        Response::SessionResized(size) => size,
        // The agent was never started, for example because setup failed.
        last @ Response::SessionEnded => return Ok(Left::Ended(Box::new(last))),
        other => return Err(unexpected(other)),
    };
    let mut display = Display::open(size, below)?;
    let writer = Arc::new(writer);
    let detached = Arc::new(AtomicBool::new(false));
    follow_signals(&writer, below, &detached)?;
    follow_keys(&writer, &detached);
    let mut drawn = Instant::now();
    loop {
        match session.next() {
            Ok(Response::SessionResized(TerminalSize { rows, cols })) => {
                display.view.parser.screen_mut().set_size(rows, cols);
            }
            Ok(Response::SessionCaughtUp) => {}
            Ok(Response::SessionOutput(output)) => display.view.parser.process(&output.bytes),
            Ok(last @ (Response::SessionEnded | Response::AccountAdded(_))) => {
                if stays {
                    display.leaves = text_of(display.view.parser.screen());
                }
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
                    display.leaves = text_of(display.view.parser.screen());
                }
                return Err(unexpected(other));
            }
            Err(_) if detached.load(Ordering::SeqCst) => return Ok(Left::Detached),
            Err(error) => return Err(anyhow::Error::from(error).context("lost the daemon")),
        }
        if is_to_draw(session.has_more(), drawn.elapsed()) {
            display.draw().context("could not draw the session")?;
            drawn = Instant::now();
        }
    }
}

/// Drawing what the next output changes again would only take time, but the screen does not stand
/// still while an agent prints without a pause.
fn is_to_draw(has_more: bool, since_drawn: Duration) -> bool {
    !has_more || since_drawn >= REDRAW
}

/// Leaves the session when the process is asked to end, so that the terminal is given back.
fn follow_signals(
    writer: &Arc<SessionWriter>,
    below: Below,
    detached: &Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let mut signals =
        Signals::new([SIGWINCH, SIGTERM, SIGHUP]).context("could not listen for signals")?;
    // The window may have changed before the signals were listened for.
    let _ = writer.resize(below.room());
    let (writer, detached) = (Arc::clone(writer), Arc::clone(detached));
    thread::spawn(move || {
        for signal in signals.forever() {
            if signal == SIGWINCH {
                // It fails if the session has ended, which the main thread notices.
                let _ = writer.resize(below.room());
            } else {
                detach(&writer, &detached);
            }
        }
    });
    Ok(())
}

fn follow_keys(writer: &Arc<SessionWriter>, detached: &Arc<AtomicBool>) {
    let (writer, detached) = (Arc::clone(writer), Arc::clone(detached));
    thread::spawn(move || {
        let mut keys = Keys::default();
        let mut buffer = [0; 4096];
        loop {
            let typed = match terminal::read(&mut io::stdin(), &mut buffer) {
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

#[derive(Default)]
struct Keys {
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

/// The usual size if the terminal does not tell.
pub fn window_size() -> TerminalSize {
    let (rows, cols) = tcgetwinsize(io::stdout()).map_or((0, 0), |size| (size.ws_row, size.ws_col));
    TerminalSize {
        rows: NonZeroU16::new(rows).unwrap_or(TerminalSize::DEFAULT.rows),
        cols: NonZeroU16::new(cols).unwrap_or(TerminalSize::DEFAULT.cols),
    }
}

fn blank(rows: NonZeroU16, cols: NonZeroU16) -> Parser {
    Parser::new(rows, cols, 0)
}

/// What the window shows of the terminal of the agent.
struct View {
    parser: Parser,
    below: Below,
    /// What was drawn last, and how large the window was then.
    shown: Option<(Screen, TerminalSize)>,
}

impl View {
    fn new(size: TerminalSize, below: Below) -> Self {
        Self {
            parser: blank(size.rows, size.cols),
            below,
            shown: None,
        }
    }

    /// What brings a `window` up to date that shows what was drawn last. If another client made
    /// the terminal of the agent larger than the window, the rest is cut off.
    fn changes(&mut self, window: TerminalSize) -> String {
        let mut screen = self.parser.screen().clone();
        let (rows, cols) = screen.size();
        let room = self.below.room_in(window);
        let (rows, cols) = (rows.min(room.rows), cols.min(room.cols));
        screen.set_size(rows, cols);

        let mut out = String::from("\x1b[?25l");
        let blank = blank(rows, cols).screen().clone();
        let (contents, modes) = match self.shown.take() {
            Some((shown, was)) if shown.size() == (rows, cols) && was == window => {
                (shown.clone(), shown)
            }
            before => {
                out += "\x1b[m\x1b[2J";
                out += &self.below.draw(window);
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
        out
    }
}

/// In raw mode and on the alternate screen. Both are undone when the value is dropped.
struct Display {
    view: View,
    settings: Termios,
    /// What is written to the user's own screen at the end, for a terminal in raw mode.
    leaves: String,
}

impl Display {
    fn open(size: TerminalSize, below: Below) -> anyhow::Result<Self> {
        let settings =
            tcgetattr(io::stdin()).context("could not read the settings of the terminal")?;
        let mut raw = settings.clone();
        raw.make_raw();
        // Made first, so that it undoes what the next steps did if one fails.
        let display = Self {
            view: View::new(size, below),
            settings,
            leaves: String::new(),
        };
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)
            .context("could not change the settings of the terminal")?;
        write("\x1b[?1049h").context("could not draw the session")?;
        Ok(display)
    }

    fn draw(&mut self) -> io::Result<()> {
        write(&self.view.changes(window_size()))
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let mut out = String::new();
        if let Some((shown, _)) = &self.view.shown {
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

/// Without the empty rows below it, for a terminal in raw mode.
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
mod tests;
