//! Going on in the conversation that the agent of a task had last.
//!
//! A retry starts a new conversation, and a resumed task goes on in the last one. Only the agent
//! keeps what was said, in a file that it names through its hook, or that Nook finds with the ID
//! that the agent printed ([`printed`]). That record can be gone, for
//! example because the agent deletes old ones. So Nook looks for it when the user asks, again
//! just before the agent starts, and once more if the agent ends at once. A task whose
//! conversation is gone is no Error: the user is asked whether to retry it. If a variable decides
//! about the login, the conversation can still be there. If it is, they are also told that it goes
//! on without that ([`in_the_way`]).

pub(crate) mod in_the_way;
pub(crate) mod printed;
pub(crate) mod record;
pub(crate) mod undelivered;

use std::fmt::Write as _;
use std::io::{self, BufReader, ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use nook_agent::{Kind, Resume};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::account::{Accounts, Obstacle};
use crate::config::{self, Config};
use crate::conversation::{self, BeforeRun};
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{AccountUsed, RecordedEvent, SessionReported, Verdict};
use crate::note::read_end;
use crate::requests::asked_now;
use crate::resume::in_the_way::{ask_about, why_not};
use crate::resume::record::Mark;
use crate::status::TaskDetails;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;

/// How much of a record Nook reads until something was said in it. The first message can have
/// pictures.
const RECORD_LIMIT: u64 = 1 << 24;

/// How much of the end of what an agent printed Nook reads.
const PRINTED_LIMIT: usize = 1 << 14;

/// A conversation of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The name of the agent.
    pub(crate) agent: String,
    /// The kind that it had then.
    pub(crate) kind: Option<Kind>,
    /// The ID.
    pub(crate) session: String,
    /// The file in which the agent keeps it, if it named one.
    pub(crate) transcript: Option<PathBuf>,
    /// The account in which it began. No other one can go on in it. `None` for the one that every
    /// agent finds by itself.
    pub(crate) account: Option<AccountUsed>,
}

/// The conversations in the runs of a task, as far as one of them can go on.
#[derive(Debug, Default)]
pub(crate) struct Conversations {
    /// That of the last run whose agent started, if its ID is known.
    last: Option<Conversation>,
    /// The last one before that run.
    before: Option<Conversation>,
}

impl Conversations {
    /// An agent starts, which goes on in the last conversation if it `resumes`.
    pub(crate) fn begin(&mut self, resumes: bool) {
        self.before.clone_from(&self.last);
        if !resumes {
            self.last = None;
        }
    }

    /// The `agent` said which conversation it has.
    pub(crate) fn report(
        &mut self,
        agent: String,
        kind: Option<Kind>,
        account: Option<AccountUsed>,
        reported: SessionReported,
    ) {
        self.last = Some(Conversation {
            agent,
            kind,
            session: reported.session,
            transcript: reported.transcript,
            account,
        });
    }

    /// Nothing happened in the last one, so the one before it counts again.
    pub(crate) fn go_back(&mut self) {
        self.last = self.before.take();
    }

    pub(crate) fn last(&self) -> Option<&Conversation> {
        self.last.as_ref()
    }
}

/// Fails, with the reason, unless a task in this state can be resumed.
pub(crate) fn check_state(state: TaskState) -> Result<(), String> {
    let why = match state {
        TaskState::NeedsReview
        | TaskState::Passed
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Dropped => return Ok(()),
        TaskState::Waiting | TaskState::Queued => "its agent has not started yet",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => "it has not stopped",
        TaskState::Cleaned | TaskState::Merged => "it is closed",
    };
    Err(why.to_owned())
}

/// Fails, with the reason, unless `agent` can go on in `conversation` now. `talks` says whether
/// the user talks to it on a terminal. This reads the record.
pub(crate) fn check(
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<(), String> {
    match look_for(conversation, agent, talks) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(format!(
            "the record of its last conversation cannot be read: {error}"
        )),
        Err(why) => Err(why),
    }
}

