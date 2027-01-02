use std::num::NonZeroUsize;

use nook_shell::Rules;
use serde::{Deserialize, Serialize};

use crate::base::SettingsFrom;
use crate::config::{Agent, Gate, LoadedConfig, Protect, RetryRule, RiskRule, Worktree};

/// The data of [`Event::ConfigRecorded`](crate::event::Event::ConfigRecorded), recorded right after
/// the task left the queue. A later change of either file does not reach the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigRecorded {
    /// The commit that the `nook.toml` of the repository was read from, or that
    /// has none.
    pub config_commit: String,
    /// `None` if the commit here and the one on GitHub were the same, or the one there not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_from: Option<SettingsFrom>,
    pub max_parallel: NonZeroUsize,
    /// The first is the default.
    pub agents: Vec<Agent>,
    pub gates: Vec<Gate>,
    pub protect: Vec<Protect>,
    pub forbid: Rules,
    pub risk: Vec<RiskRule>,
    pub auto_pull_request: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_merge: bool,
    /// The one that the run was made for. An older nook did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// The rule that was recorded first counts for every run of the task.
    #[serde(default, skip_serializing_if = "RetryRule::is_off")]
    pub retry: RetryRule,
    /// After a retry that prepared the worktree again, `copy` and `shared` also name what an
    /// earlier run had put there.
    pub worktree: Worktree,
    /// Only the names of the variables, because their values can be secrets.
    pub env: Vec<String>,
}

impl From<&LoadedConfig> for ConfigRecorded {
    fn from(loaded: &LoadedConfig) -> Self {
        let config = &loaded.config;
        Self {
            config_commit: loaded.config_commit.clone(),
            settings_from: loaded.settings_from.clone(),
            max_parallel: config.max_parallel,
            agents: config.agents.clone(),
            gates: config.gates.clone(),
            protect: config.protect.clone(),
            forbid: config.forbid.clone(),
            risk: config.risk.clone(),
            auto_pull_request: config.auto_pull_request,
            auto_merge: config.auto_merge,
            base_branch: Some(loaded.base_branch().to_owned()),
            retry: config.retry.clone(),
            worktree: config.worktree.clone(),
            env: config.env.keys().cloned().collect(),
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::ConfigRecorded;
    use crate::base::SettingsFrom;
    use crate::config::{
        Agent, ConfigFile, Failure, Gate, OnFail, Protect, RetryRule, RiskLevel, RiskRule, Worktree,
    };
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use nook_agent::{Kind, Sandbox};
    use nook_shell::{DefaultRule, Rule, Rules};
    use std::num::NonZeroUsize;
    use std::time::Duration;

    #[must_use]
    pub fn sample_config() -> ConfigRecorded {
        ConfigRecorded {
            config_commit: "c0f1".to_owned(),
            settings_from: Some(SettingsFrom::GitHub {
                branch: "main".to_owned(),
                newer: 3,
            }),
            max_parallel: NonZeroUsize::MIN,
            agents: vec![Agent {
                name: "plain".to_owned(),
                kind: Some(Kind::of_template()),
                command: "claude".to_owned(),
                args: vec!["{prompt}".to_owned()],
                interactive_args: Some(vec!["{prompt}".to_owned()]),
                sandbox: Some(Sandbox::default()),
                prompt: "/skill {task}".to_owned(),
                timeout: Duration::from_secs(60),
                file: ConfigFile::Home,
            }],
            gates: vec![Gate {
                name: "test".to_owned(),
                command: "cargo test".to_owned(),
                timeout: Duration::from_secs(30),
                on_fail: OnFail::Review,
                exclusive: true,
                file: ConfigFile::Project,
            }],
            protect: vec![Protect {
                paths: vec!["docs/spec/**".parse().unwrap()],
                added: false,
                reason: "people approve the specs".to_owned(),
                file: ConfigFile::Project,
            }],
            forbid: Rules {
                off: vec![DefaultRule::Gh],
                own: vec![Rule {
                    commands: vec!["terraform apply *".parse().unwrap()],
                    reason: "it changes the servers".to_owned(),
                }],
            },
            risk: vec![RiskRule {
                paths: vec!["Cargo.lock".parse().unwrap()],
                level: RiskLevel::High,
                reason: "dependency change".to_owned(),
                file: ConfigFile::Home,
            }],
            auto_pull_request: true,
            auto_merge: true,
            base_branch: Some("main".to_owned()),
            retry: RetryRule {
                max: 2,
                wait: Duration::from_mins(1),
                on: vec![Failure::Check, Failure::Timeout],
            },
            worktree: Worktree {
                base: Some("main".to_owned()),
                setup: None,
                setup_timeout: Duration::from_secs(10),
                copy: vec![".env".into()],
                shared: vec!["target".into()],
            },
            env: vec!["API_KEY".to_owned()],
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(18, Event::ConfigRecorded(sample_config()))]
    }
}
