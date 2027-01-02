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
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nook_agent::Printed;
use nook_protocol::chat::Question;
use nook_protocol::event::{HeardOfRefs, OperationRefused, SessionReported};

use crate::Error;
use crate::records::activity::Watch;
use crate::records::store::{EventStore, Stores};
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

pub mod event;
mod guard;

/// Those of the agents have about 30 bytes.
const ID_LIMIT: usize = 128;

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
        question: Question,
        key: String,
    ) -> Result<AsksPerson, Error> {
        let talk = { lock(&self.talks).get(secret).cloned() }.ok_or_else(unknown_secret)?;
        talk.ask(question, key)
    }

    /// What asks nothing is answered with [`Answer::Allow`]. What cannot be kept is only logged,
    /// and the agent can go on.
    ///
    /// This blocks. An operation can name a file on a disk that does not answer. Only its own
    /// answer waits for that then. The run can end meanwhile, and nothing of the operation is kept.
    pub fn hear(&self, secret: &str, message: Message) -> Result<Answer, Error> {
        let chat = lock(&self.talks).get(secret).cloned();
        if let Some(chat) = &chat {
            chat.hear(&message);
        }
        let Some(asked) = lock(&self.runs).get(secret).cloned() else {
            // That of a lead, which nook does not limit.
            return chat.map(|_| Answer::Allow).ok_or_else(unknown_secret);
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
        let (line, answer) = match message.said {
            Said::Started | Said::Prompted { .. } | Said::TurnEnded { .. } => {
                return Ok(Answer::Allow);
            }
            Said::AsksPerson { .. } => {
                return Err(Error::other("only a person can answer this"));
            }
            Said::Ended { call, end } => {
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
        Ok(answer)
    }

    fn record(&self, run: &Run, record: impl FnOnce(&mut EventStore) -> Result<(), Error>) -> bool {
        let store = self.stores.open(&run.project);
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
