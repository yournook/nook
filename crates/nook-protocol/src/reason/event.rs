use serde::{Deserialize, Serialize};

use super::ReasonId;

/// The data of [`Event::ReasonsSeen`](crate::event::Event::ReasonsSeen). A person has looked at them
/// in the run that the task is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasonsSeen {
    pub reasons: Vec<ReasonId>,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::ReasonsSeen;
    use crate::event::Event;
    use crate::judgment::event::samples::sample_signals;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::reason::ReasonId;

    #[must_use]
    pub fn sample_reasons() -> Vec<ReasonId> {
        let signals = sample_signals();
        { signals.iter().take(2) }
            .map(ReasonId::of_signal)
            .collect()
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let reasons = sample_reasons();
        vec![sample_recorded(
            84,
            Event::ReasonsSeen(ReasonsSeen { reasons }),
        )]
    }
}
