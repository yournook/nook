//! What Nook needs from the machine: its directories and files, locks, processes, and room on the
//! disk and in the memory.

pub mod boot;
pub(crate) mod delete;
pub(crate) mod descent;
pub mod environment;
pub(crate) mod error;
pub mod exclusive;
pub(crate) mod files;
pub mod launch;
pub(crate) mod left;
pub mod lock;
pub mod logging;
pub mod paths;
pub(crate) mod private;
pub mod room;
pub(crate) mod spawn;
pub(crate) mod start_time;
pub mod supervisor;
pub(crate) mod task_dir;
pub mod update;
