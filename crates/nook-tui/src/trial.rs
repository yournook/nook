//! The connection to the daemon while it tries the gates of a project.
//!
//! The state of the UI says what to do with it as a [`Command`]. A thread passes on what
//! comes from the daemon. A trial whose connection ends is stopped, so none outlives the UI.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;

use anyhow::Context;
use nook_client::{TrialStopper, unexpected};
use nook_core::protocol::{Response, TrialProgress};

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
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use nook_core::paths::NookDir;
    use nook_core::protocol::PROTOCOL_VERSION;
    use nook_test_support::TempHome;

    use super::*;

    /// Long enough for every machine. A test that passes does not wait for it.
    const LONG: Duration = Duration::from_secs(60);

    /// Takes one trial, and says that it is over once the client has stopped it.
    fn serve(listener: &UnixListener) {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut answer = |response: &Response| {
            let line = serde_json::to_string(response).unwrap();
            writeln!(writer, "{line}").unwrap();
        };
        let mut requests = BufReader::new(stream).lines();
        requests.next().unwrap().unwrap();
        answer(&Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: "0.0.0".to_owned(),
        });
        requests.next().unwrap().unwrap();
        assert!(requests.next().is_none(), "the client stops it");
        let left = Vec::new();
        let is_stopped = true;
        answer(&Response::Trial(TrialProgress::Over { is_stopped, left }));
    }

    #[test]
    fn a_trial_that_was_stopped_before_the_daemon_took_it_is_stopped_all_the_same() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        std::fs::create_dir_all(home.nook_dir()).unwrap();
        let listener = UnixListener::bind(nook.socket()).unwrap();
        let daemon = thread::spawn(move || serve(&listener));
        let (sender, updates) = channel();
        let mut trials = Trials::new(Access::new(nook), sender);

        trials.run(Command::Start {
            number: 7,
            folder: home.path().to_owned(),
        });
        trials.run(Command::Stop);
        let Message::TrialStarted(number, stopper) = updates.recv_timeout(LONG).unwrap() else {
            panic!("the trial did not start");
        };
        trials.started(number, stopper);

        let Message::Trial(7, Ok(progress)) = updates.recv_timeout(LONG).unwrap() else {
            panic!("the trial did not end");
        };
        assert!(matches!(progress, TrialProgress::Over { .. }));
        daemon.join().unwrap();
    }
}
