//! The side of the daemon in the protocol. The messages are in `nook-protocol`.

use serde_json::Value;

use crate::VERSION;
use crate::run::account::sign_in::SigningIn;
use crate::run::terminal::Attachment;
use crate::run::usage::Watcher;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::scheduler::{ProjectsWatcher, Scheduler};
use crate::service::task_text::Text;

pub use nook_protocol::protocol::*;

/// The error is the response to send back.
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

#[derive(Debug)]
pub enum Reply {
    One(Response),
    Text(Text),
    /// The request and those that come say which projects the client follows.
    Follow(Scheduler, Request),
    /// Send the usage from now on, and read no more requests.
    Usage(Watcher),
    /// Send the projects from now on, and read no more requests.
    Projects(ProjectsWatcher),
    Session(Attachment),
    /// Cancel the sign-in when the client closes the connection.
    SignIn(SigningIn),
}

/// Feed it the lines of a connection in order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Every command but `hello` is refused, except for `refresh_projects`.
    #[default]
    AwaitingHello,
    Ready,
}

impl Session {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A failed request changes nothing: the session accepts the next line.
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

/// A client that repeats `hello` gets `welcome` again.
pub(crate) async fn hello(scheduler: &Scheduler, client_protocol: u32, peer: Peer) -> Response {
    if client_protocol != PROTOCOL_VERSION {
        // The client ends this daemon if nothing is active, see `Response::stops_the_daemon`.
        let (active_tasks, _) = if peer.is_person(scheduler.supervisor()).await {
            scheduler.active().await
        } else {
            scheduler.for_a_lead().active().await
        };
        return Response::error(
            ErrorCode::VersionMismatch {
                daemon_protocol: PROTOCOL_VERSION,
                client_protocol,
                active_tasks,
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
