//! The Core Engine: what the daemon does with a command, independent of how
//! the command arrived.
//!
//! The engine knows nothing of sockets, connections or JSON lines. The daemon
//! reaches it through [`crate::protocol::Session`], and the TUI of a later
//! phase can call it directly.

use crate::protocol::Response;
use crate::scheduler::Scheduler;

/// A command that the engine runs once a client has done its handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Asks whether the engine is alive.
    Ping,
}

/// Runs commands and returns their responses.
#[derive(Debug)]
pub struct Engine {
    scheduler: Scheduler,
}

impl Engine {
    /// An engine that runs its tasks with `scheduler`.
    #[must_use]
    pub fn new(scheduler: Scheduler) -> Self {
        Self { scheduler }
    }

    /// An engine that has no project and no task.
    #[cfg(test)]
    pub(crate) fn idle() -> Self {
        Self::new(Scheduler::new(
            crate::paths::NookDir::new("/nonexistent"),
            std::sync::Arc::default(),
            std::iter::empty::<(&str, &str)>().collect(),
        ))
    }

    /// The number of active tasks of every project: those in Preparing,
    /// Running, or Verifying.
    #[must_use]
    pub fn active_tasks(&self) -> u32 {
        self.scheduler.active_tasks()
    }

    /// Runs `command` and returns the response to send to the client.
    #[must_use]
    pub fn handle(&self, command: Command) -> Response {
        match command {
            Command::Ping => Response::Pong,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Engine};
    use crate::protocol::Response;

    #[test]
    fn ping_returns_pong_without_a_socket() {
        assert_eq!(Engine::idle().handle(Command::Ping), Response::Pong);
    }
}
