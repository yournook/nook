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

pub(crate) mod event;
mod guard;
pub mod log;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
pub use nook_agent::{Answer, Hook, Message, Operation, OperationEnd, Refusal, Said, Told};

use crate::Error;
use crate::error::describe;
use crate::event::{HeardOfRefs, OperationRefused, SessionReported};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::store::{EventStore, Stores};
use crate::task::{Task, TaskId};
pub(crate) use guard::Guard;
use log::{Line, LoggedOperation, OperationLog};

/// The variable with the secret of the run.
pub const SECRET: &str = "NOOK_HOOK_SECRET";

/// The variable with the data directory of the daemon to ask. The `[env]` of a project can
/// change `HOME`, so `nook hook` must not look there.
pub const DIR: &str = "NOOK_HOOK_DIR";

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
    guard: Guard,
    log: OperationLog,
    /// The ID that the agent gave its conversation last.
    session: Option<String>,
    /// The file that the agent named last as the one of its conversation.
    transcript: Option<PathBuf>,
    /// Whether the agent has said anything.
    is_heard: bool,
    refs: RefWatch,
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
    /// go into `logs`, the directory of the run, and `refs` gets what they say about refs.
    pub(crate) fn begin(
        &self,
        project: &ProjectName,
        task: &Task,
        logs: &Path,
        guard: Guard,
        refs: RefWatch,
    ) -> Result<Asking<'_>, Error> {
        let secret = new_secret()
            .map_err(|error| Error::failed("could not make a secret for the agent", error))?;
        let run = Arc::new(Mutex::new(Run {
            project: project.clone(),
            task: task.id,
            number: task.runs,
            guard,
            log: OperationLog::create(logs)?,
            session: None,
            transcript: None,
            is_heard: false,
            refs,
        }));
        lock(&self.runs).insert(secret.clone(), run.clone());
        Ok(Asking {
            hooks: self,
            secret,
            run,
            if_unheard: None,
        })
    }

    /// Keeps what the agent whose run has `secret` says, and answers it. What asks nothing is
    /// answered with [`Answer::Allow`]. This blocks.
    ///
    /// What cannot be kept is only logged: it decides nothing, and the agent can go on.
    ///
    /// # Errors
    ///
    /// Fails if no agent that runs now has this secret.
    pub fn hear(&self, secret: &str, message: Message) -> Result<Answer, Error> {
        let run = lock(&self.runs).get(secret).cloned();
        let run = run.ok_or_else(|| Error::other("no agent that runs now has this secret"))?;
        // Locked to the end, so that the operations are kept in the order of their answers.
        let mut run = lock(&run);
        run.is_heard = true;
        run.refs.hear(false);
        if message.transcript.is_some() {
            run.transcript = message.transcript;
        }
        let (task, number, at) = (run.task, run.number, SystemTime::now());
        if let Some(session) = message.session
            && run.session.as_ref() != Some(&session)
        {
            run.session = Some(session.clone());
            let reported = SessionReported { session };
            self.record(&run, |store| store.record_session(task, reported));
        }
        let (line, answer) = match message.said {
            Said::Started => return Ok(Answer::Allow),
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
                let answer = run.guard.answer(&operation);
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
        if let Err(error) = run.log.add(&line) {
            run.not_kept(&error);
        }
        Ok(answer)
    }

    /// Records something about `run` in the store of its project.
    fn record(&self, run: &Run, record: impl FnOnce(&mut EventStore) -> Result<(), Error>) {
        let store = self.stores.open(&run.project);
        if let Err(error) = store.and_then(|mut store| record(&mut store)) {
            run.not_kept(&describe(&error));
        }
    }
}

impl Run {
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
        lock(&self.hooks.runs).remove(&self.secret);
    }
}

/// A holder that panics leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 32 random bytes of the system as text.
fn new_secret() -> std::io::Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nook_shell::Rules;
    use nook_test_support::{TempHome, TestRepo};

    use super::{Answer, Guard, Hooks, Message, Operation, RefWatch, SECRET, Said, log};
    use crate::environment::Environment;
    use crate::event::{Event, OperationRefused, SessionReported};
    use crate::logging::logged;
    use crate::store::Stores;
    use crate::store::fixture::{Fixture, created};
    use crate::task::{Task, TaskId};

    fn command(command: &str) -> Operation {
        Operation::Command {
            command: command.to_owned(),
        }
    }

    /// Lets the agent of `task` ask in the conversation `session` before it runs each command.
    /// What is forbidden by default is refused.
    fn hear(fixture: &Fixture, task: &Task, asks: &[(&str, &str)]) -> (Vec<Answer>, PathBuf) {
        let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        let (home, rules) = (TempHome::new(), Rules::default());
        let repo = TestRepo::init(home.path().join("repo"));
        let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
        let guard = Guard::new(rules, hooks.dir(), repo.path(), &environment, false).unwrap();
        let refs = RefWatch::default();
        let asking = { hooks.begin(&fixture.project, task, &logs, guard, refs) }.unwrap();
        let secret = &asking.variables()[SECRET];
        let answers = asks.iter().map(|&(session, text)| {
            let message = Message {
                session: Some(session.to_owned()),
                transcript: None,
                said: Said::Asks {
                    call: None,
                    operation: command(text),
                },
            };
            hooks.hear(secret, message).unwrap()
        });
        (answers.collect(), log::path(&logs))
    }

    #[test]
    fn a_refused_operation_and_each_new_id_of_the_conversation_are_events() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();

        let asks = [("a", "ls"), ("a", "git push"), ("b", "pwd")];
        let (answers, file) = hear(&fixture, &task, &asks);

        let [Answer::Allow, Answer::Refuse(refusal), Answer::Allow] = &answers[..] else {
            panic!("{answers:?}");
        };
        let events = store.events(task.id).unwrap().into_iter().skip(1);
        let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
        let reported = |session: &str| {
            Event::SessionReported(SessionReported {
                session: session.to_owned(),
            })
        };
        let refused = Event::OperationRefused(OperationRefused {
            operation: command("git push"),
            refusal: refusal.clone(),
        });
        assert_eq!(events, [reported("a"), refused, reported("b")]);
        let logged = log::read(&file).unwrap().operations.into_iter();
        let logged: Vec<_> = logged.map(|line| (line.operation, line.answer)).collect();
        let asked = asks.map(|(_, text)| command(text));
        assert_eq!(logged, asked.into_iter().zip(answers).collect::<Vec<_>>());
    }

    #[test]
    fn an_agent_goes_on_if_what_it_says_cannot_be_recorded_and_the_log_tells() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        // Nothing can be recorded about a task that is not in the store.
        let unknown = Task {
            id: TaskId::new(9).unwrap(),
            ..task
        };

        let ((answers, file), text) = logged(|| hear(&fixture, &unknown, &[("a", "ls")]));

        assert_eq!(answers, [Answer::Allow]);
        assert_eq!(log::read(&file).unwrap().operations.len(), 1);
        assert!(text.contains("could not keep what an agent said"), "{text}");
    }
}
