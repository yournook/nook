//! What clients see while the setup and the gates of a project are tried once.

pub use protocol::{EndedStep, StepFailure, TrialProgress, TrialStep};

pub(crate) mod protocol;