/// Whether the agent of the task with `history` can neither go on in its last conversation now nor
/// later, because of its account, its agent, or its record, unless a person changes the settings.
/// An error that says nothing about them can be over in a moment. `talks` says whether the user
/// talks to the agent.
pub(crate) fn can_never_go_on(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> bool {
    why_never(history, accounts, config, talks).is_some()
}

/// Like [`can_never_go_on`], but why that is so, or `None` if it is not.
pub(crate) fn why_never(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> Option<String> {
    let conversation = history.conversation();
    // First, because the record is in the home of the account.
    let obstacle = accounts.check(conversation, &config.env).err();
    if let Some(Obstacle::Now(_)) = obstacle {
        return None;
    }
    let agent = match agent_of(history, config) {
        Ok(agent) => agent,
        Err(error) => return Some(describe(&error)),
    };
    match obstacle {
        Some(obstacle) => Some(why_not(obstacle, conversation, agent, talks)),
        None => look_for(conversation, agent, talks).err(),
    }
}

/// Like [`check`], but an error that says nothing about the record itself, such as too many open
/// files, is the inner one.
fn look_for(
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<io::Result<()>, String> {
    let name = &agent.name;
    let Some(kind) = agent.kind else {
        return Err(format!(
            "the agent {name} has no `kind`, so Nook does not know how to resume it"
        ));
    };
    let Some(resume) = kind.resume() else {
        let title = kind.title();
        return Err(format!("Nook cannot resume a conversation of {title} yet"));
    };
    let Some(conversation) = conversation else {
        return Err("the ID of its last conversation is not known".to_owned());
    };
    if conversation.kind != agent.kind {
        return Err(format!(
            "the agent {name} has another `kind` than in its last conversation"
        ));
    }
    let args = if talks {
        agent.interactive_args().map_err(|error| describe(&error))?
    } else {
        &agent.args
    };
    (resume.check)(args, agent.sandbox.as_ref(), &conversation.session)?;
    let Some(record) = &conversation.transcript else {
        return Err("its agent never said where it keeps its last conversation".to_owned());
    };
    let gone = format!(
        "the record of its last conversation is gone: {}",
        record.display()
    );
    match is_remembered(record, &conversation.session, resume) {
        Ok(true) => Ok(Ok(())),
        Ok(false) => Err(gone),
        Err(error) => match error.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => Err(format!("{gone}: {error}")),
            _ => Ok(Err(error)),
        },
    }
}

/// Whether the agent that `resume` is about can go on with the record of `session` at `path`.
fn is_remembered(path: &Path, session: &str, resume: Resume) -> io::Result<bool> {
    let Some(file) = record::open(path)? else {
        return Ok(false);
    };
    (resume.remembers)(session, &mut BufReader::new(file.take(RECORD_LIMIT)))
}

/// Why `agent`, which is about to start in `environment`, cannot go on in `conversation` anymore,
/// or `None` if it can or if the record cannot be read now: the agent then finds out itself. It is
/// the reason for the state of the task then.
pub(crate) async fn is_gone(
    conversation: &Conversation,
    agent: &config::Agent,
    accounts: &Accounts,
    environment: &Environment,
    talks: bool,
) -> Option<String> {
    let (conversation, agent) = (conversation.clone(), agent.clone());
    let (accounts, environment) = (accounts.clone(), environment.clone());
    let looked = spawn_blocking(move || {
        // First, because the record is in the home of the account.
        let obstacle = accounts.lasting(&conversation, &environment);
        if let Some(asks) = obstacle.and_then(|it| ask_about(it, &conversation, &agent, talks)) {
            return Err(asks);
        }
        look_for(Some(&conversation), &agent, talks).map_err(ask)
    });
    let looked = looked.await;
    let looked = looked.expect("reading a record does not panic");
    if let Ok(Err(error)) = &looked {
        tracing::warn!(%error, "could not look for the record of a conversation");
    }
    looked.err()
}

/// Like [`is_gone`] for an agent that has failed without a word to Nook, and whose log is in
/// `logs`, the directory of the run. It can also have printed that it does not know the
/// conversation.
pub(crate) async fn was_lost(
    conversation: &Conversation,
    agent: &config::Agent,
    accounts: &Accounts,
    environment: &Environment,
    talks: bool,
    logs: &Path,
) -> Option<String> {
    let is_gone = is_gone(conversation, agent, accounts, environment, talks);
    if let Some(reason) = is_gone.await {
        return Some(reason);
    }
    let kind = conversation.kind?;
    let (session, is_lost) = (conversation.session.clone(), kind.resume()?.is_lost);
    // On a terminal, all of it is in the first.
    let logs = [task_log::agent_stdout(logs), task_log::agent_stderr(logs)];
    let says_so = spawn_blocking(move || {
        logs.iter().any(|log| {
            read_end(log, PRINTED_LIMIT).is_ok_and(|(printed, _)| is_lost(&session, &printed))
        })
    });
    let says_so = says_so.await.expect("reading a log does not panic");
    let title = kind.title();
    says_so.then(|| {
        ask(format!(
            "{title} does not know its last conversation anymore"
        ))
    })
}

/// Where the record of `conversation` ends, just before an agent goes on in it. `None` if it
/// cannot be read, so that nobody can tell later what the agent added.
pub(crate) async fn mark(conversation: &Conversation) -> Option<Mark> {
    let path = conversation.transcript.clone()?;
    let marked = spawn_blocking(move || Mark::at_end_of(&path).map_err(|error| (path, error)));
    let marked = marked.await.expect("reading a record does not panic");
    marked
        .inspect_err(|(path, error)| {
            tracing::warn!(path = %path.display(), %error, "could not look where a record ends");
        })
        .ok()
}

/// Asks the user what to do about a task whose conversation is gone, and says `why` it is.
pub(crate) fn ask(why: String) -> String {
    why + "; retry the task in a new conversation?"
}

/// The error for a user who wanted to resume `task`, with `why` that is not possible and what
/// they can do instead.
pub(crate) fn refuse(task: &Task, why: &str) -> Error {
    Error::other(refusal(task.id, task.state, why))
}

/// What the user is told who wanted to resume the task `id` in `state`, see [`refuse`].
fn refusal(id: TaskId, state: TaskState, why: &str) -> String {
    let retry = "in a new conversation";
    let instead = match state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => {
            format!("; `nook task retry {id}` runs its agent {retry}")
        }
        TaskState::NeedsReview => {
            format!("; to run its agent {retry}, reject it and then use `nook task retry {id}`")
        }
        TaskState::Passed => {
            format!("; talk about it in the terminal UI to start an agent {retry}")
        }
        _ => String::new(),
    };
    format!("task {id} cannot be resumed: {why}{instead}")
}

/// What a resume of a task does if the user writes nothing for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfResumed {
    /// The name of the agent that has the conversation, which is not always that of the last run.
    pub agent: String,
    /// Whether the user talks to it on a terminal.
    pub talks: bool,
    /// What the user wrote last, if no agent got it yet. The agent gets it then.
    pub prompt: Option<String>,
}

