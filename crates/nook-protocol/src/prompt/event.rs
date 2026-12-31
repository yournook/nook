use serde::{Deserialize, Serialize};

/// A person changed what a task is asked that has not started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptChanged {
    /// `None` for a conversation in which the user says it on the terminal.
    pub prompt: Option<String>,
}

/// A person added to what the next automatic retry is told. If another run starts before, it gets
/// the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptAdded {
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
