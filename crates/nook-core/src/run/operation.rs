//! Each run of an agent whose kind has a [`Hook`] has a secret of its own in its environment. The
//! secret alone says which task talks, so no task can speak for another one, and it is worth
//! nothing after the run.
//!
//! All of this is what the agent says, so it never decides about a task. Two things can hold a task
//! back: that an agent said nothing at all, because its hook did not run, and that it told of an
//! operation that can change a branch when one changed ([`RefWatch`]). The file of the conversation
//! that an agent names can only change the words for a failure and claim a limit after which the
//! task is resumed, see [`crate::run::agent`].

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nook_agent::Printed;

use nook_protocol::event::{HeardOfRefs, OperationRefused, SessionReported};

use crate::Error;
use crate::records::activity::Watch;
use crate::records::store::{BUSY_TIMEOUT, EventStore, Stores};
use crate::records::task::{Task, TaskId};
use crate::records::task_log::operations::{Line, LoggedOperation, OperationLog};
use crate::repository::project::ProjectName;
use crate::run::resume::record::Mark;
use crate::run::talk::{AsksPerson, Talk};
use crate::system::error::describe;
use crate::system::paths::NookDir;

pub use nook_agent::{DIR, Hook, SECRET, Said, Told};
pub use nook_protocol::operation::*;

pub(crate) use guard::Guard;

use ending::Ending;
use latest::Latest;

mod ending;
pub mod event;
mod guard;
mod latest;

/// Those of the agents have about 30 bytes.
const ID_LIMIT: usize = 128;

/// The agent waits for the answer meanwhile, and `nook hook` refuses an operation without one in
/// time. So this is well below its limit.
const PATIENCE: Duration = Duration::from_millis(500);

/// What was heard so far. A clone is the same one.
#[derive(Debug, Clone, Default)]
pub struct RefWatch(Arc<Mutex<HeardOfRefs>>);

impl RefWatch {
    pub(crate) fn without_agent() -> Self {
        Self(Arc::new(Mutex::new(HeardOfRefs::NoChange)))
    }

    pub(crate) fn heard(&self) -> HeardOfRefs {
        *lock(&self.0)
    }

    fn hear(&self, can_change: bool) {
        let mut heard = lock(&self.0);
        *heard = match *heard {
            _ if can_change => HeardOfRefs::Change,
            HeardOfRefs::Nothing => HeardOfRefs::NoChange,
            before => before,
        };
    }
}

#[derive(Debug)]
pub struct Hooks {
    dir: PathBuf,
    /// The path as it was when the daemon started: Linux gives no useful one anymore after an
    /// update has replaced the program.
    program: Option<PathBuf>,
    stores: Stores,
    runs: Mutex<HashMap<String, Arc<Mutex<Run>>>>,
    /// The conversations of persons with an agent of a task or with a lead, which has no run.
    talks: Mutex<HashMap<String, Talk>>,
}

#[derive(Debug)]
struct Run {
    project: ProjectName,
    task: TaskId,
    /// Counted from 1.
    number: u32,
    /// Asked without the lock of the run, because it can wait for a disk.
    guard: Arc<Guard>,
    log: OperationLog,
    latest: Latest,
    /// `None` if nobody stops the agent at a known time.
    ending: Option<Ending>,
    /// The ID that the agent gave last.
    session: Option<String>,
    /// The file that the agent named last.
    transcript: Option<PathBuf>,
    is_heard: bool,
    refs: RefWatch,
    watch: Watch,
}

impl Hooks {
    /// The agents will ask the daemon of `nook`.
    #[must_use]
    pub fn new(nook: &NookDir, stores: Stores) -> Self {
        Self {
            dir: nook.root().to_owned(),
            program: std::env::current_exe().ok(),
            stores,
            runs: Mutex::default(),
            talks: Mutex::default(),
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn program(&self) -> Result<&Path, Error> {
        let program = self.program.as_deref();
        program.ok_or_else(|| Error::other("could not find the nook executable"))
    }

    /// For the environment of the agent.
    pub(crate) fn variables(&self, secret: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            (SECRET.to_owned(), secret.to_owned()),
            (DIR.to_owned(), self.dir.display().to_string()),
        ])
    }