impl IfResumed {
    /// What it does for the task with `history`, if `agent` goes on. `talks` says whether the user
    /// talks to it.
    pub(crate) fn of(history: &History, agent: &config::Agent, talks: bool) -> Self {
        let left = { history.undelivered.last() }.filter(|_| agent.takes_prompt(talks));
        Self {
            agent: agent.name.clone(),
            talks,
            prompt: left.map(str::to_owned),
        }
    }
}

/// The agent in `config` that goes on in the last conversation of the task with `history`, or that
/// of its last run if it had none.
pub(crate) fn agent_of<'a>(
    history: &History,
    config: &'a Config,
) -> Result<&'a config::Agent, Error> {
    let name = history.conversation().map(|it| it.agent.as_str());
    config.agent(name.or(history.agent()))
}

/// What a resume of `task` does now. `config` reads the present settings, which a resume uses too,
/// so that a user who corrected them can go on. It is called only if the state of the task allows a
/// resume.
///
/// # Errors
///
/// Fails, with the reason, if it cannot be resumed.
pub(crate) fn if_resumed(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: impl FnOnce() -> Result<Config, Error>,
) -> Result<IfResumed, String> {
    check_state(task.state)?;
    let config = config().map_err(|error| describe(&error))?;
    let agent = agent_of(history, &config).map_err(|error| describe(&error))?;
    let talks = history.was_created_to_talk();
    // First, because the record is in the home of the account.
    let checked = accounts.check(history.conversation(), &config.env);
    checked.map_err(|obstacle| why_not(obstacle, history.conversation(), agent, talks))?;
    check(history.conversation(), agent, talks)?;
    Ok(IfResumed::of(history, agent, talks))
}

