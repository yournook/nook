//! The `nook.toml` of a project and the one of the user are read and checked in `nook-core`, which
//! makes one [`Config`] of them. Everything downstream trusts that type.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use nook_shell::Rules;
use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::base::SettingsFrom;
use crate::event::millis;
use crate::pattern::PathPattern;
pub use crate::retry::rule::{Failure, RetryRule};

pub use nook_agent::{Kind, Sandbox};

pub use reader::IS_PERSONAL;

pub mod event;
pub mod reader;

/// Replaced in [`Agent::args`] by the whole text for the agent.
pub const PROMPT: &str = "{prompt}";
/// Replaced in [`Agent::prompt`] by what the user wrote.
pub const TASK: &str = "{task}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFile {
    /// `~/.nook/nook.toml`, which applies to every project.
    Home,
    Project,
}

impl fmt::Display for ConfigFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Home => "~/.nook/nook.toml",
            Self::Project => "the nook.toml of the repository",
        })
    }
}

/// Merged from both files.
///
/// [`Agent`], [`Gate`], [`Protect`], [`Rules`], [`RiskRule`], [`RetryRule`], and [`Worktree`] are
/// stored with each task in [`ConfigRecorded`](crate::event::ConfigRecorded), so the rules for
/// fields in [`crate::event`] apply to them.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a setting of its own"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub max_parallel: NonZeroUsize,
    /// Over all projects, if `~/.nook/nook.toml` limits it.
    pub max_parallel_total: Option<NonZeroUsize>,
    /// With how many tasks in Needs review no other one starts, if a file limits it.
    pub max_in_review: Option<NonZeroUsize>,
    /// In bytes, on each disk that a task writes to before it starts. With 0, nothing has to be
    /// free.
    pub min_free_disk: u64,
    pub wait_for_memory: bool,
    /// Those of the project first and then in file order. The first is the default. Empty if
    /// neither file has one.
    pub agents: Vec<Agent>,
    /// In file order and all from one file. Empty if neither file has one.
    pub gates: Vec<Gate>,
    /// The rules of `~/.nook/nook.toml` come first.
    pub protect: Vec<Protect>,
    /// The rules of `~/.nook/nook.toml` come first.
    pub forbid: Rules,
    /// The rules of `~/.nook/nook.toml` come first.
    pub risk: Vec<RiskRule>,
    pub auto_pull_request: bool,
    /// Whether Nook merges what passed by itself. Without `auto_pull_request`, it does nothing.
    pub auto_merge: bool,
    pub issue_labels: IssueLabels,
    /// This is `None` for the default agent. There may be no agent of this name, see
    /// [`Config::agent_for_issues`].
    pub issue_agent: Option<String>,
    pub reads_issues: bool,
    pub retry: RetryRule,
    pub issue_writing: IssueWriting,
    pub worktree: Worktree,
    /// What runs in a worktree before it is removed. It has to fit the values of
    /// [`Self::env`]. Those are not recorded with a task, so this is not either.
    pub teardown: Option<Teardown>,
    /// Relative to the worktree. What is written now counts for every task, so it is not recorded
    /// with one.
    pub reclaim: Vec<PathBuf>,
    /// This is not in [`Self::worktree`], because a retry goes on with what the worktree was
    /// prepared with.
    pub take_in_base: bool,
    pub env: BTreeMap<String, String>,
}

/// GitHub does not tell labels apart by their case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLabels {
    /// An open issue with it becomes a task.
    pub task: String,
    /// The task is urgent also if the issue has `low` too.
    pub urgent: String,
    pub low: String,
}

