//! Telling what the daemon refused from a connection that was lost.

use std::error::Error;
use std::{fmt, io};

use nook_core::protocol::Response;

/// The error for a response that is not the answer to the request.
#[must_use]
pub fn unexpected(response: Response) -> anyhow::Error {
    Refusal::from(response).into()
}

/// What the daemon said instead of the answer to a request.
#[derive(Debug)]
pub struct Refusal(String);

impl Refusal {
    /// Whether the daemon has answered, and `error` is about that. The same request gets the
    /// same answer until something changes, unlike one whose connection was lost. That also
    /// holds for an answer that cannot be understood, which a daemon of another version gives.
    #[must_use]
    pub fn is_reason_of(error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            let said = cause.downcast_ref::<io::Error>().is_some_and(|error| {
                let within = error.get_ref();
                error.kind() == io::ErrorKind::InvalidData
                    || within.is_some_and(<dyn Error + Send + Sync>::is::<Self>)
            });
            said || cause.is::<Self>()
        })
    }
}

impl From<Response> for Refusal {
    fn from(response: Response) -> Self {
        Self(match response {
            Response::Error { message, .. } => message,
            other => format!("the daemon gave an unexpected answer: {other:?}"),
        })
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Refusal {}