impl TaskDetails {
    /// Whether the task can be resumed now, and why if it cannot, for people. `None` if tasks in
    /// its state never can.
    #[must_use]
    pub fn about_resume(&self) -> Option<String> {
        check_state(self.task.state).ok()?;
        let why_not = self.cannot_resume.as_ref();
        Some(why_not.map_or_else(|| "yes".to_owned(), |why| format!("no, {why}")))
    }

    /// Why the task cannot be resumed now, and what the user can do instead, in the words with
    /// which the daemon refuses it. `None` if it can. The commands in it that are not from
    /// `cannot_resume` are for the machine of the daemon.
    #[must_use]
    pub fn refusal_to_resume(&self) -> Option<String> {
        let why = self.cannot_resume.as_ref()?;
        Some(refusal(self.task.id, self.task.state, why))
    }
}

/// What the agent is told that goes on in the run that `events` end in, or `None` if that run is
/// another one, or if the user says it on the terminal. `task` is the task that they belong to,
/// and `logs` its log directory.
///
/// The agent remembers what it was asked before. What happened after its last words is new to it.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<String> {
    let BeforeRun {
        start,
        stands,
        details,
        mut undelivered,
        ..
    } = conversation::at_start(task, logs, events, |start| start.resumes)?;
    let retry = start.retry.as_ref()?;
    if retry.interactive && retry.prompt.is_none() {
        return None;
    }
    let mut text = format!(
        "You go on with task {}, which had stopped. What you changed is still here, in this \
         worktree and on the branch {}.\n",
        task.id, task.branch
    );
    let mut parts = vec![("Where the task stands", stands)];
    if let Some(failed) = conversation::failed_gates(&details) {
        parts.push(("Gates that did not pass", failed));
    }
    if let Some(Verdict::Rejected { reason }) = { details.decision }.map(|it| it.verdict) {
        parts.push(("Why the user rejected it", reason));
    }
    // It is what they ask for now.
    undelivered.pop_if(|last| retry.prompt.as_ref() == Some(last));
    let undelivered = undelivered.into_iter();
    parts.extend(undelivered.map(|asked| ("What the user asked for since you stopped", asked)));
    for (heading, body) in parts {
        let _ = write!(text, "\n## {heading}\n\n{}\n", body.trim_end());
    }
    let now = retry.prompt.as_deref();
    Some(text + &asked_now(now.unwrap_or("Go on from where you stopped.")))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::process::Command;

    use nook_agent::Kind;
    use nook_test_support::TempHome;

    use super::{Conversation, check, check_state, is_gone, opening, refuse};
    use crate::account::Accounts;
    use crate::config::Agent;
    use crate::config::event::samples::sample_config;
    use crate::environment::Environment;
    use crate::event::{
        AccountUsed, AgentPrompted, Event, ProcessGroupStarted, Retry, StateChanged,
    };
    use crate::paths::NookDir;
    use crate::pull_request::event::samples::{sample_pull_request, sample_status};
    use crate::resume::in_the_way::stopped_by_account;
    use crate::status::describe;
    use crate::store::fixture::{Fixture, created, recorded};
    use crate::task::history::History;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;
    use crate::{conversation, spawn};

    const SAID: &str = "{\"type\":\"summary\"}\n{\"type\":\"user\"}\n";

    fn agent(kind: Option<&str>) -> Agent {
        Agent {
            kind: kind.map(|kind| kind.parse::<Kind>().unwrap()),
            ..sample_config().agents.remove(0)
        }
    }

    fn conversation(record: Option<&Path>) -> Conversation {
        Conversation {
            agent: "plain".to_owned(),
            kind: agent(Some("claude-code")).kind,
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: record.map(Path::to_owned),
            account: None,
        }
    }

    #[test]
    fn a_conversation_goes_on_only_if_its_record_has_something_that_was_said() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        let checked = || {
            let agent = agent(Some("claude-code"));
            check(Some(&conversation(Some(&record))), &agent, false)
        };
        let gone = format!(
            "the record of its last conversation is gone: {}",
            record.display()
        );

        let missing = checked().unwrap_err();
        assert!(missing.starts_with(&format!("{gone}: ")), "{missing}");
        for (text, expected) in [
            (SAID, Ok(())),
            ("{\"type\":\"summary\"}\n", Err(gone.clone())),
            ("", Err(gone.clone())),
        ] {
            fs::write(&record, text).unwrap();
            assert_eq!(checked(), expected, "{text}");
        }
        // The first message can be long.
        let long = format!(
            "{{\"type\":\"user\",\"text\":\"{}\"}}\n",
            "x".repeat(1 << 21)
        );
        fs::write(&record, long).unwrap();
        assert_eq!(checked(), Ok(()));

        fs::remove_file(&record).unwrap();
        fs::create_dir(&record).unwrap();
        assert_eq!(checked(), Err(gone.clone()));
        fs::remove_dir(&record).unwrap();
        let made = spawn::output(Command::new("mkfifo").arg(&record)).unwrap();
        assert!(made.status.success());
        assert_eq!(checked(), Err(gone));
    }

    #[tokio::test]
    async fn a_record_that_cannot_be_read_now_is_not_gone() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        let agent = agent(Some("claude-code"));
        // A link to itself is an error for everyone, also for root.
        symlink(&record, &record).unwrap();
        let known = conversation(Some(&record));
        let error = check(Some(&known), &agent, false).unwrap_err();
        let says = "the record of its last conversation cannot be read: ";
        assert!(error.starts_with(says), "{error}");
        let accounts = accounts(&home);
        let here = Environment::default();
        let is_gone = async |it: &Conversation| is_gone(it, &agent, &accounts, &here, false).await;
        assert_eq!(is_gone(&known).await, None);

        fs::remove_file(&record).unwrap();
        let gone = is_gone(&known).await.unwrap();
        assert!(gone.contains("conversation is gone: "), "{gone}");
        fs::write(&record, SAID).unwrap();
        assert_eq!(is_gone(&known).await, None);
        let below = conversation(Some(&record.join("below")));
        let gone = is_gone(&below).await.unwrap();
        assert!(gone.contains("conversation is gone: "), "{gone}");
    }

    fn accounts(home: &TempHome) -> Accounts {
        Accounts::new(NookDir::new(home.nook_dir()), Environment::default())
    }

    #[tokio::test]
    async fn a_conversation_that_its_account_does_not_let_go_on_is_gone_for_that_reason() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        let agent = agent(Some("claude-code"));
        let known = Conversation {
            account: Some(AccountUsed {
                id: "0000000a".to_owned().try_into().unwrap(),
                name: "work".parse().unwrap(),
            }),
            ..conversation(Some(&record))
        };
        let accounts = accounts(&home);
        let here = Environment::default();
        let is_gone = async || is_gone(&known, &agent, &accounts, &here, false).await;

        // Also if the record is gone with it.
        let why = "its last conversation began in the account \"work\", which was removed; retry \
                   the task in a new conversation?";
        assert_eq!(is_gone().await.as_deref(), Some(why));

        fs::write(&record, SAID).unwrap();
        let file = NookDir::new(home.nook_dir()).accounts_file();
        fs::create_dir_all(home.nook_dir()).unwrap();
        // Nobody knows now whether it is there, so the start of the agent says why.
        fs::write(&file, "account = 7").unwrap();
        assert_eq!(is_gone().await, None);
        let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
        fs::write(&file, there).unwrap();
        assert_eq!(is_gone().await, None);

        // The variable can have come while the task waited.
        let decided = Environment::from_iter([("ANTHROPIC_API_KEY", "key")]);
        let why = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment decides \
                   about the login; the conversation is still there: remove the variable and \
                   resume the task again, or retry it in a new conversation";
        for talks in [false, true] {
            let gone = super::is_gone(&known, &agent, &accounts, &decided, talks).await;
            assert_eq!(gone.as_deref(), Some(why), "{talks}");
            // The same for an agent that waited in vain for its account.
            let stopped = stopped_by_account(&known, &agent, &accounts, &decided, talks).await;
            assert_eq!(stopped, gone, "{talks}");
        }
        // To remove the variable would help nobody then.
        fs::remove_file(&record).unwrap();
        let gone = super::is_gone(&known, &agent, &accounts, &decided, false).await;
        let why = gone.as_deref().unwrap();
        assert!(why.starts_with("the record of its last conversation is gone: "));
        assert!(why.ends_with("; retry the task in a new conversation?"));
        let stopped = stopped_by_account(&known, &agent, &accounts, &decided, false).await;
        assert_eq!(stopped, gone);
        assert_eq!(
            stopped_by_account(&known, &agent, &accounts, &here, false).await,
            None
        );
    }

    #[test]
    fn the_user_of_an_interactive_task_can_say_it_on_the_terminal() {
        let mut change =
            StateChanged::new(TaskState::Failed, Trigger::Resume, "test".to_owned()).unwrap();
        let task = Fixture::new().open().create_task(|_| created("nook/1"));
        let (task, logs) = (task.unwrap(), TempHome::new());
        for (interactive, prompt, is_told) in [
            (true, None, false),
            (true, Some("a"), true),
            (false, None, true),
        ] {
            change.retry = Some(Retry {
                prompt: prompt.map(str::to_owned),
                agent: "plain".to_owned(),
                interactive,
                fix: Vec::new(),
            });
            let events = vec![
                Event::TaskCreated(created("nook/1")),
                Event::StateChanged(change.clone()),
            ];
            let told = opening(&task, logs.path(), &recorded(events));
            assert_eq!(told.is_some(), is_told, "{interactive}, {prompt:?}");
        }
    }

    /// What the agent is told in a run that starts with `trigger` and `prompt`, after the user
    /// wrote each of `lost` for a resume whose conversation was gone, or nothing if it is empty.
    /// The task began with "First".
    fn told(lost: &[&str], trigger: Trigger, prompt: Option<&str>) -> String {
        let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        let begin = |trigger, prompt: Option<&str>| {
            let mut change = step(TaskState::Failed, trigger);
            change.retry = Some(Retry {
                prompt: prompt.map(str::to_owned),
                agent: "plain".to_owned(),
                interactive: trigger == Trigger::Talk,
                fix: Vec::new(),
            });
            Event::StateChanged(change)
        };
        let mut first = created("nook/1");
        first.prompt = Some("First".to_owned());
        let mut events = vec![
            Event::TaskCreated(first),
            Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
            Event::AgentPrompted(AgentPrompted {
                agent: "plain".to_owned(),
                prompt: "First".to_owned(),
                anew_because: None,
            }),
            Event::ProcessGroupStarted(ProcessGroupStarted {
                pgid: 7,
                boot_id: "b007".to_owned(),
                beside: None,
            }),
            Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
        ];
        for prompt in lost {
            events.push(begin(
                Trigger::Resume,
                Some(*prompt).filter(|it| !it.is_empty()),
            ));
            let gone = step(TaskState::Preparing, Trigger::ConversationGone);
            events.push(Event::StateChanged(gone));
        }
        events.push(begin(trigger, prompt));
        let task = Fixture::new().open().create_task(|_| created("nook/1"));
        let (task, logs) = (task.unwrap(), TempHome::new());
        let opening = match trigger {
            Trigger::Talk => conversation::opening,
            _ => opening,
        };
        opening(&task, logs.path(), &recorded(events)).unwrap()
    }

    #[test]
    fn the_next_agent_gets_everything_that_the_user_wrote_and_no_agent_got() {
        let since = "\n## What the user asked for since you stopped\n\n";
        let now = "\n## What the user asks for now\n\n";
        let resumed = |lost: &[&str], prompt| told(lost, Trigger::Resume, prompt);
        let two = format!("{since}a\n{now}b");
        for (lost, prompt) in [(&["a"][..], "b"), (&["a", "b"], "b")] {
            let text = resumed(lost, Some(prompt));
            assert!(text.ends_with(&two), "{text}");
            assert_eq!(text.matches(since).count(), 1, "{text}");
        }
        let one = resumed(&["a"], Some("a"));
        assert!(one.ends_with(&format!("{now}a")), "{one}");
        // The agent remembers what it got.
        assert!(!one.contains(since) && !one.contains("First"), "{one}");

        let talk = told(&["a", "b", "c"], Trigger::Talk, Some("c"));
        let all = "\n## What the user asked for\n\nFirst\n\
                   \n## What the user asked for that no agent got yet\n\na\n\
                   \n## What the user asked for that no agent got yet\n\nb\n\
                   \n## What the user asked for last\n\nc\n";
        assert!(talk.contains(all), "{talk}");
        // The last resume had no text.
        let talk = told(&["a", ""], Trigger::Talk, Some("a"));
        assert!(
            talk.contains("\n## What the user asked for last\n\na\n"),
            "{talk}"
        );
        let talk = told(&["First"], Trigger::Talk, Some("First"));
        assert_eq!(talk.matches("First").count(), 1, "{talk}");
    }

    /// What the agent is told in a run that starts with `trigger`, after the task stopped with
    /// `stops`, each with its reason, and then its conversation could not go on `times` times.
    fn stands(
        stops: &[(TaskState, Trigger, &str)],
        times: usize,
        trigger: Trigger,
    ) -> Option<String> {
        let step = |from, trigger, reason: &str| {
            StateChanged::new(from, trigger, reason.to_owned()).unwrap()
        };
        let begin = |from, trigger| {
            let mut change = step(from, trigger, "the user wants it");
            change.retry = Some(Retry {
                prompt: Some("go on".to_owned()),
                agent: "plain".to_owned(),
                interactive: trigger == Trigger::Talk,
                fix: Vec::new(),
            });
            Event::StateChanged(change)
        };
        let mut events = vec![
            Event::TaskCreated(created("nook/1")),
            Event::PullRequestRecorded(sample_pull_request()),
            Event::PullRequestObserved(Box::new(sample_status())),
        ];
        let mut state = TaskState::Preparing;
        for (from, trigger, reason) in stops {
            let change = step(*from, *trigger, reason);
            state = change.to;
            events.push(Event::StateChanged(change));
        }
        for _ in 0..times {
            events.push(begin(state, Trigger::Resume));
            let why = "remove the variable and resume the task again";
            let gone = step(TaskState::Preparing, Trigger::ConversationGone, why);
            state = gone.to;
            events.push(Event::StateChanged(gone));
        }
        events.push(begin(state, trigger));
        let (events, logs) = (recorded(events), TempHome::new());
        let task = events.iter().fold(None, Task::after).unwrap();
        let opening = match trigger {
            Trigger::Talk => conversation::opening,
            _ => opening,
        };
        opening(&task, logs.path(), &events)
    }

    /// The task is not closed anymore, so its pull request matters again.
    #[test]
    fn an_agent_is_told_what_is_wrong_with_the_pull_request_of_a_task_that_was_dropped() {
        use Trigger::{AgentSucceeded, ChecksPassed, Drop, PreparationSucceeded, Talk};
        let passed = [
            (TaskState::Preparing, PreparationSucceeded, "ready"),
            (TaskState::Running, AgentSucceeded, "done"),
            (TaskState::Verifying, ChecksPassed, "fine"),
        ];
        let dropped = [&passed[..], &[(TaskState::Passed, Drop, "not now")]].concat();
        for times in [1, 2] {
            for (stops, says) in [
                (&passed[..], "passed: fine"),
                (&dropped, "dropped: not now"),
            ] {
                let told = stands(stops, times, Talk).unwrap();
                for part in [
                    &format!("\n## Where the task stands\n\n{says}\n"),
                    "run `git merge ba5e2`",
                    "Changes were requested by mika.",
                    "These checks on GitHub failed:\n\n- test",
                ] {
                    assert!(told.contains(part), "{part}: {told}");
                }
            }
        }
        // An agent that is resumed right after the drop is told of that.
        let told = stands(&dropped, 0, Trigger::Resume).unwrap();
        assert!(told.contains("\n\ndropped: not now\n"), "{told}");
    }

    #[test]
    fn that_a_conversation_could_not_go_on_is_not_where_the_task_stands() {
        use Trigger::{
            AgentFailed, AgentSucceeded, ChecksPassed, PreparationSucceeded, Reject, Resume,
            SignalsFound, Talk,
        };
        let begins = (TaskState::Preparing, PreparationSucceeded, "ready");
        let works = (TaskState::Running, AgentSucceeded, "done");
        let looked_at = (TaskState::Verifying, SignalsFound, "look");
        let failed = [begins, (TaskState::Running, AgentFailed, "exit code 3")];
        let passed = [begins, works, (TaskState::Verifying, ChecksPassed, "fine")];
        let review = [begins, works, looked_at];
        let rejected = (TaskState::NeedsReview, Reject, "Too long.");
        let rejected = [begins, works, looked_at, rejected];
        for (stops, says) in [
            (&failed[..], "error: exit code 3"),
            (&passed, "passed: fine"),
            (&review, "needs review: look"),
            (&rejected, "failed: Too long."),
        ] {
            for times in 0..3 {
                for trigger in [Resume, Talk] {
                    let told = stands(stops, times, trigger).unwrap();
                    let stands = format!("\n## Where the task stands\n\n{says}\n");
                    assert!(told.contains(&stands), "{times}, {trigger}: {told}");
                    assert!(!told.contains("variable"), "{times}, {trigger}: {told}");
                }
            }
        }
    }

    #[test]
    fn an_agent_that_cannot_go_on_says_why() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        fs::write(&record, SAID).unwrap();
        let (known, claude) = (conversation(Some(&record)), Some("claude-code"));
        let of_another_kind = Conversation {
            kind: agent(Some("codex")).kind,
            ..known.clone()
        };
        let says = |conversation, kind| check(conversation, &agent(kind), false).unwrap_err();
        for (conversation, kind, why) in [
            (Some(&known), None, "the agent plain has no `kind`"),
            (
                Some(&known),
                Some("opencode"),
                "Nook cannot resume a conversation of OpenCode yet",
            ),
            (None, claude, "the ID of its last conversation is not known"),
            (Some(&of_another_kind), claude, "has another `kind`"),
            (
                Some(&conversation(None)),
                claude,
                "its agent never said where it keeps",
            ),
        ] {
            let said = says(conversation, kind);
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn the_arguments_of_the_way_in_which_the_agent_runs_count() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        fs::write(&record, SAID).unwrap();
        let known = conversation(Some(&record));
        let continues = Some(vec!["--continue".to_owned()]);
        for (interactive_args, why) in [(continues, "--continue"), (None, "interactive_args")] {
            let agent = Agent {
                interactive_args,
                ..agent(Some("claude-code"))
            };
            assert_eq!(check(Some(&known), &agent, false), Ok(()));
            let error = check(Some(&known), &agent, true).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn a_refusal_offers_what_the_state_of_the_task_allows() {
        let task = Fixture::new().open().create_task(|_| created("nook/1"));
        let task = task.unwrap();
        for (state, offer) in [
            (TaskState::Failed, Some("; `nook task retry 1` runs")),
            (TaskState::Error, Some("; `nook task retry 1` runs")),
            (TaskState::Dropped, Some("; `nook task retry 1` runs")),
            (TaskState::NeedsReview, Some("reject it and then use")),
            (TaskState::Passed, Some("talk about it in the terminal UI")),
            (TaskState::Waiting, None),
            (TaskState::Queued, None),
            (TaskState::Preparing, None),
            (TaskState::Running, None),
            (TaskState::Verifying, None),
            (TaskState::Cleaned, None),
            (TaskState::Merged, None),
        ] {
            assert_eq!(check_state(state).is_ok(), offer.is_some(), "{state}");
            let task = Task {
                state,
                ..task.clone()
            };
            let error = refuse(&task, "why").to_string();
            assert!(error.starts_with("task 1 cannot be resumed: why"));
            match offer {
                Some(offer) => assert!(error.contains(offer), "{error}"),
                None => assert!(error.ends_with("why"), "{error}"),
            }

            // The terminal UI says the same before the user tries.
            let mut details = describe(task, Path::new("/logs"), History::default());
            assert_eq!(details.refusal_to_resume(), None);
            details.cannot_resume = Some("why".to_owned());
            assert_eq!(details.refusal_to_resume(), Some(error));
        }
    }
}
