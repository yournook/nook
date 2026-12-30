//! What the steps of a task left running or on the disk, as its records say, and removing it.
//!
//! [`left`](crate::system::left) notices and stops the processes themselves.

pub(crate) mod event;
pub(crate) mod recorded;
pub(crate) mod remove;
