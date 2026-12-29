//! What Nook knows about each kind of coding agent.
//!
//! An agent in `nook.toml` can say its [`Kind`]. Everything that Nook does for one kind
//! and not for another is behind the [`Adapter`] of that kind. The core asks the adapter
//! and never looks at the name of an agent.
//!
//! This crate starts no process and does not need the core, so its tests are quick.
//!
//! A new kind is a module with an [`Adapter`] and one item in `ADAPTERS` in `kind.rs`. An
//! older nook cannot read what was recorded with it, so the next release raises `VERSION` in
//! the `store.rs` of the core and `PROTOCOL_VERSION`.

mod adapter;
mod claude_code;
mod codex;
mod kind;
mod opencode;
mod operation;
mod options;
mod sandbox;
mod session;
pub mod text;
mod usage;

pub use adapter::{
    Adapter, Arg, AsLead, CheckRead, CheckResume, CheckVersion, Conversation, DataDir, Dialog,
    Login, Printed, Reader, Resume, Settle, Start, StartContext, Step, Temporary, UsageQuery,
};
pub use kind::{Kind, UnknownKind};
pub use operation::{
    ADD_TASK, Answer, DIR, DRAFT_PLAN, Hook, LEAD_TOOLS, MCP, Message, Operation, OperationEnd,
    READ_ISSUES, READ_STOPPED, Refusal, SECRET, SUGGEST_TASKS, Said, TAKE_STEP, Told, beginning,
};
pub use sandbox::Sandbox;
pub use usage::{Limit, LimitKind, ReachedLimit, Report};
