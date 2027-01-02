//! What nook knows about each kind of coding agent. Everything that it does for one kind and not
//! for another is behind the [`Adapter`] of that kind, and the core never looks at the name of an
//! agent.
//!
//! A new kind is a module with an [`Adapter`] and one item in `ADAPTERS` in `kind.rs`. An older
//! nook cannot read what was recorded with it, so the next release raises `VERSION` in the
//! `store.rs` of the core and `PROTOCOL_VERSION`.

mod adapter;
mod claude_code;
mod codex;
mod file;
mod kind;
mod opencode;
mod operation;
mod options;
mod sandbox;
mod session;
pub mod text;
mod tokens;
mod usage;

pub use adapter::{
    Adapter, Arg, CheckResume, CheckVersion, Conversation, DataDir, Dialog, LeadContext, LeadStart,
    Login, Printed, Resume, Start, StartContext, Step, Temporary, UsageQuery,
};
pub use file::open_file;
pub use kind::{Kind, UnknownKind};
pub use operation::{
    Answer, Answered, DIR, Hook, MCP, Message, Operation, OperationEnd, Refusal, SECRET, Said, Told,
};
pub use sandbox::{DATA_DIR, Sandbox};
pub use tokens::{Amount, ReadLimit, RunRecords, SpokenIn, Tokens};
pub use usage::{Limit, LimitKind, ReachedLimit, Report};
