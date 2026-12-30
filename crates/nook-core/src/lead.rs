//! The lead of a project or a group: an agent that a person talks with outside of any task. It reads a
//! private copy of the repository, or of each one of the group, and nothing that it changes there is
//! kept in it. All that it can do is to make a task when the person asks for one, and to draft a [plan]
//! of several, which the person agrees to. It can also [suggest] tasks from the issues of a project, of
//! which the person chooses. If the person has turned that on, it takes [small] steps by itself for tasks
//! that stopped.
//!
//! Both kinds are one implementation. The [key] says whose lead it is, and the lead of a project is one
//! that reads a single copy.
//!
//! The person starts it, leaves it, and comes back. Its [program] goes on for a while without them
//! and ends then, but the conversation stays, and the next talk goes on in it. A lead is no task and
//! takes no slot of one. What the next daemon has to know of it is in the [record].
//!
//! The scheduler does all this, in `scheduler/lead.rs`, and [`decide`] says what it does.

pub(crate) mod copy;
pub(crate) mod decide;
pub(crate) mod did;
pub(crate) mod event;
#[cfg(test)]
mod fixture;
pub(crate) mod key;
pub(crate) mod plan;
pub(crate) mod program;
pub(crate) mod protocol;
pub(crate) mod record;
pub(crate) mod seat;
pub(crate) mod seen;
pub(crate) mod small;
pub(crate) mod suggest;
pub(crate) mod told;
pub(crate) mod wake;
