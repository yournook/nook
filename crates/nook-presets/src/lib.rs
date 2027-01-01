//! What Nook knows about each kind of project, and the `nook.toml` that it writes for one.
//!
//! The file has its whole content and never names the preset, so an update of Nook does not change
//! how a task is judged.
//!
//! A new kind is a module with a [`Preset`] and one item in `PRESETS` in `preset.rs`.

mod changed_files;
mod file;
#[cfg(test)]
mod fixture;
mod go;
mod javascript;
mod preset;
mod python;
mod ruby;
mod rules;
mod rust;

pub use file::{Draft, Needs, draft};
pub use preset::{Env, Gate, PRESETS, Parallel, Preset, Rule, Setup, UnknownPreset, Write};
