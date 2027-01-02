//! The lead of a project or of a group: an agent that a person talks with outside of any task. It is no task and
//! takes no slot of one. The program goes on when the person leaves. What its processes may ask the
//! daemon for is in [`crate::service::peer`].

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use nook_agent::Kind;
use nook_protocol::event::{AccountUsed, ProcessGroupStarted};
use nook_protocol::lead::LeadOf;
use nook_protocol::text::shell_word;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinSet;

use crate::Error;
use crate::records::task::conversations::Conversation;
use crate::records::task_log;
use crate::repository::project::ProjectName;
use crate::repository::project::group::{GroupId, GroupName};
use crate::run::terminal::{Attachment, Terminal, TerminalSize};
use crate::system::error::describe;
use crate::system::files::is_gone;
use crate::system::paths::NookDir;
use crate::system::private;

pub(crate) mod group;

/// A lead always asks the person before these. `*` stands for any text, because the path of `nook`
/// or `--host` can stand before the rest. They send the requests that
/// [`Request::allowed`](crate::service::protocol::Request::allowed) gives a lead only with a yes.
pub const ASKS_BEFORE: [&str; 7] = [
    "*nook* task approve *",
    "*nook* task reject *",
    "*nook* task merge *",
    "*nook* task close-pr *",
    "*nook* task drop *",
    "*nook* task hold-merge *--release*",
    "*nook* issue agree *",
];

const COMMANDS: &str = "\
- `nook status` shows the tasks.
- `nook run \"<prompt>\"` makes a task, and `nook run --issue <number>` makes one of an issue on GitHub.
- `nook task <command> <task-id>` does something with a task, such as `log`, `diff`, `retry`, or `fix`.";

const DECISIONS: &str = "\
To approve, reject, merge, close, or drop a task, to release one whose merge is held back, and to \
agree to the text of an issue are decisions of the person. Before such a command, show them what \
it would do and why. Then run it by itself, without a script: they are asked. \
`nook task hold-merge <task-id> --release 7,9` releases a task from the reasons with these numbers, \
which are in `merge_holds` of `nook status <task-id> --json`.";

/// What the lead of a project is told, if its kind of agent has a way.
pub(crate) fn about_project() -> String {
    format!(
        "\
You run in a project of nook, which gives tasks to coding agents, each in a worktree of its own, and \
checks what they made. You can use it with these commands, and `--help` says more about each:
{COMMANDS}
{DECISIONS}"
    )
}

/// Deletes what nook keeps of a lead that no longer runs. Returns whether there was something. Its
/// conversation ends also if something in the directory of a group cannot be deleted.
pub(crate) fn forget(nook: &NookDir, of: &LeadOf) -> Result<bool, Error> {
    if let LeadOf::Group(id) = of {
        let cleared = group::clear(&nook.group_dir(id));
        if let Err(error) = cleared {
            let error = describe(&error);
            tracing::warn!(%of, error, "something in the directory of a lead is left");
        }
    }
    task_log::delete(&nook.lead(of))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) agent: String,
    pub(crate) kind: Option<Kind>,
    pub(crate) account: Option<AccountUsed>,
    /// `None` if there is no conversation to go on in.
    pub(crate) session: Option<String>,
    /// The program, from before it runs until nothing of it is left.
    pub(crate) process: Option<ProcessGroupStarted>,
}

