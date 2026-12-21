use super::Trigger;
use crate::task::TaskState;

/// An error about a change of the state of a task.
#[derive(Debug, thiserror::Error)]
pub enum TransitionError {
    /// The trigger does not apply to a task in that state.
    #[error("{} cannot take the trigger {trigger}", describe_state(*.from))]
    InvalidTransition {
        from: Option<TaskState>,
        trigger: Trigger,
    },
    /// A transition was given an empty reason.
    #[error("the trigger {trigger} for {} needs a reason", describe_state(*.from))]
    MissingReason {
        from: Option<TaskState>,
        trigger: Trigger,
    },
}

/// Names the state a transition starts from; `None` is a task not yet created.
fn describe_state(state: Option<TaskState>) -> String {
    match state {
        Some(state) => format!("a {state} task"),
        None => "a new task".to_owned(),
    }
}
