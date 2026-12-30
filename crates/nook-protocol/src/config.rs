//! What applies to the tasks of a project, from its `nook.toml` and the one of the user.
//!
//! Both are read and checked in `nook-core`, which makes one [`Config`] of them. Everything
//! downstream trusts that type.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use nook_shell::Rules;
use serde::{Deserialize, Serialize};

use crate::Error;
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

/// One of the two files that configure a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFile {
    /// `~/.nook/nook.toml`, which applies to every project.
    Home,
    /// The `nook.toml` of the repository.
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

/// The settings that apply to a project, merged from both files.
///
/// [`Agent`], [`Gate`], [`Protect`], [`Rules`], [`RiskRule`], [`RetryRule`], and [`Worktree`]
/// are stored with each task in [`ConfigRecorded`](crate::event::ConfigRecorded), so the rules
/// for fields in [`crate::event`] apply to them.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a setting of its own"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How many tasks may run at once.
    pub max_parallel: NonZeroUsize,
    /// How many tasks may run at once over all projects, if `~/.nook/nook.toml` limits it.
    pub max_parallel_total: Option<NonZeroUsize>,
    /// With how many tasks in Needs review no other one starts, if a file limits it.
    pub max_in_review: Option<NonZeroUsize>,
    /// How many bytes have to be free on each disk that a task writes to before it starts.
    /// With 0, none have to.
    pub min_free_disk: u64,
    /// Whether tasks and gates wait while memory is short.
    pub wait_for_memory: bool,
    /// The coding agents, those of the project first and then in file order. The
    /// first is the default. Empty if neither file has one.
    pub agents: Vec<Agent>,
    /// The gates, in file order and all from one file. Empty if neither file has
    /// one.
    pub gates: Vec<Gate>,
    /// The rules for protected files, those of `~/.nook/nook.toml` first.
    pub protect: Vec<Protect>,
    /// The commands that an agent must not run. The rules of `~/.nook/nook.toml` come
    /// first.
    pub forbid: Rules,
    /// The rules for the risk of a task, those of `~/.nook/nook.toml` first.
    pub risk: Vec<RiskRule>,
    /// Whether Nook pushes a task that passed and opens its pull request on its own.
    pub auto_pull_request: bool,
    /// The labels of the issues on GitHub that Nook follows.
    pub issue_labels: IssueLabels,
    /// The name of the agent for the tasks that a label makes, or `None` for the default one.
    /// There may be no such agent, see [`Config::agent_for_issues`].
    pub issue_agent: Option<String>,
    /// Whether Nook keeps reading the issues on its own.
    pub reads_issues: bool,
    /// Which failures of a task Nook retries by itself, and how often.
    pub retry: RetryRule,
    /// What Nook writes to the issues of the tasks.
    pub issue_writing: IssueWriting,
    /// How task worktrees are created and prepared.
    pub worktree: Worktree,
    /// What runs in a worktree before it is removed. It has to fit the values of
    /// [`Self::env`]. Those are not recorded with a task, so this is not either.
    pub teardown: Option<Teardown>,
    /// The directories with output that the next run makes again, relative to the worktree.
    /// What is written now counts for every task, so it is not recorded with one.
    pub reclaim: Vec<PathBuf>,
    /// Whether a run takes the base branch in before the gates. It is not in
    /// [`Self::worktree`], because a retry goes on with what the worktree was prepared with.
    pub take_in_base: bool,
    /// Environment variables added to, or overriding, the inherited ones.
    pub env: BTreeMap<String, String>,
}

/// What the labels of an issue on GitHub mean. GitHub does not tell labels apart by their
/// case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLabels {
    /// An open issue with it becomes a task.
    pub task: String,
    /// The task of an issue with it is urgent, also if the issue has `low` too.
    pub urgent: String,
    /// The task of an issue with it has a low priority.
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

/// What Nook writes to the issue that a task was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueWriting {
    /// Nothing.
    Off,
    /// One comment for each task, with its state.
    Comment,
    /// The comment, and a label while the task runs or needs a person.
    CommentAndLabels,
}

/// One `[[agent]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    /// The unique, non-empty name of the agent.
    pub name: String,
    /// Which agent it is, so that Nook can do more for it. `None` for any command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The program to run. Never empty.
    pub command: String,
    /// Arguments passed to the program. `{prompt}` is replaced by the caller.
    pub args: Vec<String>,
    /// The arguments for an interactive run, in place of [`Agent::args`]. `None`
    /// for an agent that cannot run interactively.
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
    /// The file that the entry is from.
    pub file: ConfigFile,
}

