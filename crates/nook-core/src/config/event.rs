//! What is recorded about the configuration of a task.

use std::num::NonZeroUsize;

use nook_shell::Rules;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::{Agent, Gate, LoadedConfig, Protect, RiskRule, Worktree};
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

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
    /// The commands that the agent must not run. Events older than this field have no
    /// rules of the user, and every default applies.
    #[serde(default)]
    pub forbid: Rules,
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
            forbid: config.forbid.clone(),
            risk: config.risk.clone(),
            auto_pull_request: config.auto_pull_request,
            worktree: config.worktree.clone(),
            env: config.env.keys().cloned().collect(),
        }
    }
}

impl EventStore {
    /// Records the configuration that a task runs with.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_config(
        &mut self,
        id: TaskId,
        config: ConfigRecorded,
    ) -> Result<(), Error> {
        self.record(id, Event::ConfigRecorded(config))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::collections::BTreeMap;
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use nook_agent::{Kind, Sandbox};
    use nook_shell::{Decision, DefaultRule, Rule, Rules};

    use super::ConfigRecorded;
    use crate::config::{Agent, ConfigFile, Gate, OnFail, Protect, RiskLevel, RiskRule, Worktree};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_config() -> ConfigRecorded {
        ConfigRecorded {
            config_commit: "c0f1".to_owned(),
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

    #[test]
    fn a_recorded_rule_for_protected_files_from_before_added_also_protects_new_ones() {
        let mut recorded = serde_json::to_value(sample_config()).unwrap();
        let rule = recorded["protect"][0].as_object_mut().unwrap();
        rule.remove("added").unwrap();
        let old: ConfigRecorded = serde_json::from_value(recorded).unwrap();
        assert!(old.protect[0].added);
    }

    #[test]
    fn a_configuration_from_before_there_were_forbidden_commands_has_the_defaults() {
        let mut recorded = serde_json::to_value(sample_config()).unwrap();
        recorded.as_object_mut().unwrap().remove("forbid").unwrap();
        let old: ConfigRecorded = serde_json::from_value(recorded).unwrap();
        for line in ["git push", "gh pr merge", "nook run"] {
            let decision = old.forbid.check(line, &BTreeMap::new());
            assert!(matches!(decision, Decision::Forbidden(_)), "{line}");
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(18, Event::ConfigRecorded(sample_config()))]
    }
}