    /// Lets the agent ask `guard` until the returned value is dropped. `logs` is the directory of
    /// the run.
    pub(crate) fn begin(
        &self,
        project: &ProjectName,
        task: &Task,
        logs: &Path,
        guard: Guard,
        refs: RefWatch,
        watch: Watch,
    ) -> Result<Asking<'_>, Error> {
        let secret = new_secret()
            .map_err(|error| Error::failed("could not make a secret for the agent", error))?;
        let run = Arc::new(Mutex::new(Run {
            project: project.clone(),
            task: task.id,
            number: task.runs,
            guard: Arc::new(guard),
            log: OperationLog::create(logs)?,
            latest: Latest::new(&task.worktree),
            ending: None,
            session: None,
            transcript: None,
            is_heard: false,
            refs,
            watch,
        }));
        lock(&self.runs).insert(secret.clone(), run.clone());
        Ok(Asking {
            hooks: self,
            secret,
            run,
            if_unheard: None,
            printed: None,
            mark: Some(Mark::default()),
        })
    }

    /// Lets the agent with this secret say what belongs to `talk` until the returned value is
    /// dropped.
    pub(crate) fn listen(&self, secret: String, talk: Talk) -> Listening<'_> {
        lock(&self.talks).insert(secret.clone(), talk);
        Listening {
            hooks: self,
            secret,
        }
    }

    /// For a question of the agent to its person. Only an agent in a conversation can ask one. This
    /// blocks.
    pub(crate) fn ask_person(
        &self,
        secret: &str,
        asking: nook_agent::Asking,
        transcript: Option<&Path>,
    ) -> Result<AsksPerson, Error> {
        let talk = { lock(&self.talks).get(secret).cloned() }.ok_or_else(unknown_secret)?;
        talk.ask(asking, transcript)
    }

    /// What asks nothing is answered with [`Answer::Allow`]. An agent whose run is nearly over is
    /// told so with the first answer of which it reads the news. What cannot be kept is only logged,
    /// and the agent can go on.
    ///
    /// This blocks. An operation can name a file on a disk that does not answer. Only its own
    /// answer waits for that then. The run can end meanwhile, and nothing of the operation is kept.
    pub fn hear(&self, secret: &str, message: Message) -> Result<Answered, Error> {
        let allowed = Answered {
            answer: Answer::Allow,
            news: None,
        };
        let chat = lock(&self.talks).get(secret).cloned();
        if let Some(chat) = &chat {
            chat.hear(&message);
        }
        let Some(asked) = lock(&self.runs).get(secret).cloned() else {
            // That of a lead, which nook does not limit.
            return chat.map(|_| allowed).ok_or_else(unknown_secret);
        };
        let mut run = lock(&asked);
        run.refs.hear(false);
        let (task, number, at) = (run.task, run.number, SystemTime::now());
        if let Some(reported) = run.take_conversation(message.session, message.transcript) {
            self.record(&run, |store| store.record_session(task, reported));
        }
        let guard = run.guard.clone();
        drop(run);
        let answer = match &message.said {
            Said::Asks { operation, .. } => guard.answer(operation),
            _ => Answer::Allow,
        };
        // Locked to the end, so that the operations are kept in the order of their answers, and
        // the run does not end before that.
        let mut run = lock(&asked);
        if !lock(&self.runs).contains_key(secret) {
            return Err(unknown_secret());
        }
        // Nothing runs then anymore that the agent waits for.
        let at_once = matches!(message.said, Said::Ended { .. });
        let (line, answer) = match message.said {
            Said::Started | Said::Prompted { .. } | Said::TurnEnded { .. } => return Ok(allowed),
            Said::AsksPerson(_) => {
                return Err(Error::other("only a person can answer this"));
            }
            Said::Ended { call, end } => {
                run.latest.ended(&call, end);
                let ended = Line::Ended {
                    run: number,
                    at,
                    call,
                    end,
                };
                (ended, Answer::Allow)
            }
            Said::Asks { call, operation } => {
                // The operation is looked at before it is cut.
                if answer == Answer::Allow && run.guard.may_change_refs(&operation) {
                    run.refs.hear(true);
                }
                let operation = operation.to_keep();
                run.latest.add(call.clone(), &operation, &answer);
                if let Answer::Refuse(refusal) = &answer {
                    let refused = OperationRefused {
                        operation: operation.clone(),
                        refusal: refusal.clone(),
                    };
                    self.record(&run, |store| store.record_operation_refused(task, refused));
                }
                let line = Line::Operation(LoggedOperation {
                    run: number,
                    number: run.log.next_number(),
                    at,
                    call,
                    operation,
                    answer: answer.clone(),
                    end: None,
                });
                (line, answer)
            }
        };
        // Also if the file has no room for it.
        run.watch.heard_operation(at);
        if let Err(error) = run.log.add(&line) {
            run.not_kept(&error);
        }
        let can_be_told = message.can_be_told && answer == Answer::Allow;
        let ending = { run.ending.as_ref() }.filter(|_| can_be_told);
        let mut news = ending.and_then(|ending| ending.tells(Instant::now(), at_once));
        // What the agent does then is judged by this, so without it, the agent is not told yet.
        if news.is_some() {
            let is_recorded =
                self.record_within(PATIENCE, &run, |store| store.record_end_announced(task));
            if let Some(ending) = &mut run.ending {
                if is_recorded {
                    tracing::info!(%task, "told the agent that its time is nearly over");
                    ending.is_told = true;
                } else {
                    news = None;
                    ending.put_off(Instant::now());
                }
            }
        }
        Ok(Answered { answer, news })
    }

    fn record(&self, run: &Run, record: impl FnOnce(&mut EventStore) -> Result<(), Error>) -> bool {
        self.record_within(BUSY_TIMEOUT, run, record)
    }

    /// Gives up if the database is locked for longer than `patience`.
    fn record_within(
        &self,
        patience: Duration,
        run: &Run,
        record: impl FnOnce(&mut EventStore) -> Result<(), Error>,
    ) -> bool {
        let store = self.stores.open_with(&run.project, patience);
        let recorded = store.and_then(|mut store| record(&mut store));
        if let Err(error) = &recorded {
            run.not_kept(&describe(error));
        }
        recorded.is_ok()
    }
}

