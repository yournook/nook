//! The modules are in layers, from the bottom up: [`system`], [`repository`], [`records`], [`run`],
//! and [`service`]. A layer uses only itself and those below it, which a test checks.
//! `CONTRIBUTING.md` says where a new module goes.

pub mod records;
pub mod repository;
pub mod run;
pub mod service;
pub mod system;

pub use nook_protocol::{Error, VERSION};
