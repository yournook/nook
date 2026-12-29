//! What an agent tells Nook about its operations, and what Nook answers and keeps.
//!
//! An agent whose kind has a [`Hook`] runs `nook hook` when it starts, before each operation,
//! and after it, which sends [`Request::HearAgent`](crate::protocol::Request::HearAgent) to the
//! daemon. Each run of such an agent has a secret of its own in its environment. The secret
//! alone says which task talks, so no task can speak for another one, and it is worth nothing
//! after the run.
//!
//! A [`Guard`] that is made when the run starts says which operations are refused.
//!
//! Every operation goes into a file next to the logs of the run ([`log`]), and a refused one is
//! an event too. All of it is what the agent says, so it never decides about a task. A refused
//! operation did not happen, so it does not either. Two things can hold a task back: that an
//! agent said nothing at all, because its hook did not run, and that it told of an operation
//! that can change a branch when one changed ([`RefWatch`]). The
//! file of the conversation that an agent names can only change the words for a failure, see
//! [`crate::agent`].
//!
//! When an operation last started or ended is also a sign that the agent is not quiet, see
//! [`crate::activity`].

pub(crate) mod event;
mod guard;
pub mod log;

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
pub use nook_agent::{
    ADD_TASK, Answer, Hook, LEAD_TOOLS, Message, Operation, OperationEnd, Refusal, Said, Told,
};
use tokio::sync::{mpsc, oneshot};

use crate::Error;
use crate::activity::Watch;
use crate::error::describe;
use crate::event::{HeardOfRefs, OperationRefused, SessionReported};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::resume::record::Mark;
use crate::store::{EventStore, Stores};
use crate::task::{Task, TaskId};
pub(crate) use guard::{FileId, Guard, add_rules, file_id};
use log::{Line, LoggedOperation, OperationLog};

/// The variable with the secret of the run.
pub const SECRET: &str = "NOOK_HOOK_SECRET";

/// The variable with the data directory of the daemon to ask. The `[env]` of a project can
/// change `HOME`, so `nook hook` must not look there.
pub const DIR: &str = "NOOK_HOOK_DIR";

/// The longest ID of a conversation. Those of the agents have about 30 bytes.
const ID_LIMIT: usize = 128;

/// What was heard so far of an agent about branches and tags. A clone is the same one.
#[derive(Debug, Clone, Default)]
pub struct RefWatch(Arc<Mutex<HeardOfRefs>>);

impl RefWatch {
    /// The one for a run without an agent.
    pub(crate) fn without_agent() -> Self {
        Self(Arc::new(Mutex::new(HeardOfRefs::NoChange)))
    }

    pub(crate) fn heard(&self) -> HeardOfRefs {
        *lock(&self.0)
    }

    /// Keeps that the agent said something, and whether that can change a ref.
    fn hear(&self, can_change: bool) {
        let mut heard = lock(&self.0);
        *heard = match *heard {
            _ if can_change => HeardOfRefs::Change,
            HeardOfRefs::Nothing => HeardOfRefs::NoChange,
            before => before,
        };
    }
}

/// The runs of agents that can ask now.
#[derive(Debug)]
pub struct Hooks {
    dir: PathBuf,
    /// The program that the agents run, as it was when the daemon started: Linux gives no
    /// useful path anymore after an update has replaced it.
    program: Option<PathBuf>,
    stores: Stores,
    /// Each with its secret.
    runs: Mutex<HashMap<String, Arc<Mutex<Run>>>>,
}

/// A run of an agent that can ask.
#[derive(Debug)]
struct Run {
    project: ProjectName,
    task: TaskId,
    /// Counted from 1.
    number: u32,
    /// Asked without the lock of the run, because it can wait for a disk.
    guard: Arc<Guard>,
    log: OperationLog,
    /// The ID that the agent gave its conversation last.
    session: Option<String>,
    /// The file that the agent named last as the one of its conversation.
    transcript: Option<PathBuf>,
    /// Whether the agent has said anything.
    is_heard: bool,
    refs: RefWatch,
    watch: Watch,
    /// Gets each time that the agent is about to end, if somebody decides whether it may.
    ends: Option<mpsc::Sender<AboutToEnd>>,
}

