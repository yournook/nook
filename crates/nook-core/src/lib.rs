//! Core library for nook.
//!
//! Its modules are in layers. From the bottom up, these are [`system`], [`repository`], [`records`],
//! [`run`], and [`service`]. The code of a layer uses only itself and those below it, which a
//! test checks. `CONTRIBUTING.md` says where a new module goes.

pub mod records;
pub mod repository;
pub mod run;
pub mod service;
pub mod system;

pub use nook_protocol::{Error, VERSION};
