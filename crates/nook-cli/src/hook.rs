//! `nook hook`: what an agent runs when it starts and before and after each of its operations,
//! see [`nook_core::operation`].

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use clap::Args;
use nook_client::{self as client, Attempt, unexpected};
use nook_core::config::Kind;
use nook_core::operation::{Answer, DIR, Hook, Refusal, SECRET, Said, Told};
use nook_core::paths::NookDir;
use nook_core::protocol::{Request, Response};

use crate::update::own_program;

/// Tell the daemon what the agent does, and ask whether it may do what it is about to do.
#[derive(Debug, Clone, Copy, Args)]
pub struct HookArgs {
    /// The kind of the agent.
    kind: Kind,
    /// How long the daemon may take. An agent stops waiting for a hook at some time too, and
    /// this has to be over before.
    #[arg(long, default_value_t = 5000)]
    limit_ms: u64,
    /// The agent is about to end. Nothing that goes wrong keeps it from that.
    #[arg(long)]
    at_end: bool,
    /// A person has sent the agent a message, which it gets with a text of the daemon. Nothing that
    /// goes wrong keeps the message from it.
    #[arg(long)]
    at_prompt: bool,
}

/// Tells the agent the answer of the daemon, or a refusal if there is none in time.
///
/// An error of this function has to block the operation as well, which is up to the settings
/// that the adapter gives the agent. If the agent asks nothing, there is nothing to refuse,
/// and what went wrong is always an error.
pub fn run(args: &HookArgs) -> anyhow::Result<ExitCode> {
    let hook = args.kind.hook();
    let hook = hook.with_context(|| format!("{} asks nothing", args.kind.title()))?;
    let (sender, answer) = mpsc::channel();
    // Until the message is read, it can be a question about an operation.
    let asks = Arc::new(AtomicBool::new(!args.at_end && !args.at_prompt));
    let is_question = Arc::clone(&asks);
    // A thread of its own, because the agent may also leave the input open.
    let same_args = *args;
    thread::spawn(move || sender.send(ask(same_args, hook, &is_question)));
    let told = answer
        .recv_timeout(Duration::from_millis(args.limit_ms))
        .context("there was no answer in time")
        .flatten();
    let told = match told {
        Ok(told) => told,
        Err(error) if asks.load(Ordering::SeqCst) => {
            (hook.tell)(&Answer::Refuse(not_asked(&error)))
        }
        Err(error) => return Err(error.context("could not tell Nook what the agent did")),
    };
    io::stdout().write_all(told.stdout.as_bytes())?;
    io::stderr().write_all(told.stderr.as_bytes())?;
    Ok(ExitCode::from(told.code))
}

/// Reads the message from the input, sets whether it `asks` something, and sends it to the
/// daemon of this run. It never starts a daemon: a new one would not know the run.
fn ask(args: HookArgs, hook: Hook, asks: &AtomicBool) -> anyhow::Result<Told> {
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    let message = (hook.read)(&input).map_err(anyhow::Error::msg)?;
    asks.store(matches!(message.said, Said::Asks { .. }), Ordering::SeqCst);
    let ends = matches!(message.said, Said::Ends { .. });
    let secret = std::env::var(SECRET).with_context(|| format!("there is no {SECRET}"))?;
    let dir = std::env::var_os(DIR).with_context(|| format!("there is no {DIR}"))?;
    let nook = NookDir::new(dir);
    let mut connection = match client::attempt(&nook)? {
        Attempt::Ready(connection) => connection,
        Attempt::NotRunning => bail!("the daemon does not run"),
        Attempt::Stopping => bail!("the daemon is stopping"),
        Attempt::OtherVersion { .. } => return ask_through(&nook.replaced_program(), args, &input),
    };
    match connection.request(&Request::HearAgent { secret, message })? {
        Response::OperationAnswered(Answer::Refuse(refusal)) if ends => {
            let send_back = hook.send_back.context("the agent cannot be sent back")?;
            Ok(send_back(&refusal))
        }
        Response::OperationAnswered(answer) => Ok((hook.tell)(&answer)),
        Response::PromptAnswered { text } => {
            let tell_more = hook.tell_more.context("the agent cannot be told more")?;
            Ok(tell_more(&text))
        }
        other => Err(unexpected(other)),
    }
}

/// Lets `replaced`, the program before an update, ask the daemon. That one still runs as the
/// older version until its last task has ended, and `input` is from an agent of such a task.
fn ask_through(replaced: &Path, args: HookArgs, input: &[u8]) -> anyhow::Result<Told> {
    // The replaced program itself must not start itself again and again.
    ensure!(
        fs::canonicalize(replaced).is_ok_and(|path| own_program().is_ok_and(|own| own != path)),
        "the daemon is of another version of nook"
    );
    let mut child = Command::new(replaced)
        .args(["hook", args.kind.name(), "--limit-ms"])
        .arg(args.limit_ms.to_string())
        .args(args.at_end.then_some("--at-end"))
        .args(args.at_prompt.then_some("--at-prompt"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run the version of nook before the update")?;
    // Dropped after this, which ends the input.
    let stdin = child.stdin.take();
    stdin.context("there is no input")?.write_all(input)?;
    let output = child.wait_with_output()?;
    let code = output.status.code().and_then(|code| code.try_into().ok());
    Ok(Told {
        code: code.context("the version of nook before the update was stopped")?,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// The refusal of an operation that Nook knows nothing about.
fn not_asked(error: &anyhow::Error) -> Refusal {
    Refusal {
        reason: format!("Nook could not be asked whether this is allowed: {error:#}."),
        instead: "Every operation is refused until that works again. Do not look for a way \
                  around it. Stop, and say what happened."
            .to_owned(),
    }
}