/// An agent that is about to end and waits for the answer.
#[derive(Debug)]
pub(crate) struct AboutToEnd {
    /// The message that would be its last one, if the agent says that.
    pub(crate) last_message: Option<String>,
    pub(crate) answer_to: oneshot::Sender<Answer>,
}

impl Hooks {
    /// No run yet. The agents will ask the daemon of `nook`, which records in `stores`.
    #[must_use]
    pub fn new(nook: &NookDir, stores: Stores) -> Self {
        Self {
            dir: nook.root().to_owned(),
            program: std::env::current_exe().ok(),
            stores,
            runs: Mutex::default(),
        }
    }

    /// The data directory of the daemon.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The absolute path of `nook`.
    pub(crate) fn program(&self) -> Result<&Path, Error> {
        let program = self.program.as_deref();
        program.ok_or_else(|| Error::other("could not find the nook executable"))
    }

    /// Lets the agent of `task` ask `guard` until the returned value is dropped. Its operations
    /// go into `logs`, the directory of the run, `refs` gets what they say about refs, and
    /// `watch` when they start and end.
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
            ends: None,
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

    /// Keeps what the agent whose run has `secret` says, and answers it. What asks nothing is
    /// answered with [`Answer::Allow`], also that the agent is about to end, which
    /// [`before_end`](Self::before_end) answers. This blocks.
    ///
    /// What cannot be kept is only logged: it decides nothing, and the agent can go on.
    ///
    /// An operation can name a file on a disk that does not answer. Only its own answer waits for
    /// that then. The run can end meanwhile, and nothing of the operation is kept.
    ///
    /// # Errors
    ///
    /// Fails if no agent that runs now has this secret, also if it has none anymore once the answer
    /// is known.
    pub fn hear(&self, secret: &str, message: Message) -> Result<Answer, Error> {
        let asked = { lock(&self.runs).get(secret).cloned() }.ok_or_else(unknown_secret)?;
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
            // Only a lead tells of messages and notifications of a person, and it has no run here.
            Said::Started
            | Said::Prompted
            | Said::Notifies { .. }
            | Said::Interrupted
            | Said::Ends { .. } => {
                return Ok(Answer::Allow);
            }
            Said::Ended {
                call,
                end,
                leaves_running,
            } => {
                // Otherwise it is under way to the end of the run.
                if !leaves_running {
                    run.watch.end_operation(call.clone());
                }
                let ended = Line::Ended {
                    run: number,
                    at,
                    call,
                    end,
                };
                (ended, Answer::Allow)
            }
            Said::Asks { call, operation } => {
                // Before it is cut. What is refused does not happen.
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
                } else {
                    run.watch.begin_operation(call.clone());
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

    /// Whether the agent whose run has `secret`, and which is about to end with `last_message`, may
    /// do so. It may if nobody decides that or whoever does is gone.
    pub(crate) async fn before_end(&self, secret: &str, last_message: Option<String>) -> Answer {
        let run = lock(&self.runs).get(secret).cloned();
        let ends = run.and_then(|run| lock(&run).ends.clone());
        let Some(ends) = ends else {
            return Answer::Allow;
        };
        let (answer_to, answer) = oneshot::channel();
        let asks = AboutToEnd {
            last_message,
            answer_to,
        };
        // If nobody takes it, it is dropped, and so there is no answer.
        let _ = ends.send(asks).await;
        answer.await.unwrap_or(Answer::Allow)
    }

    /// Records something about `run` in the store of its project, and returns whether that worked.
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
    /// Takes in what the agent says about its conversation, and returns what to record if that
    /// is new. The file of another conversation does not count for this one.
    fn take_conversation(
        &mut self,
        session: Option<String>,
        transcript: Option<PathBuf>,
    ) -> Option<SessionReported> {
        self.is_heard = true;
        let (session, transcript) = match session {
            Some(session) if !is_id(&session) => {
                self.not_kept(&"the ID of its conversation has no form that Nook knows");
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

/// A run whose agent can ask. Its secret ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Asking<'a> {
    hooks: &'a Hooks,
    secret: String,
    run: Arc<Mutex<Run>>,
    /// See [`Start::if_unheard`](nook_agent::Start::if_unheard).
    pub(crate) if_unheard: Option<String>,
    /// See [`Start::printed`](nook_agent::Start::printed).
    pub(crate) printed: Option<Printed>,
    /// Where the record of the conversation ended when the agent started, or `None` if nobody can
    /// tell what the agent adds to it.
    pub(crate) mark: Option<Mark>,
}

impl Asking<'_> {
    /// What the agent needs in its environment.
    pub(crate) fn variables(&self) -> BTreeMap<String, String> {
        let dir = self.hooks.dir.display().to_string();
        BTreeMap::from([
            (SECRET.to_owned(), self.secret.clone()),
            (DIR.to_owned(), dir),
        ])
    }

    /// The agent starts in the conversation `known`, which is recorded already.
    pub(crate) fn starts_in(&self, known: SessionReported) {
        let mut run = lock(&self.run);
        (run.session, run.transcript) = (Some(known.session), known.transcript);
    }

    /// Records that the agent is in the conversation `found`, whose ID it printed. If it was
    /// heard, what it said counts instead. Returns `false` if that has to be tried again.
    pub(crate) fn finds(&self, found: SessionReported) -> bool {
        let mut run = lock(&self.run);
        if run.is_heard {
            return true;
        }
        let (task, news) = (run.task, found.clone());
        let is_recorded = { self.hooks }.record(&run, |store| store.record_session(task, news));
        // What is not recorded is still news if the agent says it.
        if is_recorded {
            (run.session, run.transcript) = (Some(found.session), found.transcript);
        }
        is_recorded
    }

    /// Lets the caller decide each time whether the agent may end when it is about to. It waits
    /// for the answer, until what is returned is dropped.
    pub(crate) fn ends(&self) -> mpsc::Receiver<AboutToEnd> {
        let (sender, asked) = mpsc::channel(1);
        lock(&self.run).ends = Some(sender);
        asked
    }

    /// Whether the agent has said anything so far.
    pub(crate) fn is_heard(&self) -> bool {
        lock(&self.run).is_heard
    }

    /// The file in which the agent keeps its conversation, as it says, if it named one.
    pub(crate) fn transcript(&self) -> Option<PathBuf> {
        lock(&self.run).transcript.clone()
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        // What is just being kept of the run belongs to it.
        let _run = lock(&self.run);
        lock(&self.hooks.runs).remove(&self.secret);
    }
}

/// Whether `session` looks like the ID of a conversation. It is what an agent says, and Nook
/// records and shows it. Each adapter is stricter before it makes an argument of one. The ID of a call
/// of a lead looks the same.
#[must_use]
pub fn is_id(session: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    (1..=ID_LIMIT).contains(&session.len())
        && !session.starts_with('-')
        && session.bytes().all(is_part)
}

/// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 32 random bytes of the system as text.
pub(crate) fn new_secret() -> io::Result<String> {
    Ok(STANDARD.encode(random::<32>()?))
}

/// The error for a `secret` that belongs to no run, or not anymore.
pub(crate) fn unknown_secret() -> Error {
    Error::other("no agent that runs now has this secret")
}

/// A random UUID, of version 4.
///
/// # Errors
///
/// Fails if the system gives no random bytes.
pub fn new_uuid() -> io::Result<String> {
    let hex = format!("{:032x}", u128::from_ne_bytes(random()?));
    let (start, node) = (&hex[..8], &hex[20..]);
    // The digits left out are those of the version and the variant.
    let (a, b, c) = (&hex[8..12], &hex[13..16], &hex[17..20]);
    Ok(format!("{start}-{a}-4{b}-8{c}-{node}"))
}

/// Random bytes of the system.
pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
