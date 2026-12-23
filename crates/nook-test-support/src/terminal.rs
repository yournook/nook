use std::ffi::OsStr;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use pty_process::Size;
use pty_process::blocking::{Pty, open};
use rustix::fs::OFlags;
use rustix::pty::ptsname;
use vt100::{Callbacks, MouseProtocolMode, Parser, Screen};

use crate::wait_until;

/// How a [`Terminal`] is set up.
#[derive(Debug, Clone)]
pub struct TerminalOptions {
    /// The number of rows.
    pub rows: u16,
    /// The number of columns.
    pub cols: u16,
    /// The background color, as red, green and blue, that the terminal tells
    /// when a program asks for it. `None` makes the terminal ignore the
    /// question, as one that does not know it does.
    pub background: Option<[u8; 3]>,
    /// Whether the terminal says that it has the kitty keyboard protocol. What
    /// is sent to the program is up to the test.
    pub exact_keys: bool,
    /// Whether the terminal tells its device attributes when a program asks for
    /// them. A program that waits for them waits in vain if not.
    pub attributes: bool,
    /// Variables to set in the environment of the program, after `TERM` is
    /// set and `NO_COLOR`, `TMUX`, and `COLORTERM` are removed.
    pub env: Vec<(String, String)>,
}

impl Default for TerminalOptions {
    /// 24 rows and 80 columns, a dark background, and no kitty keyboard
    /// protocol.
    fn default() -> Self {
        Self {
            rows: 24,
            cols: 80,
            background: Some([0, 0, 0]),
            exact_keys: false,
            attributes: true,
            env: Vec::new(),
        }
    }
}

impl TerminalOptions {
    /// The size of the terminal.
    #[must_use]
    pub fn size(mut self, rows: u16, cols: u16) -> Self {
        self.rows = rows;
        self.cols = cols;
        self
    }

    /// The background color that the terminal tells; see
    /// [`TerminalOptions::background`].
    #[must_use]
    pub fn background(mut self, background: Option<[u8; 3]>) -> Self {
        self.background = background;
        self
    }

    /// Whether the terminal has the kitty keyboard protocol; see
    /// [`TerminalOptions::exact_keys`].
    #[must_use]
    pub fn exact_keys(mut self, exact_keys: bool) -> Self {
        self.exact_keys = exact_keys;
        self
    }

    /// Sets a variable in the environment of the program.
    #[must_use]
    pub fn env(mut self, name: &str, value: &str) -> Self {
        self.env.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// The modes of a terminal that decide how it treats a program, which a
/// program that uses the whole screen must undo before it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is one mode, and a test compares them all"
)]
pub struct Modes {
    /// Whether the alternate screen is shown.
    pub alternate_screen: bool,
    /// Whether the terminal reports the mouse.
    pub mouse: bool,
    /// Whether pasted text comes between markers.
    pub bracketed_paste: bool,
    /// Whether the cursor is hidden.
    pub cursor_hidden: bool,
    /// Whether keys are reported by the kitty keyboard protocol.
    pub exact_keys: bool,
}

impl Modes {
    /// The modes of a terminal that no program has changed.
    pub const PLAIN: Self = Self {
        alternate_screen: false,
        mouse: false,
        bracketed_paste: false,
        cursor_hidden: false,
        exact_keys: false,
    };
}

/// A program that runs on a pseudo-terminal of a given size.
///
/// A thread reads everything that the program prints into a screen, and
/// answers what a program asks a terminal as a real one does: the background
/// color and the device attributes. The program is killed when the value is
/// dropped.
pub struct Terminal {
    pty: Arc<Pty>,
    child: Child,
    /// The end of the terminal that the program has, until the program has ended. If
    /// the program were the last to close it, macOS would throw away what is not read
    /// within less than a second, and on a busy machine the reader can be later. As
    /// it is, the program ends only once everything is read.
    kept_open: Option<File>,
    screen: Arc<Mutex<Parser<Replies>>>,
    output: Arc<Mutex<Vec<u8>>>,
    /// Set when the reader has read everything that the program printed.
    read_all: Arc<AtomicBool>,
    /// Why the reader stopped, once it has: a test that waits in vain says it.
    stopped: Arc<Mutex<Option<String>>>,
}

/// Answers the questions of the program on the terminal it prints to.
struct Replies {
    pty: Arc<Pty>,
    background: Option<[u8; 3]>,
    has_exact_keys: bool,
    has_attributes: bool,
    /// How many settings of the keyboard the program has put on the stack of
    /// the terminal.
    keyboard_settings: usize,
}

