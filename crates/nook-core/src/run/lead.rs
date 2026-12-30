//! The lead of a project: an agent that a person talks with outside of any task, as if they had
//! started it in the project themselves. Nook only shows it and keeps its terminal.
//!
//! The program goes on when the person leaves, and ends when they end it, clear the conversation, or
//! remove the project, or with the daemon. The scheduler does that, in `service/scheduler/lead.rs`.
//! A lead is no task and takes no slot of one. What its processes may ask the daemon for is in
//! [`crate::service::peer`].

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use nook_agent::Kind;
use nook_protocol::event::{AccountUsed, ProcessGroupStarted};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinSet;

use crate::Error;
use crate::records::task::conversations::Conversation;
use crate::repository::project::ProjectName;
use crate::run::terminal::{Attachment, Terminal, TerminalSize};
use crate::system::files::is_gone;
use crate::system::private;

/// The commands before which a lead always asks the person, each with `*` for any text: the path of
/// `nook` or `--host` can stand before the rest. They send the requests that
/// [`Request::allowed`](crate::service::protocol::Request::allowed) gives a lead only with a yes.
pub const ASKS_BEFORE: [&str; 7] = [
    "*nook* task approve *",
    "*nook* task reject *",
    "*nook* task merge *",
    "*nook* task close-pr *",
    "*nook* task drop *",
    // An agreed difference can drop tasks.
    "*nook* run *--yes*",
    "*nook* issue agree *",
];

/// What a lead is told, if its kind of agent has a way for that.
pub(crate) const ABOUT: &str = "\
You run in a project of Nook, which gives tasks to coding agents, each in a worktree of its own, and \
checks what they made. You can use it with these commands, and `--help` says more about each:
- `nook status` shows the tasks.
- `nook run \"<prompt>\"` makes a task, `nook run --issue <number>` makes one of an issue on GitHub, and \
`nook run --file <path>` makes all that a TOML file describes.
- `nook task <command> <task-id>` does something with a task, such as `log`, `diff`, `retry`, or `fix`.
To approve, reject, merge, close, or drop a task and to agree to the text of an issue are decisions of the \
person. Before such a command, show them what it would do and why. Then run it by itself, without a \
script: they are asked.";

/// `lead.json`, what the next start and the next daemon have to know.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Record {
    /// The name of the agent.
    pub(crate) agent: String,
    pub(crate) kind: Option<Kind>,
    /// The account in which the conversation began.
    pub(crate) account: Option<AccountUsed>,
    /// The ID of the conversation, unless there is none to go on in.
    pub(crate) session: Option<String>,
    /// The program, from before it runs until nothing of it is left.
    pub(crate) process: Option<ProcessGroupStarted>,
}

impl Record {
    /// Reads the record at `file`, or `None` if there is none.
    pub(crate) fn read(file: &Path) -> Result<Option<Self>, Error> {
        let failed = |error: Box<dyn std::error::Error + Send + Sync>| {
            let what = format!(
                "could not read {}, which says what Nook has to know of the lead; repair or delete it",
                file.display()
            );
            Error::failed(what, error)
        };
        match fs::read(file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| failed(error.into())),
            Err(error) => match is_gone(file) {
                Ok(true) => Ok(None),
                _ => Err(failed(error.into())),
            },
        }
    }

    /// Writes the record to `file`, so that whoever reads it finds all of it or all of the last one.
    pub(crate) fn write(&self, file: &Path) -> Result<(), Error> {
        let text = serde_json::to_vec(self).expect("names and numbers are valid JSON");
        private::create_parent(file)
            .and_then(|()| private::replace(file, &text))
            .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
    }

    /// The conversation in which the agent can go on, if its ID is known.
    pub(crate) fn conversation(&self) -> Option<Conversation> {
        Some(Conversation {
            agent: self.agent.clone(),
            kind: self.kind,
            session: self.session.clone()?,
            transcript: None,
            account: self.account.clone(),
        })
    }
}

/// The program of a lead, from right before it starts until its end is recorded.
#[derive(Debug)]
pub(crate) struct Program {
    pub(crate) terminal: Terminal,
    ends: AtomicBool,
    over: watch::Sender<bool>,
}

impl Program {
    pub(crate) fn new(terminal: Terminal) -> Arc<Self> {
        Arc::new(Self {
            terminal,
            ends: AtomicBool::new(false),
            over: watch::Sender::new(false),
        })
    }

