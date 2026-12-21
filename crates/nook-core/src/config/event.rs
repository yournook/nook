//! What is recorded about the configuration of a task.

use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};

use crate::config::{Agent, Gate, LoadedConfig, Protect, RiskRule, Worktree};
#[cfg(doc)]
use crate::event::Event;

/// The data of [`Event::ConfigRecorded`]: the settings of both files, merged, as
/// the task runs with them. A later change of either file does not reach it.
///
/// The configuration of the task was fixed, right after the task left the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigRecorded {
    /// The commit that the `nook.toml` of the repository was read from, or that
    /// has none.
    pub config_commit: String,
    /// How many tasks of the project may run at once.
    pub max_parallel: NonZeroUsize,
    /// The agents, each with the file it is from. The first is the default.
    pub agents: Vec<Agent>,
    /// The gates, each with the file it is from.
    pub gates: Vec<Gate>,
    /// The rules for protected files, each with the file it is from. Events older
    /// than this field have none.
    #[serde(default)]
    pub protect: Vec<Protect>,
    /// The rules for the risk, each with the file it is from. Events older than
    /// this field have none.
    #[serde(default)]
    pub risk: Vec<RiskRule>,
    /// Whether Nook pushes the task on its own when it has passed. Events older than
    /// this field say no, so that an update pushes no task from before it.
    #[serde(default)]
    pub auto_pull_request: bool,
    /// How the worktree was prepared. After a retry that prepared it again, `copy`
    /// and `shared` also name what an earlier run had put there.
    pub worktree: Worktree,
    /// The names of the variables in `[env]`, in order. Their values are left
    /// out, because they can be secrets.
    pub env: Vec<String>,
}

impl From<&LoadedConfig> for ConfigRecorded {
    fn from(loaded: &LoadedConfig) -> Self {
        let config = &loaded.config;
        Self {
            config_commit: loaded.config_commit.clone(),
            max_parallel: config.max_parallel,
            agents: config.agents.clone(),
            gates: config.gates.clone(),
            protect: config.protect.clone(),
            risk: config.risk.clone(),
            auto_pull_request: config.auto_pull_request,
            worktree: config.worktree.clone(),
            env: config.env.keys().cloned().collect(),
        }
    }
}
