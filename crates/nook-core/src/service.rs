//! The daemon: the scheduler, which decides what runs when, and the answers to the clients.

pub mod cause;
pub(crate) mod connection;
pub mod daemon;
pub(crate) mod engine;
pub mod file_plan;
pub mod init;
pub(crate) mod peer;
pub mod protocol;
pub mod scheduler;
pub mod subscription;
pub mod task_file;
pub mod task_text;