impl Default for IssueLabels {
    fn default() -> Self {
        Self {
            task: "nook".to_owned(),
            urgent: "priority: high".to_owned(),
            low: "priority: low".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueWriting {
    Off,
    /// One comment for each task, with its state.
    Comment,
    /// The comment, and a label while the task runs or needs a person.
    CommentAndLabels,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    /// This is unique and not empty.
    pub name: String,
    /// Nook can do more for an agent that it knows. `None` for any command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// This is never empty.
    pub command: String,
    pub args: Vec<String>,
    /// In place of [`Agent::args`]. `None` for an agent that cannot run interactively.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive_args: Option<Vec<String>>,
    /// The sandbox for its commands, also in a conversation. Only an agent whose kind has one
    /// can have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sandbox>,
    /// The text around `{task}`, which it always contains.
    pub prompt: String,
    /// How long one agent run may take, or in an interactive run, how long it may go
    /// without input or output.
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
    pub file: ConfigFile,
}

impl Agent {
    #[must_use]
    pub fn prompt_for(&self, task: &str) -> String {
        self.prompt.replace(TASK, task)
    }

    pub fn interactive_args(&self) -> Result<&[String], Error> {
        self.interactive_args.as_deref().ok_or_else(|| {
            Error::other(format!(
                "the agent {:?} cannot run interactively: add `interactive_args` to its [[agent]] \
                 in {}, such as interactive_args = [\"{{prompt}}\"]{}",
                self.name,
                self.file,
                self.commit_it()
            ))
        })
    }

    /// What else the user has to do after a change of the entry.
    fn commit_it(&self) -> &'static str {
        match self.file {
            ConfigFile::Home => "",
            ConfigFile::Project => ", and commit it to the default branch",
        }
    }

    /// The kind of the agent, or the one that it probably is if it has none.
    #[must_use]
    pub fn probable_kind(&self) -> Option<Kind> {
        self.kind.or_else(|| Kind::suggested(&self.command))
    }

    /// This is `None` if the agent has a kind, or if Nook does not know its command.
    fn kind_hint(&self) -> Option<String> {
        if self.kind.is_some() {
            return None;
        }
        let kind = self.probable_kind()?;
        Some(format!(
            "the agent {:?} runs {:?} and has no `kind`: if that is {}, add kind = {:?} to its \
             [[agent]] in {}{}",
            self.name,
            self.command,
            kind.title(),
            kind.name(),
            self.file,
            self.commit_it()
        ))
    }

    /// If `talks`, the user talks to the agent.
    #[must_use]
    pub fn takes_prompt(&self, talks: bool) -> bool {
        !talks || self.check_interactive(true).is_ok()
    }

    pub fn check_interactive(&self, with_prompt: bool) -> Result<(), Error> {
        let args = self.interactive_args()?;
        if with_prompt && !args.iter().any(|arg| arg.contains(PROMPT)) {
            return Err(Error::other(format!(
                "the agent {:?} does not get a prompt when it runs interactively: start it without \
                 one, or add \"{{prompt}}\" to its `interactive_args` in {}",
                self.name, self.file
            )));
        }
        Ok(())
    }
}

/// The gates run in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFail {
    Fail,
    /// For a check of the tests themselves.
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    /// This is unique and not empty.
    pub name: String,
    /// A shell command, never empty.
    pub command: String,
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
    pub on_fail: OnFail,
    /// No other exclusive check runs then, in any project of the daemon.
    pub exclusive: bool,
    pub file: ConfigFile,
}

/// One `[[protect]]` entry. If a task changes such a file, a person has to look at the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protect {
    /// Never empty.
    pub paths: Vec<PathPattern>,
    /// Whether a task that adds such a file counts too.
    pub added: bool,
    /// Never empty.
    pub reason: String,
    pub file: ConfigFile,
}

/// From the least to the most harm.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, strum::Display,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    /// A person has to look at the task.
    High,
}

impl RiskLevel {
    /// What a person reads.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::High => say!("High", as "a risk"),
            Self::Medium => say!("Medium", as "a risk"),
            Self::Low => say!("Low", as "a risk"),
        }
    }
}

/// One `[[risk.rule]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskRule {
    /// Never empty.
    pub paths: Vec<PathPattern>,
    pub level: RiskLevel,
    /// Never empty.
    pub reason: String,
    pub file: ConfigFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// This is `None` for the default branch.
    pub base: Option<String>,
    /// A shell command run once in each new worktree.
    pub setup: Option<String>,
    #[serde(rename = "setup_timeout_ms", with = "millis")]
    pub setup_timeout: Duration,
    /// Files copied from the original repository. Relative, without `..`.
    pub copy: Vec<PathBuf>,
    /// Directories symlinked from the original repository. Relative, without `..`.
    pub shared: Vec<PathBuf>,
}

/// `worktree.teardown` and `worktree.teardown_timeout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Teardown {
    /// Never empty.
    pub command: String,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notify {
    pub desktop: bool,
    pub sound: bool,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            desktop: true,
            sound: true,
        }
    }
}

/// A configuration whose project part was read from a specific commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedConfig {
    pub config: Config,
    /// This is the default branch of a project.
    pub branch: String,
    /// The full hash. The `nook.toml` was read from this commit, or it has none.
    pub config_commit: String,
    /// `None` if that commit is the one here and on GitHub, or if nobody knows the one there.
    pub settings_from: Option<SettingsFrom>,
}

impl LoadedConfig {
    #[must_use]
    pub fn base_branch(&self) -> &str {
        self.config.worktree.base.as_deref().unwrap_or(&self.branch)
    }
}

impl Config {
    /// Nook does not take the kind from the command, because a wrapper can have the same name.
    #[must_use]
    pub fn kind_hints(&self) -> Vec<String> {
        self.agents.iter().filter_map(Agent::kind_hint).collect()
    }

    /// Without a name, this is the default agent.
    pub fn agent(&self, name: Option<&str>) -> Result<&Agent, Error> {
        let default = self.agents.first().ok_or_else(|| {
            Error::other(
                "no agent is configured; add an [[agent]] to ~/.nook/nook.toml for every project, \
                 or to the nook.toml of this repository and commit that to the default branch \
                 (nook reads it from there and never from a worktree)",
            )
        })?;
        let Some(name) = name else {
            return Ok(default);
        };
        self.agents
            .iter()
            .find(|agent| agent.name == name)
            .ok_or_else(|| {
                let known: Vec<_> = self
                    .agents
                    .iter()
                    .map(|agent| format!("{:?}", agent.name))
                    .collect();
                Error::other(format!(
                    "no agent named {name:?}, only {}, in nook.toml and ~/.nook/nook.toml",
                    known.join(", ")
                ))
            })
    }

    pub fn agent_for_issues(&self) -> Result<&Agent, Error> {
        let Some(name) = &self.issue_agent else {
            return self.agent(None);
        };
        self.agent(Some(name))
            .map_err(|error| Error::failed("the `agent` of [github.issues] cannot be used", error))
    }
}

#[cfg(test)]
mod tests;
