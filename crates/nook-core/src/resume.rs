//! Going on in the conversation that the agent of a task had last.
//!
//! A retry starts a new conversation, and a resumed task goes on in the last one. Only the agent
//! keeps what was said, in a file that it names through its hook. That record can be gone, for
//! example because the agent deletes old ones. So Nook looks for it when the user asks, again
//! just before the agent starts, and once more if the agent ends at once. A task whose
//! conversation is gone is no Error: the user is asked whether to retry it.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use nook_agent::Kind;
use rustix::fs::OFlags;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::config;
use crate::conversation;
use crate::error::describe;
use crate::event::{RecordedEvent, SessionReported, Verdict};
use crate::note::read_end;
use crate::requests::asked_now;
use crate::status::TaskDetails;
use crate::task::history::History;
use crate::task::{Task, TaskState};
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
    pub(crate) fn report(&mut self, agent: String, kind: Option<Kind>, reported: SessionReported) {
        self.last = Some(Conversation {
            agent,
            kind,
            session: reported.session,
            transcript: reported.transcript,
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
    (resume.check)(args, &conversation.session)?;
    let Some(record) = &conversation.transcript else {
        return Err("its agent never said where it keeps its last conversation".to_owned());
    };
    let gone = format!(
        "the record of its last conversation is gone: {}",
        record.display()
    );
    match is_remembered(record, resume.remembers) {
        Ok(true) => Ok(()),
        Ok(false) => Err(gone),
        Err(error) => Err(format!("{gone}: {error}")),
    }
}

/// Whether something was said in the conversation that is recorded at `path`.
fn is_remembered(path: &Path, remembers: fn(&[u8]) -> bool) -> io::Result<bool> {
    // The agent chose the path, and opening a pipe would wait for a writer.
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    for line in BufReader::new(file.take(RECORD_LIMIT)).split(b'\n') {
        if remembers(&line?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Why `agent`, which is about to start, cannot go on in `conversation` anymore, or `None` if it
/// can. It is the reason for the state of the task then.
pub(crate) async fn is_gone(
    conversation: &Conversation,
    agent: &config::Agent,
    talks: bool,
) -> Option<String> {
    let (conversation, agent) = (conversation.clone(), agent.clone());
    let checked = spawn_blocking(move || check(Some(&conversation), &agent, talks)).await;
    { checked.expect("reading a record does not panic").err() }.map(ask)
}

/// Like [`is_gone`] for an agent that has failed without a word to Nook, and whose log is in
/// `logs`, the directory of the run. It can also have printed that it does not know the
/// conversation.
pub(crate) async fn was_lost(
    conversation: &Conversation,
    agent: &config::Agent,
    talks: bool,
    logs: &Path,
) -> Option<String> {
    if let Some(reason) = is_gone(conversation, agent, talks).await {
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

/// Asks the user what to do about a task whose conversation is gone, and says `why` it is.
fn ask(why: String) -> String {
    why + "; retry the task in a new conversation?"
}

/// The error for a user who wanted to resume `task`, with `why` that is not possible and what
/// they can do instead.
pub(crate) fn refuse(task: &Task, why: &str) -> Error {
    let (id, retry) = (task.id, "in a new conversation");
    let instead = match task.state {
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
    Error::other(format!("task {id} cannot be resumed: {why}{instead}"))
}

/// Why `task` cannot be resumed now, or `None` if it can, with the settings of its last run.
pub(crate) fn why_not(task: &Task, history: &History) -> Option<String> {
    let checked = check_state(task.state).and_then(|()| {
        let agent =
            { history.agent_to_resume() }.ok_or("the settings of its agent are not known")?;
        check(history.conversation(), agent, history.was_created_to_talk())
    });
    checked.err()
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
}

/// What the agent is told that goes on in the run that `events` end in, or `None` if that run is
/// another one, or if the user says it on the terminal. `task` is the task that they belong to,
/// and `logs` its log directory.
///
/// The agent remembers what it was asked before. What happened after its last words is new to it.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<String> {
    let (start, details) = conversation::at_start(task, logs, events, |start| start.resumes)?;
    let retry = start.retry.as_ref()?;
    if retry.interactive && retry.prompt.is_none() {
        return None;
    }
    let mut text = format!(
        "You go on with task {}, which had stopped. What you changed is still here, in this \
         worktree and on the branch {}.\n",
        task.id, task.branch
    );
    let state = start.from.as_str().replace('_', " ");
    let mut parts = vec![(
        "Where the task stands",
        format!("{state}: {}", details.task.reason),
    )];
    if let Some(failed) = conversation::failed_gates(&details) {
        parts.push(("Gates that did not pass", failed));
    }
    if let Some(Verdict::Rejected { reason }) = { details.decision }.map(|it| it.verdict) {
        parts.push(("Why the user rejected it", reason));
    }
    for (heading, body) in parts {
        let _ = write!(text, "\n## {heading}\n\n{}\n", body.trim_end());
    }
    let now = retry.prompt.as_deref();
    Some(text + &asked_now(now.unwrap_or("Go on from where you stopped.")))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use nook_agent::Kind;
    use nook_test_support::TempHome;

    use super::{Conversation, check, check_state, refuse};
    use crate::config::Agent;
    use crate::config::event::samples::sample_config;
    use crate::spawn;
    use crate::store::fixture::{Fixture, created};
    use crate::task::{Task, TaskState};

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
                Some("codex"),
                "Nook cannot resume a conversation of Codex yet",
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
        }
    }
}