impl Agent {
    /// The whole text for the agent: [`Agent::prompt`] with `task`, which is
    /// what the user wrote, in place of `{task}`.
    #[must_use]
    pub fn prompt_for(&self, task: &str) -> String {
        self.prompt.replace(TASK, task)
    }

    /// The arguments for an interactive run.
    ///
    /// # Errors
    ///
    /// Fails if the agent has none.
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

    /// What to add to the entry, if the agent has no kind and its command is that of one that
    /// Nook knows.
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

    /// Whether the agent can get a prompt. `talks` says whether the user talks to it.
    #[must_use]
    pub fn takes_prompt(&self, talks: bool) -> bool {
        !talks || self.check_interactive(true).is_ok()
    }

    /// Checks that the agent can run interactively, and that it gets the prompt if
    /// there is one.
    ///
    /// # Errors
    ///
    /// Fails if the agent cannot run interactively, or would not get the prompt.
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

/// What happens if a gate does not pass. The gates run in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFail {
    /// The task is Failed.
    Fail,
    /// A person has to look at the task. For a check of the tests themselves.
    Review,
}

/// One `[[gate]]` entry: a check with a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    /// The unique, non-empty name of the gate.
    pub name: String,
    /// The shell command to run. Never empty.
    pub command: String,
    /// How long the check may take.
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
    /// What happens if the check does not pass.
    pub on_fail: OnFail,
    /// Whether the check runs only while no other exclusive one does, in any
    /// project of the daemon.
    pub exclusive: bool,
    /// The file that the entry is from.
    pub file: ConfigFile,
}

/// One `[[protect]]` entry: files that only people should change. If a task
/// changes one, a person has to look at the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protect {
    /// The patterns of the files. Never empty.
    pub paths: Vec<PathPattern>,
    /// Whether a task that adds such a file counts too.
    pub added: bool,
    /// Why they are protected. Never empty.
    pub reason: String,
    /// The file that the entry is from.
    pub file: ConfigFile,
}

/// How much harm a change does if it is wrong, from the least to the most.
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

/// One `[[risk.rule]]` entry: the risk of a task that changes certain files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskRule {
    /// The patterns of the files. Never empty.
    pub paths: Vec<PathPattern>,
    /// The risk of changing one of them.
    pub level: RiskLevel,
    /// Why the risk has that level. Never empty.
    pub reason: String,
    /// The file that the entry is from.
    pub file: ConfigFile,
}

/// The `[worktree]` section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// The branch task branches start from. `None` means the default branch.
    pub base: Option<String>,
    /// A shell command run once in each new worktree.
    pub setup: Option<String>,
    /// How long `setup` may take.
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
    /// The shell command. Never empty.
    pub command: String,
    /// How long it may take.
    pub timeout: Duration,
}

/// How the terminal UI tells the user that a task needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notify {
    /// Whether it sends a desktop notification.
    pub desktop: bool,
    /// Whether it rings the bell of the terminal.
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
    /// The validated configuration.
    pub config: Config,
    /// The local branch that the `nook.toml` of the repository was read from, which
    /// is the default branch of a project.
    pub branch: String,
    /// The full hash of the commit that the `nook.toml` of the repository was
    /// read from, or that has none.
    pub config_commit: String,
}

impl LoadedConfig {
    /// The local branch that task branches start from: `worktree.base` if the
    /// configuration sets it, else the branch that it was read from.
    #[must_use]
    pub fn base_branch(&self) -> &str {
        self.config.worktree.base.as_deref().unwrap_or(&self.branch)
    }
}

impl Config {
    /// For each agent without a `kind` that probably has one, a sentence that says what to
    /// add. Nook does not take the kind from the command, because a wrapper can have the same
    /// name.
    #[must_use]
    pub fn kind_hints(&self) -> Vec<String> {
        self.agents.iter().filter_map(Agent::kind_hint).collect()
    }

    /// The agent called `name`, or the default one without a name.
    ///
    /// # Errors
    ///
    /// Fails if there is no agent at all, or none has that name.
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

    /// The agent for the tasks that a label makes: the one that `[github.issues]` names, or
    /// the default one if it names none.
    ///
    /// # Errors
    ///
    /// Fails as [`Config::agent`] does, and says which setting names the agent.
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
