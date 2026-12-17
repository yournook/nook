//! The Core Engine: what the daemon does with a command, independent of how
//! the command arrived.
//!
//! The engine knows nothing of sockets, connections or JSON lines. The daemon
//! reaches it through [`crate::protocol::Session`], and the TUI of a later
//! phase can call it directly.

use crate::protocol::Response;

/// A command that the engine runs once a client has done its handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Asks whether the engine is alive.
    Ping,
}

/// Runs commands and returns their responses.
#[derive(Debug, Default)]
pub struct Engine;

impl Engine {
    /// A new engine.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// The number of active tasks.
    ///
    /// No task runs yet, so this is always `0`. A later issue counts the tasks
    /// in Preparing, Running, or Verifying.
    #[must_use]
    pub fn active_tasks(&self) -> u32 {
        0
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
        assert_eq!(Engine::new().handle(Command::Ping), Response::Pong);
    }
}
