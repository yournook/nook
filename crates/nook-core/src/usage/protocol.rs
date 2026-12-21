//! What the daemon does for a client that wants to know the usage. The requests for it have
//! no fields.

use std::sync::Arc;

#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::{Reply, Response};
use crate::usage::Meter;

/// The answer to [`Request::WatchUsage`]. Follows how much of the plan of Claude Code is
/// used, and takes over the connection. It answers with [`Response::Usage`], again and
/// again. The usage is found out only while someone watches, and once the daemon runs.
pub(crate) fn watch(meter: &Arc<Meter>) -> Reply {
    Reply::Usage(meter.watch())
}

/// The answer to [`Request::RefreshUsage`]. Asks Claude Code for the usage now. It answers
/// [`Response::RefreshRequested`] without waiting for it. Those who watch get what comes of
/// it. Nothing happens if it is being asked already, or if no client watches.
pub(crate) fn refresh(meter: &Meter) -> Response {
    meter.refresh();
    Response::RefreshRequested
}
