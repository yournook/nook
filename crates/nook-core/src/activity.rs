//! What the agent or the gate of a task that runs is doing now, as far as its output and
//! the operations of the agent tell.
//!
//! These are facts of the running daemon. They change all the time, so they are no
//! events, and nothing of them is written to the event store. A client gets them with
//! the tasks, and a subscription looks for what is new every [`INTERVAL`].
//!
//! The output of an interactive agent goes through the daemon, see
//! [`crate::terminal`]. Everything else writes to its log files on its own, and the
//! time of the last change of a file is when it last printed something. Some agents print
//! only at their end, so the time of the last operation that Nook heard of is kept too, see
//! [`crate::operation`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::task_log::{self, LogFiles, Step};
use crate::turn::Waiting;

/// How often a subscription looks for what is new.
pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

/// How long there is no sign before a task says so. A build or an answer often takes some
/// seconds without a line.
const QUIET_AFTER: Duration = Duration::from_mins(1);

/// What a user types to leave an agent, which is no message to it.
const FAREWELLS: [&[u8]; 4] = [b"/exit", b"/quit", b"exit", b"quit"];

const ENTER: u8 = b'\r';
const ESCAPE: u8 = 0x1b;

/// What the agent or the gate that runs is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// When it last printed something, in milliseconds since the epoch, or `None` if it
    /// has printed nothing yet.
    #[serde(rename = "last_output_ms", with = "unix_millis::optional")]
    pub last_output: Option<SystemTime>,
    /// When Nook last heard that an operation of the agent starts or has ended, in
    /// milliseconds since the epoch. It is `None` for an agent that has told of none, for a
    /// gate, and in a conversation, where the screen tells what the agent does.
    #[serde(rename = "last_operation_ms", with = "unix_millis::optional")]
    pub last_operation: Option<SystemTime>,
    /// Whether it is an agent that waits for the user: for the next message, an answer,
    /// or a permission. It is false if that cannot be known.
    pub waits_for_user: bool,
}

impl Activity {
    /// How long ago the last sign was, which is output or an operation, once that is long
    /// enough to say so. An agent that has given no sign at all may print only at its end,
    /// as some do, so its silence says nothing.
    #[must_use]
    pub fn quiet_for(&self, now: SystemTime) -> Option<Duration> {
        let last_sign = self.last_output.max(self.last_operation)?;
        let quiet = now.duration_since(last_sign).ok()?;
        (quiet >= QUIET_AFTER).then_some(quiet)
    }

    /// That of the step that writes to the last log in `logs`, the directory of one run,
    /// if that is the agent or a gate. `last_operation` is that of the agent.
    fn of_logs(logs: &Path, last_operation: Option<SystemTime>) -> Option<Self> {
        let LogFiles {
            step,
            stdout,
            stderr,
        } = task_log::existing(logs).pop()?;
        let printed = |path: &Path| {
            let metadata = path.metadata().ok().filter(|file| file.len() > 0)?;
            metadata.modified().ok()
        };
        (!matches!(step, Step::Setup | Step::Teardown)).then(|| Self {
            last_output: printed(&stdout).max(printed(&stderr)),
            last_operation: last_operation.filter(|_| step == Step::Agent),
            waits_for_user: false,
        })
    }
}

/// Where to look for what a task that is running does. Clones share it, so the run says
/// what there is to look at, and the scheduler looks.
#[derive(Debug, Clone, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Debug, Default)]
struct Watched {
    /// The log directory of the run.
    logs: Option<PathBuf>,
    /// The session of the interactive agent, while it runs.
    session: Option<Session>,
    /// When the agent last told of an operation.
    last_operation: Option<SystemTime>,
    /// Whether the agent waits for Nook, so that it can give no sign.
    waits_for_nook: bool,
}

impl Watch {
    /// Looks at the logs in `logs`, the directory of the run, from now on.
    pub(crate) fn follow(&self, logs: PathBuf) {
        self.watched().logs = Some(logs);
    }