impl Record {
    /// `None` without a file.
    pub(crate) fn read(file: &Path) -> Result<Option<Self>, Error> {
        let failed = |error: Box<dyn std::error::Error + Send + Sync>| {
            let what = format!(
                "could not read {}, which says what nook has to know of the lead; repair or delete it",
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

    /// A reader finds all of the record or all of the last one.
    pub(crate) fn write(&self, file: &Path) -> Result<(), Error> {
        let text = serde_json::to_vec(self).expect("names and numbers are valid JSON");
        private::create_parent(file)
            .and_then(|()| private::replace(file, &text))
            .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
    }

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

/// A program is there from right before it starts until its end is recorded.
#[derive(Debug)]
pub(crate) struct Program {
    pub(crate) terminal: Terminal,
    /// See [`Response::LeadStarted`](crate::service::protocol::Response::LeadStarted).
    pub(crate) projects: Vec<ProjectName>,
    ends: AtomicBool,
    over: watch::Sender<bool>,
}

impl Program {
    pub(crate) fn new(terminal: Terminal, projects: Vec<ProjectName>) -> Arc<Self> {
        Arc::new(Self {
            terminal,
            projects,
            ends: AtomicBool::new(false),
            over: watch::Sender::new(false),
        })
    }

    /// Whether its screen shows work that an end would interrupt.
    fn works(&self) -> bool {
        let now = SystemTime::now();
        let activity = self.terminal.watch.activity();
        activity.is_some_and(|it| !it.waits_for_user && it.quiet_for(now).is_none())
    }

    /// `None` if it is about to end.
    pub(crate) fn attach(&self, size: TerminalSize) -> Option<Attachment> {
        (!self.is_ending()).then(|| self.terminal.attach(size))
    }

    pub(crate) fn is_ending(&self) -> bool {
        self.ends.load(Ordering::SeqCst)
    }

    pub(crate) fn set_ending(&self) {
        self.ends.store(true, Ordering::SeqCst);
    }

    pub(crate) fn stop(&self) {
        self.set_ending();
        self.terminal.finish();
    }

    pub(crate) fn set_over(&self) {
        self.over.send_replace(true);
    }

    pub(crate) async fn until_over(&self) {
        let mut over = self.over.subscribe();
        let _ = over.wait_for(|&yes| yes).await;
    }
}

/// Held by whoever starts or clears a lead, or removes its project.
pub(crate) type Alone = OwnedMutexGuard<()>;

#[derive(Debug, Default)]
pub(crate) struct Seat {
    alone: Arc<tokio::sync::Mutex<()>>,
    program: Mutex<Option<Arc<Program>>>,
    /// The projects whose clones it has, from before its program starts until that is over.
    works_in: Mutex<Vec<ProjectName>>,
}

impl Seat {
    pub(crate) async fn alone(&self) -> Alone {
        Arc::clone(&self.alone).lock_owned().await
    }

    pub(crate) fn program(&self) -> Option<Arc<Program>> {
        lock(&self.program).clone()
    }

    pub(crate) fn set_program(&self, program: Option<Arc<Program>>) {
        *lock(&self.program) = program;
    }

    pub(crate) fn set_works_in(&self, projects: Vec<ProjectName>) {
        *lock(&self.works_in) = projects;
    }

    pub(crate) fn take_works_in(&self) -> Vec<ProjectName> {
        std::mem::take(&mut lock(&self.works_in))
    }

    pub(crate) fn works(&self) -> bool {
        self.program().is_some_and(|program| program.works())
    }
}

/// A lead that nobody else can start meanwhile.
pub(crate) struct Held {
    pub(crate) of: LeadOf,
    pub(crate) seat: Arc<Seat>,
    pub(crate) alone: Alone,
}

#[derive(Debug, Default)]
pub(crate) struct Leads(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    seats: HashMap<LeadOf, Arc<Seat>>,
    /// The end of the daemon waits for them.
    runners: JoinSet<()>,
    is_closed: bool,
}

impl Leads {
    pub(crate) fn seat(&self, of: &LeadOf) -> Arc<Seat> {
        let mut state = lock(&self.0);
        Arc::clone(state.seats.entry(of.clone()).or_default())
    }

    /// Also if the client is gone that wanted it.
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

    /// Whether one has the clone of the `project`. It keeps that also if the project leaves its
    /// group.
    pub(crate) fn work_in(&self, project: &ProjectName) -> bool {
        let state = lock(&self.0);
        let mut seats = state.seats.values();
        seats.any(|seat| lock(&seat.works_in).contains(project))
    }

    pub(crate) fn working(&self) -> u32 {
        let state = lock(&self.0);
        let working = state.seats.values().filter(|seat| seat.works()).count();
        u32::try_from(working).unwrap_or(u32::MAX)
    }

    /// For whoever takes away what the lead belongs to. Refused while that one works, starts, or is
    /// cleared, with what a person can do. `name` is that of its group.
    pub(crate) fn hold(&self, id: &GroupId, name: &GroupName) -> Result<Held, Error> {
        let of = LeadOf::Group(id.clone());
        let seat = self.seat(&of);
        match Arc::clone(&seat.alone).try_lock_owned() {
            Ok(alone) if !seat.works() => Ok(Held { of, seat, alone }),
            _ => Err(Error::other(format!(
                "nothing was changed, because the group {name:?} would be gone and, as far as nook \
                 can tell, its lead does something; go to it with `nook lead --group={word}`, or \
                 end its conversation with `nook lead clear --group={word}`",
                name = name.as_str(),
                word = shell_word(name.as_str())
            ))),
        }
    }

    /// Closes nothing if a program is in the middle of something or just starts. Returns whether
    /// the programs end, without waiting for that.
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

    /// Returns the programs that still run. To drop them ends them.
    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut state = lock(&self.0);
        state.is_closed = true;
        std::mem::take(&mut state.runners)
    }
}

// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
