//! What is recorded about whether a task that no check failed can be trusted.
//!
//! What speaks against it is a [`Signal`](event::Signal), and how much harm it does if it is
//! wrong is its [`Risk`](risk::event::Risk).

pub use no_gate::NOTHING_CHECKED;

pub mod event;
pub mod no_gate;
pub mod risk;
