//! What a client says about how a task starts, waits, and ends.

pub use request::{NewTask, Work};
pub use run_all::{Field, Mistake, Needed, PlannedTask, RequestedTask};

pub mod request;
pub mod run_all;
