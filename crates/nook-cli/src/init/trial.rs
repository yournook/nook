//! Trying the setup and the gates once, after `nook init` wrote the `nook.toml`.

use std::io::{self, Write as _};
use std::path::PathBuf;

use anyhow::{Context, bail};
use nook_client::text::one_line;
use nook_client::trial::{conclusion, result, runs_commands, still_runs};
use nook_client::{self as client, Subscription};
use nook_core::service::protocol::{Response, TrialProgress};
use nook_core::system::paths::NookDir;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::spawn_blocking;

/// Asks whether to run the commands of the project now. Only a yes is one.
pub fn wants_trial() -> io::Result<bool> {
    print!("{}\nTry them? [y/N] ", runs_commands("your computer"));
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
                let (result, output) = result(&ended);
                println!("{result}");
                for line in output.lines() {
                    println!("  {line}");
                }
            }
            TrialProgress::Over { is_stopped, left } => {
                for process in left {
                    println!("{}", still_runs(&process));
                }
                println!("{}", conclusion(is_stopped, has_failed));
                return Ok(!is_stopped && !has_failed);
            }
        }
    }
}
