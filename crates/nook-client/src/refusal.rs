//! Telling what the daemon refused from a connection that was lost.

use std::error::Error;
use std::{fmt, io};

use nook_protocol::protocol::{ErrorCode, Response};

/// The error for a response that is not the answer to the request.
#[must_use]
pub fn unexpected(response: Response) -> anyhow::Error {
    Refusal::from(response).into()
}

#[derive(Debug)]
pub struct Refusal {
    message: String,
    is_ran_again: bool,
}

impl Refusal {
    /// Whether the daemon has answered, and `error` is about that. Then another connection does not
    /// help. That also holds for an answer that cannot be understood, which a daemon of another
    /// version gives.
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

    /// Whether the daemon did nothing because the task ran again since the person looked at it.
    #[must_use]
    pub fn is_ran_again(error: &anyhow::Error) -> bool {
        let refusal = error.downcast_ref::<Self>();
        refusal.is_some_and(|refusal| refusal.is_ran_again)
    }
}

impl From<Response> for Refusal {
    fn from(response: Response) -> Self {
        let is_ran_again = matches!(
            response,
            Response::Error {
                code: ErrorCode::TaskRanAgain,
                ..
            }
        );
        let message = match response {
            Response::Error { message, .. } => message,
            other => format!("the daemon gave an unexpected answer: {other:?}"),
        };
        Self {
            message,
            is_ran_again,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Refusal {}
