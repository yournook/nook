//! `nook hook`: what an agent runs when it starts and before and after each of its operations,
//! see [`nook_core::operation`].

use std::io::{self, Read as _, Write as _};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;
use nook_client::{self as client, Attempt, unexpected};
use nook_core::config::Kind;
use nook_core::operation::{Answer, DIR, Hook, Refusal, SECRET, Said};
use nook_core::paths::NookDir;
use nook_core::protocol::{Request, Response};

/// Tell the daemon what the agent does, and ask whether it may do what it is about to do.
#[derive(Debug, Args)]
pub struct HookArgs {
    /// The kind of the agent.
    kind: Kind,
    /// How long the daemon may take. An agent stops waiting for a hook at some time too, and
    /// this has to be over before.
    #[arg(long, default_value_t = 5000)]
    limit_ms: u64,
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
    // Until the message is read, it can be a question.
    let asks = Arc::new(AtomicBool::new(true));
    let is_question = Arc::clone(&asks);
    // A thread of its own, because the agent may also leave the input open.
    thread::spawn(move || sender.send(ask(hook, &is_question)));
    let answer = answer
        .recv_timeout(Duration::from_millis(args.limit_ms))
        .context("there was no answer in time")
        .flatten();
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) if asks.load(Ordering::SeqCst) => Answer::Refuse(not_asked(&error)),
        Err(error) => return Err(error.context("could not tell Nook what the agent did")),
    };
    let told = (hook.tell)(&answer);
    io::stdout().write_all(told.stdout.as_bytes())?;
    io::stderr().write_all(told.stderr.as_bytes())?;
    Ok(ExitCode::from(told.code))
}

/// Reads the message from the input, sets whether it `asks` something, and sends it to the
/// daemon of this run. It never starts a daemon: a new one would not know the run.
fn ask(hook: Hook, asks: &AtomicBool) -> anyhow::Result<Answer> {
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    let message = (hook.read)(&input).map_err(anyhow::Error::msg)?;
    asks.store(matches!(message.said, Said::Asks { .. }), Ordering::SeqCst);
    let secret = std::env::var(SECRET).with_context(|| format!("there is no {SECRET}"))?;
    let dir = std::env::var_os(DIR).with_context(|| format!("there is no {DIR}"))?;
    let mut connection = match client::attempt(&NookDir::new(dir))? {
        Attempt::Ready(connection) => connection,
        Attempt::NotRunning => bail!("the daemon does not run"),
        Attempt::Stopping => bail!("the daemon is stopping"),
        Attempt::OtherVersion { .. } => bail!("the daemon is of another version of nook"),
    };
    match connection.request(&Request::HearAgent { secret, message })? {
        Response::OperationAnswered(answer) => Ok(answer),
        other => Err(unexpected(other)),
    }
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
