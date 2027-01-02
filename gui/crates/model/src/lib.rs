//! What every app of nook shows and sends, without drawing anything: no framework and no async
//! runtime. What a state means, its order, its reasons, and what can be done about it come from
//! [`nook_protocol`], so that no app says something else than the terminal UI.
//!
//! A [`Machine`](machine::Machine) follows one daemon and sends requests to it. Its
//! [`Snapshot`](snapshot::Snapshot) is what an app draws. Requests block, so an app calls them off
//! its main thread.

pub mod action;
pub mod ask;
pub mod card;
pub mod clean;
pub mod details;
pub mod dialog;
pub mod diff;
mod lead;
pub mod log;
pub mod machine;
pub mod new_task;
pub mod notes;
pub mod open;
pub mod places;
pub mod review;
pub mod session;
mod shell;
pub mod snapshot;
pub mod status;
pub mod talk;
pub mod terminal;
pub mod usage;

pub use ask::Failure;
pub use machine::{Follow, Machine};
pub use open::{LocalDaemon, NoWay, Open};
pub use shell::TerminalKey;
pub use snapshot::{
    LeadKey, Link, MachineId, Older, ProjectKey, ProjectView, Scope, Snapshot, Spot, TaskKey,
};

/// For the types in the answers.
pub use nook_client;
pub use nook_protocol;