    /// Looks at the session of an interactive agent that is about to start. `has_work` is
    /// whether it has a prompt.
    pub(crate) fn begin_session(&self, has_work: bool) {
        self.watched().session = Some(Session::new(SystemTime::now(), has_work));
    }

    /// Looks at the logs again. Returns whether the user has sent the agent a message.
    pub(crate) fn end_session(&self) -> bool {
        let session = self.watched().session.take();
        session.is_some_and(|session| session.was_told())
    }

    /// Takes in what happened in the session, if there is one.
    pub(crate) fn in_session(&self, happened: impl FnOnce(&mut Session, SystemTime)) {
        if let Some(session) = &mut self.watched().session {
            happened(session, SystemTime::now());
        }
    }

    /// Keeps that the agent told of the start or the end of an operation `at` this time. Another
    /// one that it told of later can come first, because Nook answers several at once.
    pub(crate) fn heard_operation(&self, at: SystemTime) {
        let mut watched = self.watched();
        watched.last_operation = watched.last_operation.max(Some(at));
    }

    /// Keeps whether the agent `waits` for Nook from now on. It is not quiet while it does.
    pub(crate) fn wait_for_nook(&self, waits: bool) {
        let mut watched = self.watched();
        watched.waits_for_nook = waits;
        watched.last_operation = Some(SystemTime::now());
    }

    /// What the agent or the gate does now, or `None` if none has started. Reads the logs.
    pub(crate) fn activity(&self) -> Option<Activity> {
        let (logs, last_operation) = {
            let watched = self.watched();
            if let Some(session) = &watched.session {
                return Some(session.activity(SystemTime::now()));
            }
            let now = watched.waits_for_nook.then(SystemTime::now);
            (watched.logs.clone(), now.or(watched.last_operation))
        };
        Activity::of_logs(&logs?, last_operation)
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What happened in the session of an interactive agent.
#[derive(Debug)]
pub(crate) struct Session {
    waiting: Waiting,
    last_output: Option<SystemTime>,
    typed: Typed,
}

impl Session {
    /// For an agent that starts at `now`. `has_work` is whether it has a prompt.
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            waiting: Waiting::new(now, has_work),
            last_output: None,
            typed: Typed::default(),
        }
    }

    pub(crate) fn activity(&self, now: SystemTime) -> Activity {
        Activity {
            last_output: self.last_output,
            last_operation: None,
            waits_for_user: self.waiting.waits(now),
        }
    }

    /// Whether the user has sent the agent a message.
    pub(crate) fn was_told(&self) -> bool {
        self.typed.has_message
    }

    pub(crate) fn printed(&mut self, now: SystemTime) {
        self.last_output = Some(now);
        self.waiting.printed(now);
    }

    pub(crate) fn resized(&mut self, now: SystemTime) {
        self.waiting.stirred(now);
    }

    /// Takes in `bytes` that a client sent for the agent.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) {
        let is_message = self.typed.take(bytes);
        // An escape sequence can have the byte of Enter in it, but does not send.
        if bytes.contains(&ENTER) && !bytes.starts_with(&[ESCAPE]) {
            self.waiting.told(now, is_message);
        } else {
            self.waiting.stirred(now);
        }
    }
}

/// What the user typed, to tell a message from what only answers a dialog or leaves.
/// Whatever is not clear counts as a message.
#[derive(Debug, Default)]
struct Typed {
    /// What was typed since the last Enter.
    line: Vec<u8>,
    has_message: bool,
}

impl Typed {
    /// Takes in `bytes`, and returns whether they sent a message.
    fn take(&mut self, bytes: &[u8]) -> bool {
        let is_message = if is_from_terminal(bytes) {
            // Something typed may have come with it.
            bytes.contains(&ENTER)
        } else if bytes.starts_with(&[ESCAPE]) {
            self.line.extend_from_slice(bytes);
            false
        } else {
            let mut is_message = false;
            for &byte in bytes {
                is_message |= self.press(byte);
            }
            is_message
        };
        self.has_message |= is_message;
        is_message
    }

