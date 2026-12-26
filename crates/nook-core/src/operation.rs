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
pub use nook_agent::{Answer, Hook, Message, Operation, OperationEnd, Refusal, Said, Told};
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
pub(crate) use guard::{FileId, Guard, file_id};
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
        let ended = || Error::other("no agent that runs now has this secret");
        let asked = { lock(&self.runs).get(secret).cloned() }.ok_or_else(ended)?;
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
            return Err(ended());
        }
        let (line, answer) = match message.said {
            Said::Started | Said::Ends { .. } => return Ok(Answer::Allow),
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
/// records and shows it. Each adapter is stricter before it makes an argument of one.
fn is_id(session: &str) -> bool {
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
fn new_secret() -> io::Result<String> {
    Ok(STANDARD.encode(random::<32>()?))
}

/// A random UUID, of version 4.
pub(crate) fn new_uuid() -> io::Result<String> {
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
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use nook_shell::Rules;
    use nook_test_support::{SilentFile, TempHome, TestRepo};

    use super::{
        Answer, Asking, Guard, Hooks, Message, Operation, OperationEnd, RefWatch, SECRET, Said,
        guard, lock, log, new_uuid,
    };
    use crate::activity::Watch;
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
        let messages = asks.iter().map(|&(session, text)| Message {
            session: Some(session.to_owned()),
            transcript: None,
            said: Said::Asks {
                call: None,
                operation: command(text),
            },
        });
        tell(fixture, task, &Watch::default(), messages)
    }

    /// Lets the agent of `task`, at which `watch` looks, say these `messages`.
    fn tell(
        fixture: &Fixture,
        task: &Task,
        watch: &Watch,
        messages: impl IntoIterator<Item = Message>,
    ) -> (Vec<Answer>, PathBuf) {
        let (answers, file, _) = tell_in(None, fixture, task, watch, messages);
        (answers, file)
    }

    /// Like [`tell`], for an agent that starts in the conversation `known`. Also returns the file
    /// in which the agent keeps its conversation at the end.
    fn tell_in(
        known: Option<SessionReported>,
        fixture: &Fixture,
        task: &Task,
        watch: &Watch,
        messages: impl IntoIterator<Item = Message>,
    ) -> (Vec<Answer>, PathBuf, Option<PathBuf>) {
        let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
        let asking = begin(&hooks, fixture, task, watch);
        if let Some(known) = known {
            asking.starts_in(known);
        }
        let secret = &asking.variables()[SECRET];
        let answers = messages.into_iter();
        let answers = answers.map(|message| hooks.hear(secret, message).unwrap());
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        (answers.collect(), log::path(&logs), asking.transcript())
    }

    /// Lets the agent of `task` begin, at which `watch` looks.
    fn begin<'a>(hooks: &'a Hooks, fixture: &Fixture, task: &Task, watch: &Watch) -> Asking<'a> {
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        let (home, rules) = (TempHome::new(), Rules::default());
        let repo = TestRepo::init(home.path().join("repo"));
        let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
        let guard = Guard::new(rules, hooks.dir(), repo.path(), &environment, false).unwrap();
        let (refs, watch) = (RefWatch::default(), watch.clone());
        { hooks.begin(&fixture.project, task, &logs, guard, refs, watch) }.unwrap()
    }

    #[test]
    fn a_conversation_that_could_not_be_recorded_has_to_be_tried_again() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        // Nothing can be recorded about a task that is not in the store.
        let unknown = Task {
            id: TaskId::new(9).unwrap(),
            ..task.clone()
        };
        let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
        for (task, is_recorded) in [(task, true), (unknown, false)] {
            let asking = begin(&hooks, &fixture, &task, &Watch::default());
            let found = SessionReported {
                session: "a".to_owned(),
                transcript: Some("/a.jsonl".into()),
            };
            assert_eq!(asking.finds(found.clone()), is_recorded);
            // It is still news if the agent says it.
            let said = lock(&asking.run).take_conversation(Some(found.session), found.transcript);
            assert_eq!(said.is_none(), is_recorded);
        }
    }

    /// A network disk can stop answering while an agent works, and the user can still stop the task.
    #[test]
    fn a_run_ends_while_an_edit_of_its_agent_waits_for_a_disk_and_keeps_nothing_of_it() {
        let limit = Duration::from_secs(60);
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
        let asking = begin(&hooks, &fixture, &task, &Watch::default());
        let secret = asking.variables()[SECRET].clone();
        let (disk, silent) = (home.path().join("disk"), home.path().join("silent"));
        // It is refused once the disk answers.
        symlink(hooks.dir(), &disk).unwrap();
        let answers = SilentFile::new(silent.clone());

        thread::scope(|scope| {
            // Dropped first if something below fails, so that nothing waits any longer.
            let answers = answers;
            let ((asks, asked), (says, said)) = (channel(), channel());
            let (hooks, dir) = (&hooks, disk.clone());
            scope.spawn(move || {
                guard::disk::watch(move |path| {
                    if path == dir {
                        asks.send(()).unwrap();
                        let _ = fs::read(&silent);
                    }
                });
                let paths = vec![disk.join("nook.toml").display().to_string()];
                let edit = Message {
                    session: Some("a".to_owned()),
                    transcript: None,
                    said: Said::Asks {
                        call: None,
                        operation: Operation::Edit { paths },
                    },
                };
                says.send(hooks.hear(&secret, edit)).unwrap();
            });
            asked.recv_timeout(limit).expect("the disk is asked");

            // As at the end of an agent.
            let (ends, ended) = channel();
            scope.spawn(move || {
                let is_heard = asking.is_heard();
                drop(asking);
                ends.send(is_heard).unwrap();
            });
            let is_heard = ended.recv_timeout(limit);
            assert_eq!(is_heard, Ok(true), "the run can end");

            drop(answers);
            let answer = said.recv_timeout(limit).expect("the disk answers");
            answer.expect_err("the run is over");
        });

        let events = store.events(task.id).unwrap().into_iter().skip(1);
        let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
        assert!(
            matches!(&events[..], [Event::SessionReported(_)]),
            "{events:?}"
        );
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        assert_eq!(fs::read_to_string(log::path(&logs)).unwrap(), "");
    }

    #[test]
    fn an_operation_that_starts_or_ends_is_a_sign_of_the_agent_and_its_own_start_is_none() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        let asks = |text| Said::Asks {
            call: None,
            operation: command(text),
        };
        let ended = Said::Ended {
            call: "a".to_owned(),
            end: OperationEnd::Failed,
        };
        for (said, is_sign) in [
            (Said::Started, false),
            (asks("ls"), true),
            (asks("git push"), true),
            (ended, true),
        ] {
            let watch = Watch::default();
            watch.follow(logs.clone());
            let message = Message {
                session: None,
                transcript: None,
                said: said.clone(),
            };
            let (_, file) = tell(&fixture, &task, &watch, [message]);
            fs::write(logs.join("agent.stdout"), "").unwrap();

            // The same time as in the list, which has whole milliseconds.
            let millis = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_millis();
            let heard = watch.activity().unwrap().last_operation.map(millis);
            let listed = fs::read_to_string(file).unwrap();
            let listed = listed.lines().next().map(|line| {
                let line: serde_json::Value = serde_json::from_str(line).unwrap();
                u128::from(line["at_ms"].as_u64().unwrap())
            });
            assert_eq!(heard, listed, "{said:?}");
            assert_eq!(heard.is_some(), is_sign, "{said:?}");
        }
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
                transcript: None,
            })
        };
        let refused = Event::OperationRefused(OperationRefused {
            operation: command("git push"),
            refusal: refusal.clone(),
        });
        assert_eq!(events, [reported("a"), refused, reported("b")]);
        let logged = log::read(fs::File::open(&file).unwrap())
            .unwrap()
            .operations
            .into_iter();
        let logged: Vec<_> = logged.map(|line| (line.operation, line.answer)).collect();
        let asked = asks.map(|(_, text)| command(text));
        assert_eq!(logged, asked.into_iter().zip(answers).collect::<Vec<_>>());
    }

    #[test]
    fn each_new_file_of_a_conversation_is_an_event_and_does_not_count_for_another_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let says = [
            (None, Some("/x")),
            (Some("a"), None),
            (Some("a"), Some("/a")),
            (Some("a"), Some("/a")),
            (Some("a"), None),
            (None, None),
            (None, Some("/a2")),
            (Some("b"), None),
            (Some("c"), Some("/c")),
        ];

        let messages = says.map(|(session, transcript)| Message {
            session: session.map(str::to_owned),
            transcript: transcript.map(PathBuf::from),
            said: Said::Started,
        });
        tell(&fixture, &task, &Watch::default(), messages);

        let events = store.events(task.id).unwrap().into_iter().skip(1);
        let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
        let expected = [
            ("a", None),
            ("a", Some("/a")),
            ("a", Some("/a2")),
            ("b", None),
            ("c", Some("/c")),
        ];
        let expected = expected.map(|(session, transcript)| {
            Event::SessionReported(SessionReported {
                session: session.to_owned(),
                transcript: transcript.map(PathBuf::from),
            })
        });
        assert_eq!(events, expected);
    }

    #[test]
    fn an_agent_that_starts_in_a_known_conversation_reports_only_what_is_new() {
        let reported = |session: &str, transcript: &str| SessionReported {
            session: session.to_owned(),
            transcript: Some(transcript.into()),
        };
        let known = reported("a", "/a");
        for (says, expected) in [
            (vec![], None),
            (vec![known.clone()], None),
            (vec![reported("a", "/a2")], Some(reported("a", "/a2"))),
            (vec![reported("b", "/b")], Some(reported("b", "/b"))),
        ] {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let task = store.create_task(|_| created("nook/1")).unwrap();
            let messages = says.into_iter().map(|says| Message {
                session: Some(says.session),
                transcript: says.transcript,
                said: Said::Started,
            });

            let watch = Watch::default();
            let start = Some(known.clone());
            let (_, _, transcript) = tell_in(start, &fixture, &task, &watch, messages);

            let events = store.events(task.id).unwrap().into_iter().skip(1);
            let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
            let last = expected.clone().unwrap_or_else(|| known.clone());
            assert_eq!(transcript, last.transcript);
            let expected: Vec<Event> = expected.into_iter().map(Event::SessionReported).collect();
            assert_eq!(events, expected);
        }
    }

    #[test]
    fn only_what_looks_like_an_id_is_recorded_as_one() {
        let long = "a".repeat(128);
        let too_long = "a".repeat(129);
        for (session, is_id) in [
            ("ses_0a-B9", true),
            ("_", true),
            (&*long, true),
            (&*too_long, false),
            ("", false),
            ("--last", false),
            ("a b", false),
            ("a\u{1b}[2J", false),
            ("é", false),
        ] {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let task = store.create_task(|_| created("nook/1")).unwrap();
            let message = Message {
                session: Some(session.to_owned()),
                transcript: Some("/a".into()),
                said: Said::Started,
            };

            let watch = Watch::default();
            let (_, _, transcript) = tell_in(None, &fixture, &task, &watch, [message]);

            assert_eq!(transcript.is_some(), is_id, "{session}");
            let recorded = store.events(task.id).unwrap().len() - 1;
            assert_eq!(recorded, usize::from(is_id), "{session}");
        }
    }

    #[test]
    fn a_new_id_of_a_conversation_is_a_random_uuid() {
        let ids = [new_uuid().unwrap(), new_uuid().unwrap()];
        for id in &ids {
            let groups: Vec<&str> = id.split('-').collect();
            let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
            assert_eq!(lengths, [8, 4, 4, 4, 12], "{id}");
            let digits = groups.concat();
            assert!(digits.bytes().all(|it| it.is_ascii_hexdigit()), "{id}");
            assert!(groups[2].starts_with('4') && groups[3].starts_with('8'));
        }
        assert_ne!(ids[0], ids[1]);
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
        assert_eq!(
            log::read(fs::File::open(&file).unwrap())
                .unwrap()
                .operations
                .len(),
            1
        );
        assert!(text.contains("could not keep what an agent said"), "{text}");
    }
}