impl Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        final_byte: char,
    ) {
        let asks_for_attributes = final_byte == 'c'
            && first.is_none()
            && second.is_none()
            && matches!(params, [] | [[] | [0]]);
        if asks_for_attributes && self.has_attributes {
            self.reply(b"\x1b[?62;22c");
        }
        if final_byte == 'u' && self.has_exact_keys {
            match first {
                Some(b'?') => self.reply(b"\x1b[?0u"),
                Some(b'>') => self.keyboard_settings += 1,
                Some(b'<') => {
                    self.keyboard_settings = self.keyboard_settings.saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    fn unhandled_osc(&mut self, _: &mut Screen, params: &[&[u8]]) {
        let (&[number @ (b"10" | b"11"), b"?"], Some(background)) = (params, self.background)
        else {
            return;
        };
        // The text has the opposite color of the background.
        let [red, green, blue] = if number == b"11" {
            background
        } else {
            background.map(|channel| 255 - channel)
        };
        // Each channel is 16 bits wide, as xterm gives them.
        let reply = format!(
            "\x1b]{};rgb:{red:02x}{red:02x}/{green:02x}{green:02x}/{blue:02x}{blue:02x}\x1b\\",
            String::from_utf8_lossy(number)
        );
        self.reply(reply.as_bytes());
    }
}

impl Replies {
    fn reply(&self, bytes: &[u8]) {
        // A program that has ended no longer listens.
        let _ = (&*self.pty).write_all(bytes);
    }
}

impl Terminal {
    /// Runs `command` on a new terminal with `TERM=xterm-256color` and
    /// without `NO_COLOR`, `TMUX`, and `COLORTERM`.
    ///
    /// # Panics
    ///
    /// Panics if the terminal cannot be made or the program cannot start.
    #[must_use]
    pub fn spawn(mut command: Command, options: &TerminalOptions) -> Self {
        command
            .env("TERM", "xterm-256color")
            .env_remove("NO_COLOR")
            .env_remove("TMUX")
            .env_remove("COLORTERM");
        for (name, value) in &options.env {
            command.env(name, value);
        }
        let (pty, pts) = open().expect("a terminal should open");
        pty.resize(Size::new(options.rows, options.cols))
            .expect("the terminal should be resized");
        let kept_open = open_end_of_program(&pty);
        let child = pty_process::blocking::Command::from(command)
            .spawn(pts)
            .expect("the program should start on the terminal");
        let pty = Arc::new(pty);
        let size = |length| std::num::NonZeroU16::new(length).expect("a size is not 0");
        let replies = Replies {
            pty: Arc::clone(&pty),
            background: options.background,
            has_exact_keys: options.exact_keys,
            has_attributes: options.attributes,
            keyboard_settings: 0,
        };
        let screen = Arc::new(Mutex::new(Parser::new_with_callbacks(
            size(options.rows),
            size(options.cols),
            0,
            replies,
        )));
        let output = Arc::new(Mutex::new(Vec::new()));
        let reader = Arc::clone(&pty);
        let target = Arc::clone(&screen);
        let recording = Arc::clone(&output);
        let read_all = Arc::new(AtomicBool::new(false));
        let finished = Arc::clone(&read_all);
        let stopped = Arc::new(Mutex::new(None));
        let why = Arc::clone(&stopped);
        thread::spawn(move || {
            let mut chunk = [0; 4096];
            // The read fails when the program and everything it started have
            // closed the terminal.
            let end = loop {
                let read = match (&*reader).read(&mut chunk) {
                    Ok(0) => break "the end of the file".to_owned(),
                    Ok(read) => read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => break error.to_string(),
                };
                recording
                    .lock()
                    .expect("the output is not poisoned")
                    .extend_from_slice(&chunk[..read]);
                // A test that panics while it looks at the screen poisons it. The
                // reader goes on, because a program cannot end on macOS while
                // nobody reads its output, and the drop waits for its end.
                target
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .process(&chunk[..read]);
            };
            *why.lock().expect("the reason is not poisoned") = Some(end);
            finished.store(true, Ordering::SeqCst);
        });
        Self {
            pty,
            child,
            kept_open: Some(kept_open),
            screen,
            output,
            read_all,
            stopped,
        }
    }

    /// The process ID of the program.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Sends bytes to the program, as typed keys would be.
    ///
    /// # Panics
    ///
    /// Panics if the terminal cannot be written to.
    pub fn send(&self, bytes: &[u8]) {
        (&*self.pty)
            .write_all(bytes)
            .expect("the bytes should reach the program");
    }

    /// Changes the size of the terminal, as a user who drags the corner of the
    /// window does.
    ///
    /// # Panics
    ///
    /// Panics if the terminal cannot be resized.
    pub fn resize(&self, rows: u16, cols: u16) {
        let size = |length| std::num::NonZeroU16::new(length).expect("a size is not 0");
        self.screen
            .lock()
            .expect("the screen is not poisoned")
            .screen_mut()
            .set_size(size(rows), size(cols));
        self.pty
            .resize(Size::new(rows, cols))
            .expect("the terminal should be resized");
    }

    fn parser(&self) -> MutexGuard<'_, Parser<Replies>> {
        self.screen.lock().expect("the screen is not poisoned")
    }

    /// Reads the screen that the program shows now.
    pub fn with_screen<T>(&self, read: impl FnOnce(&Screen) -> T) -> T {
        read(self.parser().screen())
    }

    /// The text of the screen, one line per row without the spaces at its end.
    /// After the program has left the alternate screen, it is the screen
    /// before it.
    #[must_use]
    pub fn screen_text(&self) -> String {
        self.with_screen(|screen| {
            screen
                .rows(0, screen.size().1.get())
                .map(|row| row.trim_end().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
                .trim_end()
                .to_owned()
        })
    }

    /// Everything that the program printed so far, as it was printed.
    ///
    /// # Panics
    ///
    /// Panics if the thread that reads the terminal has panicked.
    #[must_use]
    pub fn output(&self) -> Vec<u8> {
        self.output
            .lock()
            .expect("the output is not poisoned")
            .clone()
    }

    /// The modes of the terminal now.
    #[must_use]
    pub fn modes(&self) -> Modes {
        let parser = self.parser();
        let screen = parser.screen();
        Modes {
            alternate_screen: screen.alternate_screen(),
            mouse: screen.mouse_protocol_mode() != MouseProtocolMode::None,
            bracketed_paste: screen.bracketed_paste(),
            cursor_hidden: screen.hide_cursor(),
            exact_keys: parser.callbacks().keyboard_settings > 0,
        }
    }

    /// Waits until `condition` holds for the screen, and returns what it
    /// returned.
    ///
    /// # Panics
    ///
    /// Panics if it has not held after `timeout`. The message shows the
    /// screen.
    #[track_caller]
    pub fn wait_for<T>(
        &self,
        timeout: Duration,
        mut condition: impl FnMut(&Screen) -> Option<T>,
    ) -> T {
        wait_until(timeout, || {
            self.with_screen(&mut condition)
                .ok_or_else(|| format!("{}\n({})", self.screen_text(), self.reading()))
        })
    }

    /// How much the reader has read, and why it stopped if it has.
    fn reading(&self) -> String {
        let bytes = self
            .output
            .lock()
            .expect("the output is not poisoned")
            .len();
        let stopped = self.stopped.lock().expect("the reason is not poisoned");
        match &*stopped {
            Some(why) => format!("{bytes} bytes read, then the reading stopped: {why}"),
            None => format!("{bytes} bytes read, and it reads on"),
        }
    }

    /// Waits until the screen shows `text`.
    ///
    /// # Panics
    ///
    /// Panics if it does not within `timeout`.
    #[track_caller]
    pub fn wait_for_text(&self, timeout: Duration, text: &str) {
        self.wait_for(timeout, |screen| {
            screen.contents().contains(text).then_some(())
        });
    }

    /// Presses `esc`, and waits until it has taken `text` from the screen.
    ///
    /// If another key is sent too early, the program can read it together with
    /// the `esc`, as that key with `alt`.
    ///
    /// # Panics
    ///
    /// Panics if the screen does not show `text` before, or still shows it
    /// after `timeout`.
    #[track_caller]
    pub fn esc_until_gone(&self, timeout: Duration, text: &str) {
        let shown = self.screen_text();
        assert!(shown.contains(text), "{text:?} is not on:\n{shown}");
        self.send(b"\x1b");
        self.wait_for(timeout, |screen| {
            (!screen.contents().contains(text)).then_some(())
        });
    }

    /// Waits until the program has ended and what it printed is on the
    /// screen, and returns how it ended.
    ///
    /// # Panics
    ///
    /// Panics if it has not ended after `timeout`.
    #[track_caller]
    pub fn wait_for_exit(&mut self, timeout: Duration) -> ExitStatus {
        let status = wait_until(timeout, || {
            match self
                .child
                .try_wait()
                .expect("the program can be waited for")
            {
                Some(status) => Ok(status),
                None => Err(self.screen_text()),
            }
        });
        // Without this, the reader does not get to the end of the output on Linux.
        self.kept_open = None;
        // Something that the program started can keep the terminal open, and
        // then its last output may be on the way. It does not hold this up.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.read_all.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        status
    }
}

/// Opens the end of `pty` that the program gets a second time.
fn open_end_of_program(pty: &Pty) -> File {
    let name = ptsname(pty, Vec::new()).expect("the terminal should have a name");
    File::options()
        .read(true)
        .write(true)
        // It must not become the terminal that controls the test.
        .custom_flags(OFlags::NOCTTY.bits().cast_signed())
        .open(OsStr::from_bytes(name.as_bytes()))
        .expect("the terminal should open")
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The program may have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Saves the settings of the terminal before and after a program runs, so that
/// a test can tell whether the program put them back.
///
/// The settings are what `stty -g` prints. A program that leaves the terminal
/// in raw mode shows in the difference.
#[derive(Debug)]
pub struct SettingsRecord {
    dir: PathBuf,
}

impl SettingsRecord {
    /// Records into the files `before`, `after` and `status` of `dir`.
    #[must_use]
    ///
    /// # Panics
    ///
    /// Panics if the directory cannot be created.
    pub fn new(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).expect("the directory should be created");
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// A command that runs `command` between two reads of the settings. It
    /// has the working directory and the variables of `command`. Run it on a
    /// [`Terminal`]; the program in it is a child of the wrapper, whose
    /// process ID is [`Terminal::pid`].
    #[must_use]
    pub fn wrap(&self, command: &Command) -> Command {
        let script = "dir=$1; shift; stty -g > \"$dir/before\"; \"$@\"; status=$?; \
                      stty -g > \"$dir/after\"; echo \"$status\" > \"$dir/status\"";
        let mut wrapper = Command::new("sh");
        wrapper
            .args(["-c", script, "sh"])
            .arg(&self.dir)
            .arg(command.get_program())
            .args(command.get_args());
        if let Some(dir) = command.get_current_dir() {
            wrapper.current_dir(dir);
        }
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => wrapper.env(name, value),
                None => wrapper.env_remove(name),
            };
        }
        wrapper
    }

    /// The settings before the program ran, without the flag that the kernel
    /// sets on its own when a program leaves raw mode (`PENDIN`).
    ///
    /// # Panics
    ///
    /// Panics if they were not saved.
    #[must_use]
    pub fn before(&self) -> String {
        without_pending_input(&self.read("before"))
    }

    /// The settings after the program ended, without `PENDIN`. Wait for the
    /// wrapper to end first.
    ///
    /// # Panics
    ///
    /// Panics if they were not saved.
    #[must_use]
    pub fn after(&self) -> String {
        without_pending_input(&self.read("after"))
    }

    /// The exit code of the program.
    ///
    /// # Panics
    ///
    /// Panics if the program has not ended.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        self.read("status").parse().expect("the status is a number")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name))
            .unwrap_or_else(|error| panic!("{name} was not saved: {error}"))
            .trim()
            .to_owned()
    }
}

/// `settings` with the `PENDIN` flag of the local modes cleared. The kernel
/// sets it when a program turns canonical mode back on, so that the input that
/// is waiting is read again, and it is not a setting that the program chose.
fn without_pending_input(settings: &str) -> String {
    const PENDIN: u64 = 0x2000_0000;
    const LINUX_PENDIN: u64 = 0x4000;
    // The format of macOS: `gfmt1:cflag=4b00:iflag=2b02:lflag=200005cb:...`
    if let Some(rest) = settings.strip_prefix("gfmt1:") {
        let fields: Vec<String> = rest
            .split(':')
            .map(|field| match field.strip_prefix("lflag=") {
                Some(value) => match u64::from_str_radix(value, 16) {
                    Ok(flags) => format!("lflag={:x}", flags & !PENDIN),
                    Err(_) => field.to_owned(),
                },
                None => field.to_owned(),
            })
            .collect();
        return format!("gfmt1:{}", fields.join(":"));
    }
    // The format of Linux: `iflag:oflag:cflag:lflag:line:cc...`, in hexadecimal.
    let mut fields: Vec<String> = settings.split(':').map(str::to_owned).collect();
    if let Some(lflag) = fields.get_mut(3)
        && let Ok(flags) = u64::from_str_radix(lflag, 16)
    {
        *lflag = format!("{:x}", flags & !LINUX_PENDIN);
    }
    fields.join(":")
}