    /// Whether its screen shows that it does something, so that an end would interrupt it.
    fn works(&self) -> bool {
        let now = SystemTime::now();
        let activity = self.terminal.watch.activity();
        activity.is_some_and(|it| !it.waits_for_user && it.quiet_for(now).is_none())
    }

    /// Attaches a client whose screen has `size`, unless it is about to end.
    pub(crate) fn attach(&self, size: TerminalSize) -> Option<Attachment> {
        (!self.is_ending()).then(|| self.terminal.attach(size))
    }

    pub(crate) fn is_ending(&self) -> bool {
        self.ends.load(Ordering::SeqCst)
    }

    /// Takes in that it has ended or is about to.
    pub(crate) fn set_ending(&self) {
        self.ends.store(true, Ordering::SeqCst);
    }

    /// Ends it, whatever it does. Returns at once.
    pub(crate) fn stop(&self) {
        self.set_ending();
        self.terminal.finish();
    }

    pub(crate) fn set_over(&self) {
        self.over.send_replace(true);
    }

    /// Waits until its end is recorded.
    pub(crate) async fn until_over(&self) {
        let mut over = self.over.subscribe();
        // It fails only without the sender, which is in here.
        let _ = over.wait_for(|&yes| yes).await;
    }
}

/// Held by whoever starts or clears a lead, or removes its project.
pub(crate) type Alone = OwnedMutexGuard<()>;

/// The place of the lead of one project.
#[derive(Debug, Default)]
pub(crate) struct Seat {
    alone: Arc<tokio::sync::Mutex<()>>,
    program: Mutex<Option<Arc<Program>>>,
}

impl Seat {
    /// Waits until nobody else has it.
    pub(crate) async fn alone(&self) -> Alone {
        Arc::clone(&self.alone).lock_owned().await
    }

    pub(crate) fn program(&self) -> Option<Arc<Program>> {
        lock(&self.program).clone()
    }

    pub(crate) fn set_program(&self, program: Option<Arc<Program>>) {
        *lock(&self.program) = program;
    }

    /// Whether its program is in the middle of something.
    pub(crate) fn works(&self) -> bool {
        self.program().is_some_and(|program| program.works())
    }
}

/// The seats, and what runs for them.
#[derive(Debug, Default)]
pub(crate) struct Leads(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    seats: HashMap<ProjectName, Arc<Seat>>,
    /// The end of the daemon waits for them.
    runners: JoinSet<()>,
    is_closed: bool,
}

impl Leads {
    pub(crate) fn seat(&self, project: &ProjectName) -> Arc<Seat> {
        let mut state = lock(&self.0);
        Arc::clone(state.seats.entry(project.clone()).or_default())
    }

    /// Lets `runner` run until it ends, also if the client is gone that wanted it.
    ///
    /// # Errors
    ///
    /// Fails once the daemon is about to end.
    pub(crate) fn run(
        &self,
        runner: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), Error> {
        let mut state = lock(&self.0);
        if state.is_closed {
            return Err(Error::daemon_stopping());
        }
        while state.runners.try_join_next().is_some() {}
        state.runners.spawn(runner);
        Ok(())
    }

    /// How many leads are in the middle of something.
    pub(crate) fn working(&self) -> u32 {
        let state = lock(&self.0);
        let working = state.seats.values().filter(|seat| seat.works()).count();
        u32::try_from(working).unwrap_or(u32::MAX)
    }

    /// Ends all programs and starts no other one from now on, unless one is in the middle of something
    /// or just starts. Returns whether they end, without waiting for that.
    pub(crate) fn close_unless_busy(&self) -> bool {
        let mut state = lock(&self.0);
        let mut held = Vec::new();
        for seat in state.seats.values() {
            match Arc::clone(&seat.alone).try_lock_owned() {
                Ok(alone) if !seat.works() => held.push(alone),
                _ => return false,
            }
        }
        for program in state.seats.values().filter_map(|seat| seat.program()) {
            program.stop();
        }
        state.is_closed = true;
        true
    }

    /// Starts nothing from now on, and returns what still runs. To drop it ends that.
    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut state = lock(&self.0);
        state.is_closed = true;
        std::mem::take(&mut state.runners)
    }
}

/// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
