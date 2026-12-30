//! The connection to the daemon while it tries the gates of a project.
//!
//! The state of the UI says what to do with it as a [`Command`]. A thread passes on what
//! comes from the daemon. A trial whose connection ends is stopped, so none outlives the UI.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;

use anyhow::Context;
use nook_client::{TrialStopper, unexpected};
use nook_protocol::protocol::{Response, TrialProgress};

use crate::Message;
use crate::daemon::Access;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Run the commands of the project in `folder`, to which the user has agreed. `number`
    /// is in everything that comes from there.
    Start {
        number: u64,
        folder: PathBuf,
    },
    Stop,
}

/// The trial that runs.
#[derive(Debug)]
pub(crate) struct Trials {
    access: Access,
    updates: Sender<Message>,
    /// The number of the trial that was started last, until it is stopped.
    number: u64,
    stopper: Option<TrialStopper>,
}

impl Trials {
    pub(crate) fn new(access: Access, updates: Sender<Message>) -> Self {
        Self {
            access,
            updates,
            number: 0,
            stopper: None,
        }
    }

    pub(crate) fn run(&mut self, command: Command) {
        match command {
            Command::Start { number, folder } => {
                self.number = number;
                let (access, updates) = (self.access.clone(), self.updates.clone());
                thread::spawn(move || {
                    if let Err(error) = follow(&access, &folder, number, &updates) {
                        // The UI may be gone.
                        let _ = updates.send(Message::Trial(number, Err(format!("{error:#}"))));
                    }
                });
            }
            Command::Stop => {
                // Nothing has this number, so a stopper that comes late is used at once.
                self.number = 0;
                if let Some(stopper) = self.stopper.take() {
                    stopper.stop();
                }
            }
        }
    }

    /// Keeps what stops the trial `number`, unless the user has stopped it meanwhile.
    pub(crate) fn started(&mut self, number: u64, stopper: TrialStopper) {
        if number == self.number {
            self.stopper = Some(stopper);
        } else {
            stopper.stop();
        }
    }
}

/// Starts the trial and passes its messages on until it is over.
fn follow(
    access: &Access,
    folder: &Path,
    number: u64,
    updates: &Sender<Message>,
) -> anyhow::Result<()> {
    let (mut trial, stopper) = access.connect()?.try_gates(folder.to_owned())?;
    if updates
        .send(Message::TrialStarted(number, stopper))
        .is_err()
    {
        return Ok(());
    }
    loop {
        let progress = match trial.next().context("lost track of the trial")? {
            Response::Trial(progress) => progress,
            other => return Err(unexpected(other)),
        };
        let is_over = matches!(progress, TrialProgress::Over { .. });
        if updates.send(Message::Trial(number, Ok(progress))).is_err() || is_over {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests;
