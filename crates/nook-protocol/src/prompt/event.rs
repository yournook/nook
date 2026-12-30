//! What is recorded when a person writes something for a task that no agent works on yet.

use serde::{Deserialize, Serialize};

/// The data of [`Event::PromptChanged`](crate::event::Event::PromptChanged). A person changed what
/// a task is asked that has not started. What it was asked before is in the events before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptChanged {
    /// What it is asked from then on. `None` for a conversation in which the user says it on the
    /// terminal.
    pub prompt: Option<String>,
}

/// The data of [`Event::PromptAdded`](crate::event::Event::PromptAdded). A person added to what the
/// next automatic retry of a task is told. If another run starts before, it gets the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAdded {
    /// What they added.
    pub prompt: String,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{PromptAdded, PromptChanged};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub fn all() -> Vec<Response> {
        let changed = |prompt: Option<&str>| {
            let prompt = prompt.map(str::to_owned);
            Event::PromptChanged(PromptChanged { prompt })
        };
        let prompt = "keep the old name".to_owned();
        vec![
            sample_recorded(35, changed(Some("rename it"))),
            sample_recorded(36, changed(None)),
            sample_recorded(37, Event::PromptAdded(PromptAdded { prompt })),
        ]
    }
}
