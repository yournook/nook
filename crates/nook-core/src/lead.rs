//! The lead of a project: an agent that a person talks with outside of any task. It reads a private
//! copy of the repository, and nothing that it changes there is kept in it.
//!
//! The person starts it, leaves it, and comes back. Its [program] goes on for a while without them
//! and ends then, but the conversation stays, and the next talk goes on in it. A lead is no task and
//! takes no slot of one. What the next daemon has to know of it is in the [record].
//!
//! The scheduler does all this, in `scheduler/lead.rs`, and [`decide`] says what it does.

pub(crate) mod copy;
pub(crate) mod decide;
#[cfg(test)]
mod fixture;
pub(crate) mod program;
pub(crate) mod protocol;
pub(crate) mod record;
pub(crate) mod seat;
pub(crate) mod told;
