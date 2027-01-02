//! What an agent runs when it starts and before and after each of its operations, see
//! [`nook_core::run::operation`].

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
use nook_client::update::own_program;
use nook_client::{self as client, Attempt, unexpected};
use nook_core::records::config::Kind;
use nook_core::run::operation::{
    Answer, Answered, DIR, Hook, Message, Refusal, SECRET, Said, Told,
};
use nook_core::service::protocol::{MAX_LINE_BYTES, Request, Response};
use nook_core::system::paths::NookDir;
use nook_protocol::chat::Question;

/// Tell the daemon what the agent does, and ask whether it may do what it is about to do.
#[derive(Debug, Clone, Copy, Args)]
pub struct HookArgs {
    /// The kind of the agent.
    kind: Kind,
    /// How long the daemon may take. An agent stops waiting for a hook at some time too, and
    /// this has to be over before.
    #[arg(long, default_value_t = 5000)]
    limit_ms: u64,
    /// For what a person says and answers in a conversation. If this goes wrong, the agent goes on
    /// in its terminal as if nook was not there.
    #[arg(long)]
    in_conversation: bool,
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
    let asks = Arc::new(AtomicBool::new(!args.in_conversation));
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
        Err(error) => return Err(error.context("could not tell nook what the agent did")),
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
    let secret = std::env::var(SECRET).with_context(|| format!("there is no {SECRET}"))?;
    let dir = std::env::var_os(DIR).with_context(|| format!("there is no {DIR}"))?;
    let nook = NookDir::new(dir);
    let mut connection = match client::attempt(&nook)? {
        Attempt::Ready(connection) => connection,
        Attempt::NotRunning => bail!("the daemon does not run"),
        Attempt::Stopping => bail!("the daemon is stopping"),
        Attempt::OtherVersion { .. } => return ask_through(&nook.replaced_program(), args, &input),
    };
    let said = message.said.clone();
    match connection.request(&of_one_line(secret, message)?)? {
        Response::OperationAnswered(Answered { answer, news }) => Ok(match (&answer, news) {
            (Answer::Allow, Some(news)) => (hook.inform)(&said, &news),
            _ => (hook.tell)(&answer),
        }),
        Response::PersonAnswered { reply: None } => Ok(Told::default()),
        Response::PersonAnswered { reply: Some(reply) } => {
            let chat = args.kind.chat().context("nook has no chat with it")?;
            (chat.answer)(&input, &reply).map_err(anyhow::Error::msg)
        }
        other => Err(unexpected(other)),
    }
}

/// The daemon reads no longer line than [`MAX_LINE_BYTES`]. It still has to know of a question that
/// is longer, because the terminal of the agent shows a dialog.
fn of_one_line(secret: String, mut message: Message) -> anyhow::Result<Request> {
    if let Said::AsksPerson(asking) = &mut message.said
        && serde_json::to_vec(&asking)?.len() > MAX_LINE_BYTES / 2
    {
        let text = String::new();
        asking.question = Question::Unclear { text };
    }
    Ok(Request::HearAgent { secret, message })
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
        .args(args.in_conversation.then_some("--in-conversation"))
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

fn not_asked(error: &anyhow::Error) -> Refusal {
    Refusal {
        reason: format!("nook could not be asked whether this is allowed: {error:#}."),
        instead: "Every operation is refused until that works again. Do not look for a way \
                  around it. Stop, and say what happened."
            .to_owned(),
    }
}

#[cfg(test)]
mod tests;