impl Run {
    /// Returns what to record if the conversation is new. The file of another conversation does not
    /// count for this one.
    fn take_conversation(
        &mut self,
        session: Option<String>,
        transcript: Option<PathBuf>,
    ) -> Option<SessionReported> {
        self.is_heard = true;
        let (session, transcript) = match session {
            Some(session) if !is_id(&session) => {
                self.not_kept(&"the ID of its conversation has no form that nook knows");
                (None, None)
            }
            session => (session, transcript),
        };
        let is_other = session.is_some() && session != self.session;
        let is_new_file = transcript.is_some() && transcript != self.transcript;
        if is_other {
            self.session = session;
        }
        if is_other || is_new_file {
            self.transcript = transcript;
        }
        let session = { self.session.clone() }.filter(|_| is_other || is_new_file)?;
        let transcript = self.transcript.clone();
        Some(SessionReported {
            session,
            transcript,
        })
    }

    fn not_kept(&self, error: &dyn fmt::Display) {
        tracing::error!(
            project = self.project.as_str(),
            task = %self.task,
            %error,
            "could not keep what an agent said"
        );
    }
}

/// The secret of the run ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Asking<'a> {
    hooks: &'a Hooks,
    secret: String,
    run: Arc<Mutex<Run>>,
    /// See [`Start::if_unheard`](nook_agent::Start::if_unheard).
    pub(crate) if_unheard: Option<String>,
    /// See [`Start::printed`](nook_agent::Start::printed).
    pub(crate) printed: Option<Printed>,
    /// Where the record ended when the agent started. `None` if nobody can tell what the agent adds
    /// to it.
    pub(crate) mark: Option<Mark>,
}

impl<'a> Asking<'a> {
    pub(crate) fn variables(&self) -> BTreeMap<String, String> {
        self.hooks.variables(&self.secret)
    }

    pub(crate) fn listen(&self, talk: Talk) -> Listening<'a> {
        self.hooks.listen(self.secret.clone(), talk)
    }

    /// The agent is stopped after `limit` from now on. It is told so shortly before, once for each
    /// call of this. `only_solves` is whether it was only asked to solve a conflict.
    pub(crate) fn ends_in(&self, limit: Duration, only_solves: bool) {
        lock(&self.run).ending = Some(Ending::new(Instant::now(), limit, only_solves));
    }

    /// What the agent did last, for a person. `tells_ends` is that of its [`Hook`]. `None` if it
    /// told of no operation.
    pub(crate) fn latest(&self, tells_ends: bool) -> Option<String> {
        lock(&self.run).latest.describe(tells_ends)
    }

    /// `known` is recorded already.
    pub(crate) fn starts_in(&self, known: SessionReported) {
        let mut run = lock(&self.run);
        (run.session, run.transcript) = (Some(known.session), known.transcript);
    }

    /// For an ID that the agent printed. If the agent was heard, what it said counts instead.
    /// Returns `false` if that has to be tried again.
    pub(crate) fn finds(&self, found: SessionReported) -> bool {
        let mut run = lock(&self.run);
        if run.is_heard {
            return true;
        }
        let (task, news) = (run.task, found.clone());
        let is_recorded = { self.hooks }.record(&run, |store| store.record_session(task, news));
        if is_recorded {
            (run.session, run.transcript) = (Some(found.session), found.transcript);
        }
        is_recorded
    }

    pub(crate) fn is_heard(&self) -> bool {
        lock(&self.run).is_heard
    }

    /// `None` if the agent named none.
    pub(crate) fn transcript(&self) -> Option<PathBuf> {
        lock(&self.run).transcript.clone()
    }
}

/// Nobody can say something for the conversation anymore when this is dropped.
#[derive(Debug)]
pub(crate) struct Listening<'a> {
    hooks: &'a Hooks,
    secret: String,
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        lock(&self.hooks.talks).remove(&self.secret);
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        // What is just being kept of the run belongs to it.
        let _run = lock(&self.run);
        lock(&self.hooks.runs).remove(&self.secret);
    }
}

/// The ID is what an agent says, and nook records and shows it. Each adapter is stricter before it
/// makes an argument of one.
#[must_use]
pub fn is_id(session: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    (1..=ID_LIMIT).contains(&session.len())
        && !session.starts_with('-')
        && session.bytes().all(is_part)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn new_secret() -> io::Result<String> {
    Ok(STANDARD.encode(random::<32>()?))
}

pub(crate) fn unknown_secret() -> Error {
    Error::other("no agent that runs now has this secret")
}

pub fn new_uuid() -> io::Result<String> {
    let hex = format!("{:032x}", u128::from_ne_bytes(random()?));
    let (start, node) = (&hex[..8], &hex[20..]);
    // Without the digits of the version and the variant.
    let (a, b, c) = (&hex[8..12], &hex[13..16], &hex[17..20]);
    Ok(format!("{start}-{a}-4{b}-8{c}-{node}"))
}

pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
