//! Asking an agent how much of its plan is used.
//!
//! What it is asked, and what its answer means, is up to the adapter of its kind.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use nook_agent::{Dialog, Kind, Step, UsageQuery};
use nook_protocol::text::{plain, short_line};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::{Finding, Report};
use crate::Error;
use crate::run::account::{AccountKey, Accounts, InUse, decided_by, is_program_of};
use crate::system::environment::Environment;
use crate::system::error::{describe, describe_exit};
use crate::system::paths::NookDir;
use crate::system::spawn::spawn;
use crate::system::supervisor::{KillOnDrop, ProcessGroup};

/// How long an answer may take. It usually takes 2 to 5 seconds, but more than 40 on a
/// busy machine. Nobody waits for it in front of the screen.
const TIMEOUT: Duration = Duration::from_mins(2);

/// How long an agent that has answered in a [`Dialog`] may take to end by itself. It may be
/// writing something down, such as a new login, which a kill would cut off.
const GOODBYE: Duration = Duration::from_secs(10);

/// The most bytes that are read of each output.
const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// Asks the first agent of a kind that the user has, with one of its accounts.
#[derive(Debug, Clone)]
pub(crate) struct Asker {
    pub(crate) nook: NookDir,
    pub(crate) accounts: Accounts,
}

impl Asker {
    /// Finds out the usage of `account`, and calls `begins` if there is an agent to ask. If this
    /// is dropped, what it started is killed.
    pub(crate) async fn ask(
        &self,
        account: impl Into<AccountKey>,
        begins: impl FnOnce(),
    ) -> Finding {
        self.ask_within(TIMEOUT, account.into(), begins).await
    }

    async fn ask_within(&self, limit: Duration, key: AccountKey, begins: impl FnOnce()) -> Finding {
        let (kind, accounts) = (key.kind, self.accounts.clone());
        let found = spawn_blocking(move || find(key, &accounts)).await;
        let result = match found {
            Ok(Ok(None)) => return Finding::NotUsed,
            Ok(Ok(Some((question, _in_use)))) => {
                begins();
                question.ask(self.nook.root(), limit).await
            }
            Ok(Err(error)) => Err(describe(&error)),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(report) => Finding::Reported(report),
            Err(reason) => {
                tracing::info!(kind = kind.name(), reason, "the usage is unavailable");
                Finding::Unavailable {
                    reason,
                    earlier: None,
                }
            }
        }
    }
}

/// The question for the first agent with the account `key` in any project. An account of Nook is
/// asked in a project in which nothing else decides about the login, if there is one, and there
/// rather through the program of the kind than through a script that may choose the login itself.
fn find(key: AccountKey, accounts: &Accounts) -> Result<Option<(Question, InUse)>, Error> {
    let AccountKey { kind, id } = key;
    let mut best = None;
    for program in accounts.programs(kind)? {
        let is_decided = id.is_some() && decided_by(kind, &program.environment).is_some();
        let is_script = id.is_some() && !is_program_of(kind, &program.command);
        let doubts = (is_decided, is_script);
        if best.as_ref().is_none_or(|(least, _)| doubts < *least) {
            best = Some((doubts, program));
        }
        if doubts == (false, false) {
            break;
        }
    }
    let Some((_, program)) = best else {
        return Ok(None);
    };
    let in_use = accounts.begin_question(kind, id, &program.environment)?;
    let environment = program.environment.with_overrides(&in_use.variables);
    let question = Question::to(program.command, kind, environment);
    Ok(question.map(|question| (question, in_use)))
}

/// What an agent is asked.
#[derive(Debug)]
struct Question {
    /// What people call the agent.
    title: &'static str,
    program: String,
    /// The environment that the agent gets for a task.
    environment: Environment,
    query: UsageQuery,
}

impl Question {
    /// The question to `program`, if agents of its `kind` can tell their usage.
    fn to(program: String, kind: Kind, environment: Environment) -> Option<Self> {
        Some(Self {
            title: kind.title(),
            program,
            environment,
            query: kind.usage()?,
        })
    }

