//! Trying the setup and the gates once, after `nook init` wrote the `nook.toml`.

use std::io::{self, Write as _};
use std::path::PathBuf;

use anyhow::{Context, bail};
use nook_client::text::{lines, one_line};
use nook_client::{self as client, Subscription};
use nook_core::paths::NookDir;
use nook_core::protocol::{EndedStep, Response, TrialProgress};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::spawn_blocking;

/// Asks whether to run the commands of the project now. Only a yes is one.
pub fn wants_trial() -> io::Result<bool> {
    print!(
        "Nook can try the setup and the gates now, on the present commit, and then the teardown \
         if there is one. This runs these commands of the project on your computer, in a \
         worktree that is removed afterwards.\n\
         Try them? [y/N] "
    );
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Runs the setup and the gates once for the project of `dir`, prints how that goes, and
/// returns whether all of them passed.
pub fn try_gates(nook: &NookDir, dir: PathBuf) -> anyhow::Result<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(start_and_follow(nook, dir));
    // Dropping the runtime would wait for the daemon, also after a second Ctrl-C.
    runtime.shutdown_background();
    result
}

/// The first Ctrl-C stops the trial, and the second one gives up waiting for that.
async fn start_and_follow(nook: &NookDir, dir: PathBuf) -> anyhow::Result<bool> {
    // Installed before the trial starts, so that a Ctrl-C always gets its result.
    let mut interrupts =
        signal(SignalKind::interrupt()).context("could not install a signal handler")?;
    let (trial, stopper) = client::connect(nook)?.try_gates(dir)?;
    println!("trying the setup and the gates; press Ctrl-C to stop");
    let mut over = spawn_blocking(move || follow(trial));
    let mut is_stopping = false;
    loop {
        tokio::select! {
            biased;
            result = &mut over => return result?,
            _ = interrupts.recv() => {
                if is_stopping {
                    bail!("stopped waiting for the trial, which may still be stopping");
                }
                is_stopping = true;
                eprintln!("stopping the trial; press Ctrl-C again to stop waiting");
                stopper.stop();
            }
        }
    }
}

/// Prints the messages of `trial` to its end and returns whether every step passed.
fn follow(mut trial: Subscription) -> anyhow::Result<bool> {
    let mut has_failed = false;
    loop {
        let message = trial.next().context("lost track of the trial")?;
        let Response::Trial(progress) = message else {
            return Err(client::unexpected(message));
        };
        match progress {
            TrialProgress::Waiting { step, waits_for } => {
                println!("{}", one_line(&format!("{step} waits for {waits_for}")));
            }
            TrialProgress::Started { step } => println!("{} runs", one_line(&step.to_string())),
            TrialProgress::Ended(ended) => {
                has_failed |= ended.failure.is_some();
                print!("{}", result(&ended));
            }
            TrialProgress::Over { is_stopped, left } => {
                for process in left {
                    println!(
                        "still runs, because it left its process group: {} {}",
                        process.pid,
                        one_line(&process.command)
                    );
                }
                println!("{}", conclusion(is_stopped, has_failed));
                return Ok(!is_stopped && !has_failed);
            }
        }
    }
}

/// How a step ended, with the end of its output if it did not pass.
fn result(ended: &EndedStep) -> String {
    let step = one_line(&ended.step.to_string());
    let seconds = ended.duration.as_secs_f64();
    let Some(failure) = &ended.failure else {
        return format!("{step} passed ({seconds:.1}s)\n");
    };
    let reason = one_line(&failure.reason);
    let output = lines(&failure.output);
    let output: String = output.lines().flat_map(|line| ["  ", line, "\n"]).collect();
    format!("{step} did not pass: {reason} ({seconds:.1}s)\n{output}")
}

fn conclusion(is_stopped: bool, has_failed: bool) -> &'static str {
    match (is_stopped, has_failed) {
        (true, _) => "The trial was stopped. Its worktree is gone.",
        (false, false) => "Everything passed. The worktree of the trial is gone.",
        (false, true) => {
            "What does not pass now fails in every task, whatever the agent does. Correct the \
             code, or take the command out of nook.toml. Then try again with `nook init --try`."
        }
    }
}
