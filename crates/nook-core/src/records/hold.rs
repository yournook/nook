//! What keeps a task from starting. All of it is in `nook-protocol`, because clients tell people
//! about it. Its tests are here, because they need tasks that are recorded.

pub use nook_protocol::hold::*;

#[cfg(test)]
mod tests;