    /// Runs the agent in `dir` and reads its answer, or says why there is none. No process
    /// of it is left then.
    async fn ask(&self, dir: &Path, limit: Duration) -> Result<Report, String> {
        let Self { title, program, .. } = self;
        let mut command = std::process::Command::new(program);
        let dialog = self.query.dialog;
        self.environment
            .apply_alone(&mut command)
            .args(self.query.args)
            .envs(self.query.env.iter().copied())
            .current_dir(dir)
            .stdin(dialog.map_or_else(Stdio::null, |_| Stdio::piped()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = Command::from(command);
        command.process_group(0).kill_on_drop(true);
        let mut child = spawn(&mut command)
            .map_err(|error| format!("{program} could not be started: {error}"))?;
        let group = child
            .id()
            .and_then(ProcessGroup::orphan)
            .map(KillOnDrop::new);
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let stdin = child.stdin.take();
        let ended = timeout(limit, async {
            let stdout = async {
                match (dialog, stdin, stdout) {
                    (Some(dialog), Some(stdin), Some(stdout)) => {
                        converse(dialog, stdin, stdout).await
                    }
                    (_, _, stdout) => Ok(read_all(stdout).await?),
                }
            };
            let stderr = async { Ok(read_all(stderr).await?) };
            let (stdout, stderr) = tokio::try_join!(stdout, stderr)?;
            Ok((child.wait().await?, stdout, stderr))
        })
        .await;
        if let Ok(Err(Early::Answered(_))) = ended {
            // It ends with its input, which is closed now. If it does not, it is killed below.
            let _ = timeout(GOODBYE, child.wait()).await;
        }
        // Without this, nobody would reap a process that timed out.
        drop(child);
        if let Some(group) = group
            && let Err(error) = group.kill().await
        {
            tracing::warn!(%error, "could not stop the agent that was asked for its usage");
        }
        match ended {
            Ok(Ok((status, stdout, _))) if status.success() => (self.query.read)(&stdout),
            Ok(Ok((status, _, stderr))) => Err(failure(title, status, &stderr)),
            Ok(Err(Early::Answered(stdout))) => (self.query.read)(&stdout),
            Ok(Err(Early::Failed(error))) => {
                Err(format!("The answer of {title} could not be read: {error}"))
            }
            Err(_) => Err(format!("{title} did not answer within {limit:?}.")),
        }
    }
}

/// Why nobody listens until an agent ends.
#[derive(Debug)]
enum Early {
    /// It has said all that it was asked for, which is this.
    Answered(Vec<u8>),
    Failed(std::io::Error),
}

impl From<std::io::Error> for Early {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Talks with an agent as `dialog` says. Returns what it has printed if it ends before the
/// dialog does.
async fn converse(
    dialog: Dialog,
    mut stdin: ChildStdin,
    stdout: impl AsyncRead + Unpin,
) -> Result<Vec<u8>, Early> {
    let mut stdout = BufReader::new(stdout.take(OUTPUT_LIMIT));
    let mut output = Vec::new();
    let mut text = Some(dialog.opening);
    loop {
        if let Some(text) = text.take() {
            // It fails if the agent has ended. Its output and exit code say why.
            let _ = stdin.write_all(text.as_bytes()).await;
        }
        let start = output.len();
        if stdout.read_until(b'\n', &mut output).await? == 0 {
            return Ok(output);
        }
        match (dialog.next)(&output[start..]) {
            Step::Wait => {}
            Step::Say(next) => text = Some(next),
            Step::End => return Err(Early::Answered(output)),
        }
    }
}

async fn read_all(output: Option<impl AsyncRead + Unpin>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(output) = output {
        output.take(OUTPUT_LIMIT).read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

/// Why the agent failed, with the last line that it printed about it.
fn failure(title: &str, status: ExitStatus, stderr: &[u8]) -> String {
    let stderr = plain(&String::from_utf8_lossy(stderr));
    let last = stderr
        .lines()
        .rev()
        .map(short_line)
        .find(|line| !line.is_empty());
    let ended = describe_exit(status);
    match last {
        Some(last) => format!("{title} {ended}: {last}"),
        None => format!("{title} {ended}."),
    }
}

#[cfg(test)]
mod tests;