    /// Takes in one key, and returns whether it sent a message.
    fn press(&mut self, byte: u8) -> bool {
        const CTRL_C: u8 = 0x03;
        const CTRL_U: u8 = 0x15;
        const BACKSPACE: u8 = 0x7f;
        match byte {
            ENTER => {
                let line = std::mem::take(&mut self.line);
                let line = line.trim_ascii();
                return !line.is_empty() && !FAREWELLS.contains(&line);
            }
            CTRL_C | CTRL_U => self.line.clear(),
            BACKSPACE => drop(self.line.pop()),
            _ => self.line.push(byte),
        }
        false
    }
}

/// Whether a terminal sends `bytes` on its own: that it has the focus, what the mouse
/// does, and answers to questions of the agent.
fn is_from_terminal(bytes: &[u8]) -> bool {
    let known: [&[u8]; 7] = [
        b"\x1b[I", b"\x1b[O", b"\x1b[<", b"\x1b[?", b"\x1b[>", b"\x1b]", b"\x1bP",
    ];
    let is_answer = bytes.starts_with(b"\x1b[") && matches!(bytes.last(), Some(b'R' | b'n'));
    is_answer || known.iter().any(|start| bytes.starts_with(start))
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use nook_test_support::TempHome;

    use super::{Activity, Session, Watch};
    use crate::task_log::run_dir;

    fn at(millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
    }

    #[test]
    fn it_is_quiet_one_minute_after_its_last_sign_and_never_if_it_has_given_none() {
        let activity = |last_output, last_operation| Activity {
            last_output,
            last_operation,
            waits_for_user: false,
        };
        let (long_ago, last) = (Some(at(0)), Some(at(60_000)));
        for activity in [
            activity(last, None),
            activity(None, last),
            activity(long_ago, last),
            activity(last, long_ago),
        ] {
            assert_eq!(activity.quiet_for(at(59_999)), None);
            assert_eq!(activity.quiet_for(at(119_999)), None);
            let quiet = Some(Duration::from_secs(60));
            assert_eq!(activity.quiet_for(at(120_000)), quiet);
        }
        assert_eq!(activity(None, None).quiet_for(at(600_000)), None);
    }

    #[test]
    fn a_step_last_printed_when_one_of_its_logs_changed() {
        let home = TempHome::new();
        let logs = run_dir(home.path(), 2);
        assert_eq!(Activity::of_logs(&logs, None), None);
        fs::create_dir(&logs).unwrap();
        let write = |name: &str, text: &str, time: u64| {
            let path = logs.join(name);
            fs::write(&path, text).unwrap();
            let file = File::options().append(true).open(path).unwrap();
            file.set_modified(at(time)).unwrap();
        };
        let printed = || Activity::of_logs(&logs, None).map(|activity| activity.last_output);

        write("setup.stdout", "installs", 1);
        write("setup.stderr", "", 1);
        assert_eq!(printed(), None, "nothing is said about the setup");
        write("agent.stdout", "", 2);
        write("agent.stderr", "", 2);
        assert_eq!(printed(), Some(None));
        write("agent.stdout", "works", 3);
        assert_eq!(printed(), Some(Some(at(3))));
        write("agent.stderr", "warns", 4);
        assert_eq!(printed(), Some(Some(at(4))));
        write("agent.stdout", "works on", 5);
        assert_eq!(printed(), Some(Some(at(5))));
        write("check-1.stdout", "", 6);
        write("check-1.stderr", "", 6);
        assert_eq!(printed(), Some(None), "the gate has printed nothing");
        write("teardown.stdout", "drops", 7);
        write("teardown.stderr", "", 7);
        assert_eq!(printed(), None, "the task has ended");
    }

    #[test]
    fn a_session_tells_when_the_agent_printed_and_that_it_waits() {
        let mut session = Session::new(at(0), false);
        let nothing = Activity {
            last_output: None,
            last_operation: None,
            waits_for_user: false,
        };
        assert_eq!(session.activity(at(0)), nothing);
        session.printed(at(100));
        let drawn = |waits_for_user| Activity {
            last_output: Some(at(100)),
            last_operation: None,
            waits_for_user,
        };
        assert_eq!(session.activity(at(9_999)), drawn(false));
        assert_eq!(session.activity(at(10_000)), drawn(true));

        // Another size and a key are no answer.
        session.resized(at(20_000));
        for now in (20_100..20_500).step_by(100) {
            session.printed(at(now));
        }
        session.typed(b"y", at(21_000));
        session.printed(at(21_100));
        session.typed(b"\x1b\r", at(22_000));
        assert!(session.activity(at(22_000)).waits_for_user);
        session.typed(b"\r", at(23_000));
        assert!(!session.activity(at(23_000)).waits_for_user);
        // It has work now, and nothing tells how it looks while it works.
        assert!(!session.activity(at(90_000)).waits_for_user);
    }

    #[test]
    fn what_an_agent_draws_for_another_size_is_no_work() {
        for (is_resized, waits) in [(true, true), (false, false)] {
            let mut session = Session::new(at(0), false);
            if is_resized {
                session.resized(at(20_000));
            }
            // For 2.1 seconds, of which 1.7 are longer after the size than an answer to it.
            for now in (20_100..=22_200).step_by(100) {
                session.printed(at(now));
            }
            let waits_now = session.activity(at(22_200)).waits_for_user;
            assert_eq!(waits_now, waits, "{is_resized}");
        }
    }

    #[test]
    fn an_answer_to_a_dialog_gives_no_work() {
        let mut session = Session::new(at(0), false);
        session.typed(b"\r", at(1_000));
        assert!(session.activity(at(11_000)).waits_for_user);
        assert!(!session.was_told());

        session.typed(b"go\r", at(12_000));
        session.typed(b"\r", at(13_000));
        assert!(session.was_told());
        assert!(!session.activity(at(90_000)).waits_for_user);
    }

    #[test]
    fn a_watch_looks_at_the_session_while_there_is_one_and_at_the_logs_otherwise() {
        let home = TempHome::new();
        let logs = run_dir(home.path(), 1);
        fs::create_dir_all(&logs).unwrap();
        let watch = Watch::default();
        assert_eq!(watch.activity(), None);
        watch.in_session(|_, _| panic!("there is no session"));
        assert!(!watch.end_session());
        watch.follow(logs.clone());
        assert_eq!(watch.activity(), None);
        fs::write(logs.join("agent.stdout"), "works").unwrap();
        fs::write(logs.join("agent.stderr"), "").unwrap();
        let of_logs = watch.activity().unwrap();
        assert!(of_logs.last_output.is_some());

        for (has_work, is_told) in [(true, false), (false, true)] {
            watch.begin_session(has_work);
            let nothing = watch.activity().unwrap();
            assert_eq!(nothing.last_output, None);
            // A clone looks at the same session.
            watch.clone().in_session(|session, _| {
                let long_ago = at(0);
                session.printed(long_ago);
                if is_told {
                    session.typed(b"go\r", long_ago);
                }
            });
            assert_eq!(watch.activity().unwrap().last_output, Some(at(0)));
            assert_eq!(watch.end_session(), is_told);
            assert_eq!(watch.activity(), Some(of_logs));
        }
    }

    #[test]
    fn a_watch_tells_of_the_last_operation_only_while_an_agent_works_on_its_own() {
        let home = TempHome::new();
        let logs = run_dir(home.path(), 1);
        fs::create_dir_all(&logs).unwrap();
        let watch = Watch::default();
        watch.follow(logs.clone());
        fs::write(logs.join("agent.stdout"), "").unwrap();
        fs::write(logs.join("agent.stderr"), "").unwrap();
        let last_operation = || watch.activity().unwrap().last_operation;
        assert_eq!(last_operation(), None);
        for time in [1, 2] {
            watch.clone().heard_operation(at(time));
            assert_eq!(last_operation(), Some(at(time)));
        }
        watch.heard_operation(at(1));
        assert_eq!(last_operation(), Some(at(2)), "it was told of late");

        watch.begin_session(true);
        watch.heard_operation(at(3));
        assert_eq!(last_operation(), None, "the screen tells in a conversation");
        watch.end_session();
        assert_eq!(last_operation(), Some(at(3)));

        watch.wait_for_nook(true);
        let asked = SystemTime::now();
        assert!(last_operation() >= Some(asked), "it waits all the time");
        watch.wait_for_nook(false);
        let over = SystemTime::now();
        assert!(last_operation() >= Some(asked) && last_operation() <= Some(over));
        fs::write(logs.join("check-1.stdout"), "").unwrap();
        assert_eq!(last_operation(), None, "a gate has no operations");
    }

    /// Whether what a client sent, in these parts, has a message in it.
    fn has_message(parts: &[&str]) -> bool {
        let mut session = Session::new(at(0), false);
        for part in parts {
            session.typed(part.as_bytes(), at(0));
        }
        session.was_told()
    }

    #[test]
    fn a_line_with_text_is_a_message_once_it_is_sent() {
        let sent: [&[&str]; 9] = [
            &["fix it\r"],
            &["g", "o", "\r"],
            &["\x1b[200~a\rb\x1b[201~", "\r"],
            // It can choose an entry or bring back an earlier line.
            &["\x1b[A", "\r"],
            &["exit 3\r"],
            &["more\rexit\r"],
            // The terminal answers in the middle of a line.
            &["go", "\x1b[?1;2c", "\r"],
            &["\x1b[?1;2cgo\r"],
            &["ab\x7f\r"],
        ];
        for parts in sent {
            assert!(has_message(parts), "{parts:?}");
        }
    }

    #[test]
    fn leaving_and_what_was_not_sent_is_no_message() {
        let not_sent: [&[&str]; 10] = [
            &["fix it"],
            &["\r", " \r"],
            &["/", "e", "x", "i", "t", "\r"],
            &["/quit\r"],
            &["exit\r"],
            &["quit \r"],
            &["a", "\x7f", "\r"],
            &["fix\x15", "\r"],
            &["fix", "\x03", "/exit\r"],
            &["\x1b\r"],
        ];
        for parts in not_sent {
            assert!(!has_message(parts), "{parts:?}");
        }
    }

    #[test]
    fn what_the_terminal_sends_on_its_own_is_no_message() {
        for own in [
            "\x1b[I",
            "\x1b[O",
            "\x1b[<0;3;4M",
            "\x1b[?62;22c",
            "\x1b[>0;276;0c",
            "\x1b]11;rgb:0000/0000/0000\x07",
            "\x1bP1$r0m\x1b\\",
            "\x1b[3;4R",
            "\x1b[0n",
        ] {
            assert!(!has_message(&[own, "\r"]), "{own:?}");
        }
        assert!(has_message(&["n", "\r"]) && has_message(&["R", "\r"]));
    }

    #[test]
    fn it_is_the_same_after_it_was_sent() {
        for (last_output, last_operation, text) in [
            (
                Some(at(5)),
                Some(at(6)),
                r#"{"last_output_ms":3600005,"last_operation_ms":3600006,"waits_for_user":true}"#,
            ),
            (
                None,
                None,
                r#"{"last_output_ms":null,"last_operation_ms":null,"waits_for_user":true}"#,
            ),
        ] {
            let activity = Activity {
                last_output,
                last_operation,
                waits_for_user: true,
            };
            assert_eq!(serde_json::to_string(&activity).unwrap(), text);
            assert_eq!(serde_json::from_str::<Activity>(text).unwrap(), activity);
        }
    }
}
