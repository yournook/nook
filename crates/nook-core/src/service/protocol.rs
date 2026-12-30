//! The side of the daemon in the protocol: reading a request, and the state of one connection.
//!
//! The messages are in `nook-protocol`.

use serde_json::Value;

use crate::VERSION;
use crate::run::account::sign_in::SigningIn;
use crate::run::terminal::Attachment;
use crate::run::trial::Watched;
use crate::run::usage::Watcher;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::scheduler::ProjectsWatcher;
use crate::service::subscription::Subscription;
use crate::service::task_text::Text;

pub use nook_protocol::protocol::*;

/// Parses one line, without its newline, into a request. The error is the
/// response to send back.
fn parse_request(line: &[u8]) -> Result<Request, Box<Response>> {
    let refused = |code, message: String| Box::new(Response::error(code, message));
    let value: Value = serde_json::from_slice(line)
        .map_err(|error| refused(ErrorCode::InvalidJson, error.to_string()))?;
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Err(refused(
            ErrorCode::InvalidRequest,
            "a request is a JSON object with a string \"type\"".to_owned(),
        ));
    };
    if !Request::types().contains(&kind) {
        return Err(refused(
            ErrorCode::UnknownCommand,
            format!("unknown command {kind:?}"),
        ));
    }
    let kind = kind.to_owned();
    serde_json::from_value(value).map_err(|error| {
        refused(
            ErrorCode::InvalidRequest,
            format!("invalid {kind:?} request: {error}"),
        )
    })
}

/// What to do about one line of a connection.
#[derive(Debug)]
pub enum Reply {
    /// Write this response and read the next line.
    One(Response),
    /// Write the pieces of this text and read the next line.
    Text(Text),
    /// Send the messages of this subscription from now on, and read no more
    /// requests.
    Subscription(Subscription),
    /// Send the usage from now on, and read no more requests.
    Usage(Watcher),
    /// Send the projects from now on, and read no more requests.
    Projects(ProjectsWatcher),
    /// Connect the client with this session from now on.
    Session(Attachment),
    /// Connect the client with this sign-in from now on, and cancel it when the client closes
    /// the connection.
    SignIn(SigningIn),
    /// Send the messages of this trial from now on, and stop it when the client closes the
    /// connection or its sending side.
    Trial(Watched),
}

/// The state of one connection: whether its handshake is done.
///
/// A session holds no I/O. Feed it the lines of a connection in order and
/// act on the replies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Waiting for `hello`. Every other command is refused, except for `refresh_projects`.
    #[default]
    AwaitingHello,
    /// The handshake succeeded; commands go to the [`Engine`].
    Ready,
}

impl Session {
    /// A session for a new connection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Handles one line that `peer` has sent, without its newline, and returns the reply.
    ///
    /// A failed request changes nothing: the session stays as it was and
    /// accepts the next line.
    pub async fn handle_line(&mut self, engine: &Engine, peer: Peer, line: &[u8]) -> Reply {
        let request = match parse_request(line) {
            Ok(request) => request,
            Err(response) => return Reply::One(*response),
        };
        let needs_hello = !matches!(request, Request::Hello { .. } | Request::RefreshProjects);
        if *self == Self::AwaitingHello && needs_hello {
            return Reply::One(handshake_required());
        }
        let reply = engine.handle(request, peer).await;
        if matches!(reply, Reply::One(Response::Welcome { .. })) {
            *self = Self::Ready;
        }
        reply
    }
}

/// Handles `hello`. A client that repeats it after a successful handshake
/// gets `welcome` again.
pub(crate) fn hello(engine: &Engine, client_protocol: u32) -> Response {
    if client_protocol != PROTOCOL_VERSION {
        return Response::error(
            ErrorCode::VersionMismatch {
                daemon_protocol: PROTOCOL_VERSION,
                client_protocol,
                active_tasks: engine.active_tasks(),
            },
            format!(
                "the daemon speaks protocol {PROTOCOL_VERSION}, \
                 but the client speaks protocol {client_protocol}"
            ),
        );
    }
    Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: VERSION.to_owned(),
    }
}

fn handshake_required() -> Response {
    Response::error(
        ErrorCode::HandshakeRequired,
        "send {\"type\":\"hello\",\"protocol\":N} before any other command",
    )
}

#[cfg(test)]
mod tests;
