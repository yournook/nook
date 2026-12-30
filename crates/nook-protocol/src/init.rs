//! What `nook init` did, for the people who asked for it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use nook_presets::{Draft, PRESETS, Preset};

/// What the user has to know about a `nook.toml` without a gate.
pub const NO_GATE: &str =
    "It has no gate, so a person has to look at every task until you write one.";

/// Commits nothing but the file, from any directory of the working tree.
pub const HOW_TO_COMMIT: &str =
    "git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml";

/// What happened to the `nook.toml` of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NookToml {
    /// One was created at this path. It is to be reviewed and committed to the
    /// default branch.
    Created(PathBuf),
    /// Something of that name existed at this path, and nothing was written.
    Kept(PathBuf),
    /// None was created, because `~/.nook/nook.toml` has an agent and a gate, and
    /// those of the new file would replace them.
    NotNeeded,
    /// None was created, because the user did not want it.
    Declined,
}
