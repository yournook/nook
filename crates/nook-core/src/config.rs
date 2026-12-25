//! Loading and validation of `nook.toml`.
//!
//! Two files of the same format can configure a task: `~/.nook/nook.toml`
//! holds what applies to every project, and the `nook.toml` of a repository
//! what applies to that project. Both are optional. The file of the repository
//! is always read from a commit, never from a working tree, so an agent cannot
//! weaken the checks by editing it in its own worktree.
//!
//! Each text is parsed once, here, into [`Settings`], and [`Config::merge`]
//! makes one [`Config`] of them. Everything downstream trusts that type.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

pub use nook_agent::{Kind, Sandbox};
use nook_shell::Rules;
pub use reader::IS_PERSONAL;
use serde::{Deserialize, Serialize};
pub use settings::Settings;

use crate::Error;
use crate::branch::{default_branch_at, resolve_branch};
use crate::event::millis;
use crate::git::git;
use crate::paths::NookDir;
use crate::pattern::PathPattern;
use crate::project::{Project, ProjectName, Registry};
pub use crate::retry::rule::{Failure, RetryRule};

pub(crate) mod event;
mod reader;
mod settings;

pub(crate) const CONFIG_FILE: &str = "nook.toml";

/// Replaced in [`Agent::args`] by the whole text for the agent.
pub(crate) const PROMPT: &str = "{prompt}";
/// Replaced in [`Agent::prompt`] by what the user wrote.
const TASK: &str = "{task}";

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
    pub(crate) fn prompt_for(&self, task: &str) -> String {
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
    pub(crate) fn probable_kind(&self) -> Option<Kind> {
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
    pub(crate) fn takes_prompt(&self, talks: bool) -> bool {
        !talks || self.check_interactive(true).is_ok()
    }

    /// Checks that the agent can run interactively, and that it gets the prompt if
    /// there is one.
    ///
    /// # Errors
    ///
    /// Fails if the agent cannot run interactively, or would not get the prompt.
    pub(crate) fn check_interactive(&self, with_prompt: bool) -> Result<(), Error> {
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
    /// Whether the check also runs when the agent is about to end, see [`crate::during`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub during: bool,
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

/// The `[notify]` section, which only `~/.nook/nook.toml` can have: how the terminal UI
/// tells the user that a task needs them.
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

/// The `[clipboard]` section, which only `~/.nook/nook.toml` can have: what the terminal
/// UI does with the clipboard of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clipboard {
    /// Whether text that is selected with the mouse is copied. Without it, nothing is
    /// selected, and the clipboard is never written, also not for an agent.
    pub copy: bool,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self { copy: true }
    }
}

/// The `[screen]` section, which only `~/.nook/nook.toml` can have: how the terminal UI
/// draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// Whether the mark of what nook runs turns. Without it, the mark stands still.
    pub motion: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Self { motion: true }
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

/// Reads and validates both files and merges them: `~/.nook/nook.toml` as it is
/// now, and the `nook.toml` of `repo` as committed on the local branch `branch`.
/// A file that does not exist has no settings.
///
/// Only `refs/heads/<branch>` is consulted, so a tag or another ref with the
/// same name cannot stand in for the branch. The branch is resolved to a
/// commit first and the file is read from that commit, so a branch that moves
/// meanwhile cannot cause a mismatch. The working tree is never consulted.
/// `repo` is any path inside the repository.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if `branch` is not a local branch. Also fails
/// if a file is not valid, if the one of the repository is not a regular file, if
/// `~/.nook/nook.toml` cannot be read, and if git cannot be run.
pub fn load(nook: &NookDir, repo: &Path, branch: &str) -> Result<LoadedConfig, Error> {
    load_at(nook, repo, branch, resolve_branch(repo, branch)?)
}

/// As [`load`], from `config_commit`, which `branch` points to.
fn load_at(
    nook: &NookDir,
    repo: &Path,
    branch: &str,
    config_commit: String,
) -> Result<LoadedConfig, Error> {
    let project = project_settings(repo, &config_commit)?;
    let config = Config::merge(home_settings(nook)?, project);
    tracing::debug!(%branch, %config_commit, "loaded the configuration");
    Ok(LoadedConfig {
        config,
        branch: branch.to_owned(),
        config_commit,
    })
}

impl LoadedConfig {
    /// The local branch that task branches start from: `worktree.base` if the
    /// configuration sets it, else the branch that it was read from.
    #[must_use]
    pub fn base_branch(&self) -> &str {
        self.config.worktree.base.as_deref().unwrap_or(&self.branch)
    }
}

/// The project `name` and its configuration, from the default branch of its
/// repository and from `~/.nook/nook.toml`.
///
/// # Errors
///
/// Returns the errors of [`Registry::load`], [`Registry::find_by_name`],
/// [`default_branch`](crate::branch::default_branch), and [`load`].
pub fn load_project(nook: &NookDir, name: &ProjectName) -> Result<(Project, LoadedConfig), Error> {
    let project = Registry::load(nook)?.find_by_name(name)?;
    let (branch, commit) = default_branch_at(&project.git_dir)?;
    let loaded = load_at(nook, &project.git_dir, &branch, commit)?;
    Ok((project, loaded))
}

/// Reads and validates `~/.nook/nook.toml`. Without that file, there are no
/// settings for every project.
///
/// # Errors
///
/// Fails if the file cannot be read, also if it is a symbolic link to nothing, and if it
/// is not valid.
pub fn home_settings(nook: &NookDir) -> Result<Settings, Error> {
    let path = nook.config_file();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(Settings::default());
        }
        Err(source) => {
            return Err(Error::failed(
                format!("could not read {}", path.display()),
                source,
            ));
        }
    };
    parse_bytes(ConfigFile::Home, bytes)
}

/// The settings in the `nook.toml` at the root of `commit`, if it has one.
///
/// The daemon asks again and again, and what a commit has never changes. So the settings
/// of the last commit of each repository are kept, which takes no git to read again.
fn project_settings(repo: &Path, commit: &str) -> Result<Settings, Error> {
    static LAST: Mutex<BTreeMap<PathBuf, (String, Settings)>> = Mutex::new(BTreeMap::new());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((of, settings)) = last().get(repo)
        && of == commit
    {
        return Ok(settings.clone());
    }
    let settings = read_project_settings(repo, commit)?;
    last().insert(repo.to_owned(), (commit.to_owned(), settings.clone()));
    Ok(settings)
}

/// Reads and validates the `nook.toml` at the root of `commit`, if it has one.
fn read_project_settings(repo: &Path, commit: &str) -> Result<Settings, Error> {
    let Some(entry) = git(repo, ["ls-tree", "--full-tree", commit, "--", CONFIG_FILE]).line()?
    else {
        return Ok(Settings::default());
    };
    let mode = entry.split_whitespace().next().unwrap_or_default();
    if !matches!(mode, "100644" | "100755") {
        let found = match mode {
            "040000" => "a directory".to_owned(),
            "120000" => "a symbolic link".to_owned(),
            "160000" => "a submodule".to_owned(),
            _ => format!("an entry of mode {mode}"),
        };
        let message = format!("must be a regular file, found {found}");
        return Err(file_issue(ConfigFile::Project, &message));
    }
    let spec = format!("{commit}:{CONFIG_FILE}");
    let bytes = git(repo, ["cat-file", "blob", &spec])
        .find()?
        .unwrap_or_default();
    parse_bytes(ConfigFile::Project, bytes)
}

fn parse_bytes(file: ConfigFile, bytes: Vec<u8>) -> Result<Settings, Error> {
    let text =
        String::from_utf8(bytes).map_err(|_| file_issue(file, "the file is not valid UTF-8"))?;
    Settings::parse(file, &text)
}

/// The [`Config::kind_hints`] of a project with the settings `home` for every project and the
/// `nook.toml` in `root`, the root of a working tree, which the user is about to commit. If
/// that file cannot be read, only `home` counts.
pub(crate) fn kind_hints_in(home: Settings, root: &Path) -> Vec<String> {
    let bytes = fs::read(root.join(CONFIG_FILE)).ok();
    let project = bytes.and_then(|bytes| parse_bytes(ConfigFile::Project, bytes).ok());
    Config::merge(home, project.unwrap_or_default()).kind_hints()
}

/// The configuration that a project gets once the `nook.toml` in `root`, the root of a
/// working tree, is committed as it is now. Without that file, only `~/.nook/nook.toml`
/// counts.
///
/// # Errors
///
/// Fails if a file cannot be read or is not valid.
pub(crate) fn load_as_written(nook: &NookDir, root: &Path) -> Result<Config, Error> {
    let path = root.join(CONFIG_FILE);
    let project = match fs::read(&path) {
        Ok(bytes) => parse_bytes(ConfigFile::Project, bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(source) => {
            return Err(Error::failed(
                format!("could not read {}", path.display()),
                source,
            ));
        }
    };
    Ok(Config::merge(home_settings(nook)?, project))
}

/// Creates a `nook.toml` with the content `text` in `root`, the root of a working tree.
///
/// Returns `false`, and changes nothing, if something of that name exists.
///
/// # Errors
///
/// Fails if the file cannot be written.
pub(crate) fn create(root: &Path, text: &str) -> Result<bool, Error> {
    let path = root.join(CONFIG_FILE);
    // `create_new` never opens an existing file, not even one that appears
    // at the same moment.
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    match created {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(source) => Err(Error::failed(
            format!("could not create {}", path.display()),
            source,
        )),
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
    pub(crate) fn agent_for_issues(&self) -> Result<&Agent, Error> {
        let Some(name) = &self.issue_agent else {
            return self.agent(None);
        };
        self.agent(Some(name))
            .map_err(|error| Error::failed("the `agent` of [github.issues] cannot be used", error))
    }
}

/// An error for a problem with the file as a whole rather than with one key.
fn file_issue(file: ConfigFile, message: &str) -> Error {
    invalid(file, &[format!("{CONFIG_FILE}: {message}")])
}

fn invalid(file: ConfigFile, issues: &[String]) -> Error {
    Error::other(format!("{file} is not valid:\n{}", issues.join("\n")))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use nook_presets::Preset;
    use nook_shell::Decision;
    use nook_test_support::{OTHER_AGENT, TempHome, TestRepo, git};

    use super::{
        Config, ConfigFile, IssueLabels, Kind, LoadedConfig, Notify, OnFail, RiskLevel, Sandbox,
        Settings,
    };
    use crate::Error;
    use crate::paths::NookDir;

    const MINIMAL: &str = r#"
        [[agent]]
        name = "claude"
        command = "claude"

        [[gate]]
        name = "test"
        command = "cargo test"
    "#;

    const FULL: &str = r#"
        max_parallel = 5

        [[agent]]
        name = "claude"
        command = "claude"
        args = ["-p", "{prompt}"]
        interactive_args = ["{prompt}"]
        timeout = "90m"

        [[gate]]
        name = "test"
        command = "cargo test"
        timeout = "15m"

        [[gate]]
        name = "lint"
        command = "cargo clippy"

        [worktree]
        base = "develop"
        setup = "cargo fetch"
        setup_timeout = "20m"
        teardown = "rm -rf /tmp/$NOOK_TASK_ID"
        teardown_timeout = "30s"
        copy = [".env", "config/local.toml"]
        shared = ["target"]
        reclaim = ["dist", "tmp/cache/"]

        [env]
        RUSTC_WRAPPER = "sccache"
    "#;

    fn project(text: &str) -> Result<Settings, Error> {
        Settings::parse(ConfigFile::Project, text)
    }

    /// The configuration of a project without a `~/.nook/nook.toml`.
    fn parse(text: &str) -> Result<Config, Error> {
        project(text).map(|settings| Config::merge(Settings::default(), settings))
    }

    /// Loads the configuration of `repo` without a `~/.nook/nook.toml`.
    fn load(repo: &Path, branch: &str) -> Result<LoadedConfig, Error> {
        let home = TempHome::new();
        super::load(&NookDir::new(home.nook_dir()), repo, branch)
    }

    #[derive(Debug)]
    struct Issue {
        path: String,
        message: String,
    }

    fn issues(text: &str) -> Vec<Issue> {
        issues_in(&parse(text).unwrap_err())
    }

    /// The lines after the first one of the message.
    fn issues_in(error: &Error) -> Vec<Issue> {
        let message = error.to_string();
        let lines = message
            .strip_prefix("the nook.toml of the repository is not valid:\n")
            .unwrap_or_else(|| panic!("expected invalid config, got {error:?}"));
        lines
            .lines()
            .map(|line| {
                let (path, message) = line.split_once(": ").expect(line);
                Issue {
                    path: path.to_owned(),
                    message: message.to_owned(),
                }
            })
            .collect()
    }

    fn issue_paths(text: &str) -> Vec<String> {
        issues(text).into_iter().map(|issue| issue.path).collect()
    }

    #[test]
    fn minimal_config_gets_all_defaults() {
        let config = parse(MINIMAL).expect("minimal config should be valid");
        assert_eq!(config.max_parallel.get(), 3);
        assert_eq!(config.agents[0].command, "claude");
        assert_eq!(config.agents[0].args, Vec::<String>::new());
        assert_eq!(config.agents[0].prompt, "{task}");
        assert_eq!(config.agents[0].timeout, Duration::from_hours(1));
        assert_eq!(config.gates.len(), 1);
        assert_eq!(config.gates[0].name, "test");
        assert_eq!(config.gates[0].command, "cargo test");
        assert_eq!(config.gates[0].timeout, Duration::from_mins(10));
        assert_eq!(config.worktree.base, None);
        assert_eq!(config.worktree.setup, None);
        assert_eq!(config.worktree.setup_timeout, Duration::from_mins(10));
        assert_eq!(config.worktree.copy, Vec::<PathBuf>::new());
        assert_eq!(config.worktree.shared, Vec::<PathBuf>::new());
        assert_eq!(config.env, BTreeMap::new());
    }

    #[test]
    fn full_config_is_read_as_written() {
        let config = parse(FULL).expect("full config should be valid");
        assert_eq!(config.max_parallel.get(), 5);
        assert_eq!(config.agents[0].args, ["-p", "{prompt}"]);
        assert_eq!(config.agents[0].interactive_args().unwrap(), ["{prompt}"]);
        assert_eq!(config.agents[0].timeout, Duration::from_mins(90));
        let checks: Vec<_> = config
            .gates
            .iter()
            .map(|check| (check.name.as_str(), check.timeout.as_secs()))
            .collect();
        assert_eq!(checks, [("test", 15 * 60), ("lint", 10 * 60)]);
        assert_eq!(config.worktree.base.as_deref(), Some("develop"));
        assert_eq!(config.worktree.setup.as_deref(), Some("cargo fetch"));
        assert_eq!(config.worktree.setup_timeout, Duration::from_mins(20));
        let teardown = config.teardown.unwrap();
        assert_eq!(teardown.command, "rm -rf /tmp/$NOOK_TASK_ID");
        assert_eq!(teardown.timeout, Duration::from_secs(30));
        assert_eq!(
            config.worktree.copy,
            [Path::new(".env"), Path::new("config/local.toml")]
        );
        assert_eq!(config.worktree.shared, [Path::new("target")]);
        assert_eq!(config.reclaim, [Path::new("dist"), Path::new("tmp/cache")]);
        assert_eq!(config.env["RUSTC_WRAPPER"], "sccache");
    }

    #[test]
    fn every_invalid_value_is_reported_with_its_key_path() {
        let text = r#"
            max_parallel = 0

            [[agent]]
            name = "claude"
            command = "claude"
            args = ["-p", 1]
            timeout = "soon"

            [[gate]]
            name = "test"
            command = "cargo test"
            timeout = "0m"

            [[gate]]
            name = "test"
            command = ""

            [worktree]
            copy = ["/etc/passwd"]
            shared = ["../outside"]

            [env]
            GOOD = "yes"
            PORT = 8080
            "BAD=NAME" = "x"
        "#;
        let found = issues(text);
        let mut paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        paths.sort_unstable();
        let mut expected = [
            "max_parallel",
            "agent[0].args[1]",
            "agent[0].timeout",
            "gate[0].timeout",
            "gate[1].name",
            "gate[1].command",
            "worktree.copy[0]",
            "worktree.shared[0]",
            "env.BAD=NAME",
            "env.PORT",
        ];
        expected.sort_unstable();
        assert_eq!(paths, expected);
        let zero_timeout = found
            .iter()
            .find(|issue| issue.path == "gate[0].timeout")
            .unwrap();
        assert!(
            zero_timeout.message.contains("greater than zero"),
            "{zero_timeout:?}"
        );
    }

    #[test]
    fn display_lists_every_issue_on_its_own_line() {
        let text = "max_parallel = 0\n[[agent]]\nname = \"a\"\n[[gate]]\nname = \"t\"\n";
        let error = parse(text).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("\nmax_parallel: must be at least 1\n"),
            "{message}"
        );
        assert!(
            message.contains("\nagent[0].command: is required\n"),
            "{message}"
        );
        assert!(
            message.ends_with("\ngate[0].command: is required"),
            "{message}"
        );
    }

    #[test]
    fn unknown_keys_are_rejected_at_every_level() {
        let text = r#"
            parallel = 2

            [[agent]]
            name = "claude"
            command = "claude"
            model = "x"

            [[gate]]
            name = "test"
            command = "cargo test"
            retries = 1

            [worktree]
            brach = "x"
        "#;
        let mut paths = issue_paths(text);
        paths.sort_unstable();
        let mut expected = [
            "parallel",
            "agent[0].model",
            "gate[0].retries",
            "worktree.brach",
        ];
        expected.sort_unstable();
        assert_eq!(paths, expected);
    }

    #[test]
    fn a_variable_that_the_environment_cannot_hold_is_refused() {
        let text =
            "[env]\nVALUE = \"a\\u0000b\"\n\"NA\\u0000ME\" = \"x\"\n\"\" = \"x\"\nOK = \"x\"\n";
        let mut found: Vec<_> = issues(text)
            .into_iter()
            .map(|issue| (issue.path, issue.message))
            .collect();
        found.sort_unstable();
        let name = "variable names must not be empty or contain '=' or NUL";
        let expected = [
            ("env.\"\"", name),
            ("env.NA\0ME", name),
            ("env.VALUE", "must not contain NUL"),
        ];
        assert_eq!(
            found,
            expected.map(|(path, message)| (path.to_owned(), message.to_owned()))
        );
    }

    #[test]
    fn an_entry_cannot_say_which_file_it_is_from() {
        let text = "[[agent]]\nname = \"a\"\ncommand = \"c\"\nfile = \"home\"\n";
        assert_eq!(issue_paths(text), ["agent[0].file"]);
    }

    #[test]
    fn agent_command_is_required_and_not_defaulted() {
        let text = "[[agent]]\nname = \"a\"\nargs = []\n[[gate]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(text), ["agent[0].command"]);
    }

    #[test]
    fn a_file_needs_neither_an_agent_nor_a_gate() {
        for text in ["", "agent = []\ngate = []\n"] {
            let config = parse(text).expect("the file should be valid");
            assert_eq!(config.agents, [], "{text:?}");
            assert_eq!(config.gates, [], "{text:?}");
            for name in [None, Some("claude")] {
                let error = config.agent(name).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "no agent is configured; add an [[agent]] to ~/.nook/nook.toml for every \
                     project, or to the nook.toml of this repository and commit that to the \
                     default branch (nook reads it from there and never from a worktree)"
                );
            }
        }
    }

    /// A setting in `~/.nook/nook.toml`, the same setting in the `nook.toml` of
    /// the project, how to print it, and what applies if it is in neither file,
    /// only in the first, only in the second, and in both.
    type Row<'a> = (&'a str, &'a str, fn(&Config) -> String, [&'a str; 4]);

    fn assert_merged(rows: &[Row<'_>]) {
        for &(home, project, print, expected) in rows {
            let files = [("", ""), (home, ""), ("", project), (home, project)];
            let found = files.map(|(home, project)| {
                let home = Settings::parse(ConfigFile::Home, home).unwrap();
                let project = Settings::parse(ConfigFile::Project, project).unwrap();
                print(&Config::merge(home, project))
            });
            assert_eq!(found, expected, "{home}\n{project}");
        }
    }

    #[test]
    fn of_single_values_and_keys_the_one_of_the_project_is_used() {
        assert_merged(&[
            (
                "max_parallel = 7",
                "max_parallel = 8",
                |config| config.max_parallel.to_string(),
                ["3", "7", "8", "8"],
            ),
            (
                "[worktree]\nbase = \"h\"",
                "[worktree]\nbase = \"p\"",
                |config| config.worktree.base.clone().unwrap_or_default(),
                ["", "h", "p", "p"],
            ),
            (
                "[worktree]\nsetup = \"h\"",
                "[worktree]\nsetup = \"p\"",
                |config| config.worktree.setup.clone().unwrap_or_default(),
                ["", "h", "p", "p"],
            ),
            (
                "[worktree]\nsetup_timeout = \"7s\"",
                "[worktree]\nsetup_timeout = \"8s\"",
                |config| format!("{:?}", config.worktree.setup_timeout),
                ["600s", "7s", "8s", "8s"],
            ),
            (
                "[worktree]\nteardown = \"h\"\nteardown_timeout = \"7s\"",
                "[worktree]\nteardown = \"p\"",
                |config| format!("{:?}", config.teardown),
                [
                    "None",
                    r#"Some(Teardown { command: "h", timeout: 7s })"#,
                    r#"Some(Teardown { command: "p", timeout: 120s })"#,
                    r#"Some(Teardown { command: "p", timeout: 7s })"#,
                ],
            ),
            (
                "[worktree]\nteardown = \"h\"\nteardown_timeout = \"7s\"",
                "[worktree]\nteardown_timeout = \"8s\"",
                |config| format!("{:?}", config.teardown),
                [
                    "None",
                    r#"Some(Teardown { command: "h", timeout: 7s })"#,
                    "None",
                    r#"Some(Teardown { command: "h", timeout: 8s })"#,
                ],
            ),
            (
                "[worktree]\ncopy = [\"h\"]",
                "[worktree]\ncopy = [\"p\"]",
                |config| format!("{:?}", config.worktree.copy),
                ["[]", r#"["h"]"#, r#"["p"]"#, r#"["p"]"#],
            ),
            // A project can turn a list off.
            (
                "[worktree]\nshared = [\"h\"]",
                "[worktree]\nshared = []",
                |config| format!("{:?}", config.worktree.shared),
                ["[]", r#"["h"]"#, "[]", "[]"],
            ),
            (
                "[worktree]\nreclaim = [\"h\"]",
                "[worktree]\nreclaim = [\"p\"]",
                |config| format!("{:?}", config.reclaim),
                ["[]", r#"["h"]"#, r#"["p"]"#, r#"["p"]"#],
            ),
            // Another key of the same section does not count.
            (
                "[worktree]\nbase = \"h\"",
                "[worktree]\nsetup = \"p\"",
                |config| format!("{:?} {:?}", config.worktree.base, config.worktree.setup),
                [
                    "None None",
                    r#"Some("h") None"#,
                    r#"None Some("p")"#,
                    r#"Some("h") Some("p")"#,
                ],
            ),
            (
                "[env]\nA = \"h\"\nB = \"h\"",
                "[env]\nB = \"p\"\nC = \"p\"",
                |config| format!("{:?}", config.env),
                [
                    "{}",
                    r#"{"A": "h", "B": "h"}"#,
                    r#"{"B": "p", "C": "p"}"#,
                    r#"{"A": "h", "B": "p", "C": "p"}"#,
                ],
            ),
        ]);
    }

    #[test]
    fn each_file_can_turn_off_the_pull_requests_of_nook_and_neither_can_turn_them_on() {
        let (off, on) = (
            "[pull_request]\nauto = false",
            "[pull_request]\nauto = true",
        );
        let print = |config: &Config| config.auto_pull_request.to_string();
        assert_merged(&[
            (off, on, print, ["true", "false", "true", "false"]),
            (on, off, print, ["true", "true", "false", "false"]),
        ]);
        assert_eq!(
            issue_paths("[pull_request]\nauto = \"no\"\ndraft = true"),
            ["pull_request.draft", "pull_request.auto"]
        );
    }

    #[test]
    fn the_lower_limit_of_the_tasks_in_review_counts_and_only_home_limits_all_projects() {
        let print = |config: &Config| format!("{:?}", config.max_in_review);
        let (low, high) = ("max_in_review = 2", "max_in_review = 5");
        assert_merged(&[
            (low, high, print, ["None", "Some(2)", "Some(5)", "Some(2)"]),
            (high, low, print, ["None", "Some(5)", "Some(2)", "Some(2)"]),
            (
                "max_parallel_total = 4",
                "",
                |config| format!("{:?}", config.max_parallel_total),
                ["None", "Some(4)", "None", "Some(4)"],
            ),
        ]);
        let found = issues("max_parallel_total = 4\nmax_in_review = 0");
        let found: Vec<_> = { found.iter() }
            .map(|issue| (issue.path.as_str(), issue.message.as_str()))
            .collect();
        let of_home =
            "counts the tasks of every project, so it can only be set in ~/.nook/nook.toml";
        assert_eq!(
            found,
            [
                ("max_parallel_total", of_home),
                ("max_in_review", "must be at least 1"),
            ]
        );
        let zero = Settings::parse(ConfigFile::Home, "max_parallel_total = 0").unwrap_err();
        let zero = zero.to_string();
        assert!(
            zero.ends_with("\nmax_parallel_total: must be at least 1"),
            "{zero}"
        );
    }

    #[test]
    fn only_home_says_how_much_room_the_machine_has_to_have() {
        let print =
            |config: &Config| format!("{} {}", config.min_free_disk, config.wait_for_memory);
        let default = "5000000000 true";
        assert_merged(&[
            (
                "min_free_disk = \"20GB\"\nwait_for_memory = false",
                "",
                print,
                [default, "20000000000 false", default, "20000000000 false"],
            ),
            (
                "min_free_disk = 0",
                "",
                print,
                [default, "0 true", default, "0 true"],
            ),
        ]);
        let found = issues("min_free_disk = 0\nwait_for_memory = true");
        let found: Vec<_> = { found.iter() }
            .map(|issue| (issue.path.as_str(), issue.message.as_str()))
            .collect();
        let of_home = "is about the whole machine, so it can only be set in ~/.nook/nook.toml";
        assert_eq!(
            found,
            [("min_free_disk", of_home), ("wait_for_memory", of_home)]
        );
        for (text, says) in [
            (
                "min_free_disk = 5",
                "\nmin_free_disk: expected a string such as \"5GB\", or 0, found integer",
            ),
            (
                "min_free_disk = \"5 GB\"",
                "\nmin_free_disk: invalid size \"5 GB\": expected a whole number",
            ),
            (
                "wait_for_memory = 1",
                "\nwait_for_memory: expected a boolean, found integer",
            ),
        ] {
            let error = Settings::parse(ConfigFile::Home, text).unwrap_err();
            let error = error.to_string();
            assert!(error.contains(says), "{error}");
        }
    }

    #[test]
    fn issues_are_read_only_if_a_file_turns_it_on_and_the_project_has_the_last_word() {
        let print = |config: &Config| {
            let label = config.reads_issues.then_some(&config.issue_labels.task);
            format!("{label:?}")
        };
        let priorities = |config: &Config| {
            let IssueLabels { urgent, low, .. } = &config.issue_labels;
            format!("{urgent}, {low}")
        };
        let default = "priority: high, priority: low";
        assert_merged(&[
            (
                "[github.issues]\nsync = true",
                "[github.issues]\nsync = false",
                print,
                ["None", r#"Some("nook")"#, "None", "None"],
            ),
            (
                "[github.issues]\nlabel = \"h\"",
                "[github.issues]\nsync = true",
                print,
                ["None", "None", r#"Some("nook")"#, r#"Some("h")"#],
            ),
            (
                "[github.issues]\nsync = true\nlabel = \"h\"",
                "[github.issues]\nlabel = \"p\"",
                print,
                ["None", r#"Some("h")"#, "None", r#"Some("p")"#],
            ),
            (
                "[github.issues]\nurgent_label = \"now\"\nlow_label = \"later\"",
                "[github.issues]\nurgent_label = \"P0\"",
                priorities,
                [default, "now, later", "P0, priority: low", "P0, later"],
            ),
            (
                "[github.issues]\nurgent_label = \"now\"\nlow_label = \"later\"",
                "[github.issues]\nlow_label = \"P3\"",
                priorities,
                [default, "now, later", "priority: high, P3", "now, P3"],
            ),
            (
                "[github.issues]\nagent = \"h\"",
                "[github.issues]\nagent = \"p\"",
                |config| format!("{:?}", config.issue_agent),
                ["None", r#"Some("h")"#, r#"Some("p")"#, r#"Some("p")"#],
            ),
        ]);
        let text = "[github]\nsync = true\n[github.issues]\nsync = 1\nlabel = \"\"\nlabels = []\n\
                    urgent_label = \"\"\nlow_label = \"\"\nagent = \"\"\nwrite = 1\n\
                    write_labels = \"yes\"";
        assert_eq!(
            issue_paths(text),
            [
                "github.sync",
                "github.issues.labels",
                "github.issues.write",
                "github.issues.write_labels",
                "github.issues.sync",
                "github.issues.label",
                "github.issues.urgent_label",
                "github.issues.low_label",
                "github.issues.agent"
            ]
        );
    }

    #[test]
    fn issues_are_written_to_only_if_a_file_turns_it_on_and_none_turns_it_off() {
        let print = |config: &Config| format!("{:?}", config.issue_writing);
        let (on, off) = (
            "[github.issues]\nwrite = true",
            "[github.issues]\nwrite = false",
        );
        let labels = "[github.issues]\nwrite_labels = true";
        let no_labels = "[github.issues]\nwrite_labels = false";
        let both = "[github.issues]\nwrite = true\nwrite_labels = true";
        let all = "CommentAndLabels";
        assert_merged(&[
            (on, off, print, ["Off", "Comment", "Off", "Off"]),
            (off, both, print, ["Off", "Off", all, "Off"]),
            (on, labels, print, ["Off", "Comment", "Off", all]),
            (no_labels, both, print, ["Off", "Off", all, "Comment"]),
        ]);
    }

    /// `[[key]]` entries with these names, whose command is `command`.
    fn entries(key: &str, names: &[&str], command: &str) -> String {
        let entry = |name| format!("[[{key}]]\nname = \"{name}\"\ncommand = \"{command}\"\n");
        names.iter().map(entry).collect()
    }

    #[test]
    fn agents_are_replaced_by_name_and_gates_all_together() {
        assert_merged(&[
            (
                &entries("agent", &["a", "b"], "h"),
                &entries("agent", &["c", "b"], "p"),
                |config| {
                    let agents = config.agents.iter();
                    let lines =
                        agents.map(|it| format!("{} {} {:?}", it.name, it.command, it.file));
                    lines.collect::<Vec<_>>().join("; ")
                },
                [
                    "",
                    "a h Home; b h Home",
                    "c p Project; b p Project",
                    "c p Project; b p Project; a h Home",
                ],
            ),
            (
                &entries("agent", &["a"], "h"),
                &entries("agent", &["b"], "p"),
                |config| {
                    let default = config.agent(None);
                    default.map_or_else(|_| "no agent".to_owned(), |agent| agent.name.clone())
                },
                ["no agent", "a", "b", "b"],
            ),
            (
                &entries("gate", &["a", "b"], "h"),
                &entries("gate", &["b"], "p"),
                |config| {
                    let gates = config.gates.iter();
                    let lines = gates.map(|it| format!("{} {} {:?}", it.name, it.command, it.file));
                    lines.collect::<Vec<_>>().join("; ")
                },
                ["", "a h Home; b h Home", "b p Project", "b p Project"],
            ),
        ]);
    }

    #[test]
    fn the_rules_for_protected_files_of_both_files_apply() {
        assert_merged(&[(
            "[[protect]]\npaths = [\"a\", \"b/**\"]\nreason = \"h\"",
            "[[protect]]\npaths = [\"a\"]\nreason = \"p\"",
            |config| {
                let rules = config.protect.iter();
                let lines = rules.map(|it| {
                    let paths: Vec<_> = it.paths.iter().map(ToString::to_string).collect();
                    format!("{} {} {:?}", paths.join(","), it.reason, it.file)
                });
                lines.collect::<Vec<_>>().join("; ")
            },
            [
                "",
                "a,b/** h Home",
                "a p Project",
                "a,b/** h Home; a p Project",
            ],
        )]);
    }

    #[test]
    fn an_unknown_kind_is_an_error_that_lists_the_known_ones() {
        let kind = Kind::of_template();
        let with = |line: &str| {
            let command = "command = \"claude\"";
            MINIMAL.replace(command, &format!("{command}\n{line}"))
        };
        let known = parse(&with(&format!("kind = {:?}", kind.name()))).unwrap();
        assert_eq!(known.agents[0].kind, Some(kind));
        assert_eq!(parse(MINIMAL).unwrap().agents[0].kind, None);

        let found = issues(&with("kind = \"claude\""));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "agent[0].kind");
        let expected = format!(
            "unknown kind \"claude\", expected one of: {:?}",
            kind.name()
        );
        assert!(found[0].message.starts_with(&expected), "{found:?}");
        assert_eq!(issue_paths(&with("kind = 1")), ["agent[0].kind"]);
    }

    #[test]
    fn a_sandbox_is_on_only_where_it_is_turned_on() {
        let sandbox = |lines: &str| {
            let agent = format!(
                "[[agent]]\nname = \"a\"\ncommand = \"claude\"\nkind = {:?}\n{lines}",
                Kind::of_template().name()
            );
            parse(&agent).unwrap().agents.remove(0).sandbox
        };
        let reaches = |hosts: &[&str]| {
            let hosts = hosts.iter().map(|&host| host.to_owned()).collect();
            Some(Sandbox {
                hosts,
                ..Sandbox::default()
            })
        };
        let hosts = "sandbox_hosts = [\"crates.io\", \"*.example.com\"]";

        assert_eq!(sandbox(""), None);
        assert_eq!(sandbox(&format!("sandbox = false\n{hosts}")), None);
        assert_eq!(sandbox("sandbox = true"), reaches(&[]));
        assert_eq!(
            sandbox(&format!("sandbox = true\n{hosts}")),
            reaches(&["crates.io", "*.example.com"])
        );
        let opens = "sandbox_write = [\"~/.cache/uv\", \"/cache\"]\nsandbox_localhost = true";
        let opened = Sandbox {
            write: vec!["~/.cache/uv".to_owned(), "/cache".to_owned()],
            localhost: true,
            ..Sandbox::default()
        };
        assert_eq!(sandbox(&format!("sandbox = true\n{opens}")), Some(opened));
        assert_eq!(
            sandbox("sandbox = true\nsandbox_localhost = false"),
            reaches(&[])
        );
        assert_eq!(parse(MINIMAL).unwrap().agents[0].sandbox, None);
    }

    #[test]
    fn a_sandbox_that_nook_cannot_turn_on_as_written_is_an_error() {
        let found = |lines: &str| {
            let agent = format!("[[agent]]\nname = \"a\"\ncommand = \"x\"\n{lines}");
            let found = issues(&agent).into_iter();
            found
                .map(|issue| format!("{}: {}", issue.path, issue.message))
                .collect::<Vec<_>>()
        };
        let kind = "kind = \"claude-code\"";

        assert_eq!(
            found("sandbox = true"),
            [
                "agent[0].sandbox: Nook can turn on a sandbox only for an agent whose `kind` has \
                 one, and this one has no `kind`"
            ]
        );
        assert_eq!(
            found(&format!("{kind}\nsandbox_hosts = [\"crates.io\"]")),
            ["agent[0].sandbox_hosts: has no effect without sandbox = true"]
        );
        assert_eq!(
            found(&format!(
                "{kind}\nsandbox_write = [\"/cache\"]\nsandbox_localhost = false"
            )),
            [
                "agent[0].sandbox_write: has no effect without sandbox = true",
                "agent[0].sandbox_localhost: has no effect without sandbox = true"
            ]
        );
        let directory = "must be the path of a directory below / or ~/, such as \"~/.cache/uv\", \
                         without \"..\", \"*\", \"?\", \"[\", or \"]\"";
        assert_eq!(
            found(&format!(
                "{kind}\nsandbox = true\nsandbox_write = [\"/cache\", \"~\"]"
            )),
            [format!("agent[0].sandbox_write[1]: {directory}")]
        );
        assert_eq!(
            found(&format!("{kind}\nsandbox = true\nsandbox_localhost = 1")),
            ["agent[0].sandbox_localhost: expected a boolean, found integer"]
        );
        let host = "must be the name of a host, such as \"crates.io\" or \"*.example.com\", \
                    without a scheme, a port, or a path";
        assert_eq!(
            found(&format!(
                "{kind}\nsandbox = true\nsandbox_hosts = [\"crates.io\", \"https://crates.io\"]"
            )),
            [format!("agent[0].sandbox_hosts[1]: {host}")]
        );
        assert_eq!(
            found(&format!("{kind}\nsandbox = \"yes\"")),
            ["agent[0].sandbox: expected a boolean, found string"]
        );
        // The kind is what is wrong here.
        let unknown = found("kind = \"other\"\nsandbox = true");
        assert_eq!(unknown.len(), 1, "{unknown:?}");
        assert!(unknown[0].starts_with("agent[0].kind: "), "{unknown:?}");
    }

    #[test]
    fn an_agent_is_stored_with_the_name_of_its_kind() {
        let mut agent = parse(MINIMAL).unwrap().agents.remove(0);
        let stored = serde_json::to_value(&agent).unwrap();
        assert_eq!(stored.get("kind"), None);

        agent.kind = Some(Kind::new(&OTHER_AGENT));
        let stored = serde_json::to_value(&agent).unwrap();
        assert_eq!(stored["kind"], "other-agent");
    }

    #[test]
    fn an_agent_that_probably_has_a_kind_gets_a_hint_that_names_its_file() {
        let kind = Kind::of_template();
        let agent = |name: &str, command: &str| {
            format!("[[agent]]\nname = \"{name}\"\ncommand = \"{command}\"\n")
        };
        let home = agent("h", "/opt/bin/claude") + &agent("w", "./claude");
        let project = agent("p", "claude")
            + &agent("k", "claude")
            + &format!("kind = {:?}\n", kind.name())
            + &agent("o", "other");
        let home = Settings::parse(ConfigFile::Home, &home).unwrap();
        let config = Config::merge(
            home,
            super::Settings::parse(ConfigFile::Project, &project).unwrap(),
        );

        let hint = |name: &str, command: &str, place: &str| {
            format!(
                "the agent {name:?} runs {command:?} and has no `kind`: if that is {}, add kind = \
                 {:?} to its [[agent]] in {place}",
                kind.title(),
                kind.name()
            )
        };
        let of_project = "the nook.toml of the repository, and commit it to the default branch";
        assert_eq!(
            config.kind_hints(),
            [
                hint("p", "claude", of_project),
                hint("h", "/opt/bin/claude", "~/.nook/nook.toml"),
            ]
        );
    }

    /// The example of a new `nook.toml` that starts with `first`, up to the next line that is
    /// no comment, with only the lines that set something.
    fn example(first: &str) -> String {
        let presets = [Preset::named("none").unwrap()];
        let none = Path::new("/none");
        let text = nook_presets::draft(none, &presets, |_| false, |_| String::new()).text;
        let lines = text.lines().skip_while(|line| *line != first);
        let lines = lines.map_while(|line| line.strip_prefix("# "));
        let sets = lines.filter(|line| line.contains(" = ") || line.starts_with('['));
        let sets: Vec<_> = sets.collect();
        assert!(!sets.is_empty(), "no {first} in {text}");
        sets.join("\n")
    }

    #[test]
    fn the_worktree_and_the_variables_in_the_template_are_valid() {
        let worktree = format!("[worktree]\n{}", example("# base = \"develop\""));
        let examples = [example("# max_parallel = 3"), worktree, example("# [env]")];
        let config = parse(&examples.join("\n")).unwrap();
        assert_eq!(config.max_parallel.get(), 3);
        assert_eq!(config.worktree.base.as_deref(), Some("develop"));
        assert_eq!(config.worktree.setup.as_deref(), Some("npm ci"));
        assert_eq!(config.worktree.setup_timeout, Duration::from_mins(10));
        assert_eq!(config.worktree.copy, [Path::new(".env")]);
        assert_eq!(config.worktree.shared, [Path::new("data")]);
        assert_eq!(config.env["RUST_BACKTRACE"], "1");
    }

    #[test]
    fn the_gates_in_the_template_are_valid() {
        let gates = parse(&example("# [[gate]]")).unwrap().gates;
        assert_eq!(gates.len(), 1);
        assert_eq!(gates[0].on_fail, OnFail::Fail);
    }

    #[test]
    fn the_rule_for_protected_files_in_the_template_is_valid() {
        let config = parse(&example("# [[protect]]")).unwrap();
        assert_eq!(config.protect.len(), 1);
        assert_eq!(config.protect[0].reason, "Specs are approved by humans");
    }

    #[test]
    fn a_rule_for_protected_files_can_ignore_new_ones() {
        let rule = |line: &str| {
            let text = format!("[[protect]]\npaths = [\"a\"]\nreason = \"r\"\n{line}");
            parse(&text).unwrap().protect[0].added
        };
        assert!(rule(""));
        assert!(rule("added = true"));
        assert!(!rule("added = false"));
        let wrong = "[[protect]]\npaths = [\"a\"]\nreason = \"r\"\nadded = \"no\"";
        assert_eq!(issue_paths(wrong), ["protect[0].added"]);
    }

    #[test]
    fn every_problem_of_a_rule_for_protected_files_is_reported_with_its_key_path() {
        let text = r#"
            [[protect]]

            [[protect]]
            paths = []
            reason = " "

            [[protect]]
            paths = ["docs/**", "docs/[a", "/docs", 1]
            reason = "specs"
            level = "high"

            [[protect]]
            paths = "docs"
            reason = 1
        "#;
        let mut paths = issue_paths(text);
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "protect[0].paths",
                "protect[0].reason",
                "protect[1].paths",
                "protect[1].reason",
                "protect[2].level",
                "protect[2].paths[1]",
                "protect[2].paths[2]",
                "protect[2].paths[3]",
                "protect[3].paths",
                "protect[3].reason",
            ]
        );
        assert_eq!(issue_paths("protect = 1"), ["protect"]);
        assert_eq!(issue_paths("protect = [1]"), ["protect[0]"]);
    }

    /// Whether each command is forbidden: one of the defaults, one of each file, and one
    /// that nothing forbids.
    fn forbidden(config: &Config) -> String {
        let lines = [
            "git push",
            "gh pr merge",
            "nook run",
            "of-home x",
            "of-project x",
            "ls",
        ];
        let forbidden = lines.into_iter().filter(|line| {
            let decision = config.forbid.check(line, &BTreeMap::new());
            matches!(decision, Decision::Forbidden(_))
        });
        forbidden.collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn the_rules_for_forbidden_commands_of_both_files_apply_and_so_do_the_defaults() {
        let rule = |command| format!("[[forbid]]\ncommands = [\"{command}\"]\nreason = \"r\"\n");
        let home = rule("of-home *");
        let off = format!("{home}[forbid_default]\ngit_push = false\ngh = true\nnook = false");
        assert_merged(&[
            (
                &home,
                &rule("of-project"),
                forbidden,
                [
                    "git push; gh pr merge; nook run",
                    "git push; gh pr merge; nook run; of-home x",
                    "git push; gh pr merge; nook run; of-project x",
                    "git push; gh pr merge; nook run; of-home x; of-project x",
                ],
            ),
            // An empty list takes nothing away.
            (
                &off,
                "forbid = []",
                forbidden,
                [
                    "git push; gh pr merge; nook run",
                    "gh pr merge; of-home x",
                    "git push; gh pr merge; nook run",
                    "gh pr merge; of-home x",
                ],
            ),
        ]);
    }

    #[test]
    fn a_project_cannot_turn_a_default_off() {
        let text = "[forbid_default]\ngit_push = false\ngh = false\nnook = false";
        let found = issues(text);
        let mut paths: Vec<_> = found.iter().map(|issue| issue.path.as_str()).collect();
        paths.sort_unstable();
        let expected = ["gh", "git_push", "nook"].map(|key| format!("forbid_default.{key}"));
        assert_eq!(paths, expected);
        for issue in &found {
            assert!(issue.message.contains("~/.nook/nook.toml"), "{issue:?}");
            // The daemon reads it, so it is not one for the program in front of the user.
            assert!(!issue.message.contains(super::IS_PERSONAL), "{issue:?}");
        }
        assert_eq!(issue_paths("[forbid_default]"), ["forbid_default"]);
    }

    #[test]
    fn a_wrong_rule_for_forbidden_commands_is_an_error_that_names_the_file() {
        let text = r#"
            [[forbid]]

            [[forbid]]
            commands = []
            reason = " "

            [[forbid]]
            commands = ["a b", "a && b", 1]
            reason = "r"
            paths = ["a"]
        "#;
        let mut paths = issue_paths(text);
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "forbid[0].commands",
                "forbid[0].reason",
                "forbid[1].commands",
                "forbid[1].reason",
                "forbid[2].commands[1]",
                "forbid[2].commands[2]",
                "forbid[2].paths",
            ]
        );

        let text = "[[forbid]]\ncommands = [\"* push\"]\nreason = \"r\"\n\
                    [forbid_default]\ngh = 1\npush = false";
        let error = Settings::parse(ConfigFile::Home, text).unwrap_err();
        assert_eq!(
            error.to_string(),
            "~/.nook/nook.toml is not valid:\n\
             forbid[0].commands[0]: invalid command \"* push\": can have a `*` only as its last \
             word, where it stands for any further words\n\
             forbid_default.push: unknown key, expected one of: git_push, gh, nook\n\
             forbid_default.gh: expected a boolean, found integer"
        );
    }

    #[test]
    fn the_rule_for_forbidden_commands_in_the_template_is_valid() {
        let config = parse(&example("# [[forbid]]")).unwrap();
        let decision = config
            .forbid
            .check("terraform apply -auto-approve", &BTreeMap::new());
        let Decision::Forbidden(refusal) = decision else {
            panic!("{decision:?}");
        };
        assert_eq!(refusal.rule, "terraform apply *");
        assert_eq!(refusal.reason, "Changes something outside the worktree");
    }

    #[test]
    fn the_risk_rules_of_both_files_apply() {
        assert_merged(&[(
            "[[risk.rule]]\npaths = [\"a\", \"b/**\"]\nlevel = \"low\"\nreason = \"h\"",
            "[[risk.rule]]\npaths = [\"a\"]\nlevel = \"high\"\nreason = \"p\"",
            |config| {
                let lines = config.risk.iter().map(|it| {
                    let paths: Vec<_> = it.paths.iter().map(ToString::to_string).collect();
                    format!(
                        "{} {} {} {:?}",
                        paths.join(","),
                        it.level,
                        it.reason,
                        it.file
                    )
                });
                lines.collect::<Vec<_>>().join("; ")
            },
            [
                "",
                "a,b/** low h Home",
                "a high p Project",
                "a,b/** low h Home; a high p Project",
            ],
        )]);
    }

    #[test]
    fn the_risk_rule_in_the_template_is_valid() {
        let config = parse(&example("# [[risk.rule]]")).unwrap();
        assert_eq!(config.risk.len(), 1);
        assert_eq!(config.risk[0].level, RiskLevel::High);
    }

    #[test]
    fn every_problem_of_a_risk_rule_is_reported_with_its_key_path() {
        let text = r#"
            [[risk.rule]]

            [[risk.rule]]
            paths = []
            level = "High"
            reason = " "

            [[risk.rule]]
            paths = ["docs/**", "docs/[a"]
            level = 3
            reason = "docs"
            score = 1
        "#;
        let mut paths = issue_paths(text);
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                "risk.rule[0].level",
                "risk.rule[0].paths",
                "risk.rule[0].reason",
                "risk.rule[1].level",
                "risk.rule[1].paths",
                "risk.rule[1].reason",
                "risk.rule[2].level",
                "risk.rule[2].paths[1]",
                "risk.rule[2].score",
            ]
        );
        assert_eq!(issue_paths("[[risk]]"), ["risk"]);
        assert_eq!(issue_paths("[risk]\nlevel = \"high\""), ["risk.level"]);
        assert_eq!(issue_paths("[risk]\nrule = 1"), ["risk.rule"]);
        assert_eq!(issue_paths("[risk]\nrule = [1]"), ["risk.rule[0]"]);
    }

    #[test]
    fn an_error_names_the_file_and_the_key_path() {
        let dir = TempHome::new();
        let nook = NookDir::new(dir.nook_dir());
        let repo = dir.path().join("repo");
        init_repo(&repo, Some("max_parallel = 0\n"));
        let load = || super::load(&nook, &repo, "main").unwrap_err();
        let error = load();
        assert_eq!(
            error.to_string(),
            "the nook.toml of the repository is not valid:\nmax_parallel: must be at least 1"
        );

        git(&repo, &["rm", "-q", "nook.toml"]);
        git(&repo, &["commit", "-q", "-m", "remove nook.toml"]);
        std::fs::create_dir(nook.root()).unwrap();
        std::fs::write(nook.config_file(), "[worktree]\nsetup = 1\n").unwrap();
        assert_eq!(
            load().to_string(),
            "~/.nook/nook.toml is not valid:\nworktree.setup: expected a string, found integer"
        );

        // A link to nothing is a mistake, not a missing file.
        std::fs::remove_file(nook.config_file()).unwrap();
        std::os::unix::fs::symlink("nowhere", nook.config_file()).unwrap();
        let error = load();
        assert_eq!(
            error.to_string(),
            format!("could not read {}", nook.config_file().display())
        );
    }

    #[test]
    fn toml_syntax_errors_are_reported() {
        let message = parse("max_parallel = ").unwrap_err().to_string();
        assert!(
            message.starts_with(
                "the nook.toml of the repository is not valid:\n\
                 nook.toml: TOML parse error at line 1"
            ),
            "{message}"
        );
    }

    #[test]
    fn durations_need_a_positive_count_and_a_known_unit() {
        assert_eq!(crate::limit::parse("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(crate::limit::parse("60m"), Ok(Duration::from_secs(3600)));
        assert_eq!(crate::limit::parse("2h"), Ok(Duration::from_secs(7200)));
        for bad in [
            "",
            "m",
            "10",
            "0s",
            "-5m",
            "1.5h",
            "10d",
            "1 m",
            "+3m",
            "10µ",
            "5分",
            "99999999999999999999h",
        ] {
            assert!(
                crate::limit::parse(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    fn init_repo(dir: &Path, nook_toml: Option<&str>) {
        let repo = TestRepo::init(dir);
        match nook_toml {
            Some(text) => repo.write_nook_toml(text),
            None => repo.write("README", "hi"),
        };
        repo.commit("initial");
    }

    #[test]
    fn a_file_that_is_not_committed_is_not_read() {
        let dir = TempHome::new();
        init_repo(dir.path(), None);
        std::fs::write(dir.path().join("nook.toml"), MINIMAL).unwrap();

        let loaded = load(dir.path(), "main").unwrap();
        assert_eq!(loaded.config, parse("").unwrap());
        assert_eq!(
            loaded.config_commit,
            git(dir.path(), &["rev-parse", "main"])
        );
    }

    #[test]
    fn a_commit_is_read_once_and_a_new_one_is_read_again() {
        let dir = TempHome::new();
        init_repo(dir.path(), Some(MINIMAL));
        let first = load(dir.path(), "main").unwrap();
        assert_eq!(first.config, parse(MINIMAL).unwrap());
        // Git cannot read the file of the commit anymore.
        let blob = git(dir.path(), &["rev-parse", "main:nook.toml"]);
        let (directory, file) = blob.split_at(2);
        let object = dir.path().join(".git/objects").join(directory).join(file);
        std::fs::remove_file(object).unwrap();

        assert_eq!(load(dir.path(), "main").unwrap().config, first.config);

        std::fs::write(dir.path().join("nook.toml"), FULL).unwrap();
        git(dir.path(), &["commit", "-q", "-a", "-m", "more settings"]);
        let second = load(dir.path(), "main").unwrap();
        assert_eq!(second.config, parse(FULL).unwrap());
    }

    #[test]
    fn unknown_branch_is_reported() {
        let dir = TempHome::new();
        init_repo(dir.path(), Some(MINIMAL));
        git(dir.path(), &["tag", "only-a-tag"]);
        for branch in ["nope", "", "--all", "only-a-tag", "HEAD", "refs/heads/main"] {
            let error = load(dir.path(), branch).unwrap_err();
            assert!(
                matches!(error, Error::BranchNotFound { .. }),
                "{branch:?}: {error}"
            );
        }
    }

    #[test]
    fn invalid_committed_file_is_reported_with_all_issues() {
        let dir = TempHome::new();
        init_repo(dir.path(), Some("max_parallel = 0\ngate = 1\n"));
        let error = load(dir.path(), "main").unwrap_err();
        let found = issues_in(&error);
        let mut paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["gate", "max_parallel"], "{found:?}");
    }

    #[test]
    fn worktree_edits_have_no_effect() {
        let dir = TempHome::new();
        let repo = dir.path().join("repo");
        let task = dir.path().join("task");
        init_repo(&repo, Some(FULL));
        let head = git(&repo, &["rev-parse", "HEAD"]);
        git(
            &repo,
            &["worktree", "add", "-b", "task", task.to_str().unwrap()],
        );

        let weakened = FULL
            .replace("cargo test", "true")
            .replace("max_parallel = 5", "max_parallel = 99");
        std::fs::write(task.join("nook.toml"), &weakened).unwrap();
        std::fs::write(repo.join("nook.toml"), &weakened).unwrap();

        let loaded = load(&task, "main").unwrap();
        assert_eq!(loaded.config, parse(FULL).unwrap());
        assert_eq!(loaded.config_commit, head);
        assert_eq!(load(&repo, "main").unwrap(), loaded);

        git(&task, &["commit", "-am", "weaken checks"]);
        assert_eq!(load(&task, "main").unwrap(), loaded);
        let on_task = load(&task, "task").unwrap();
        assert_eq!(on_task.config.max_parallel.get(), 99);
        assert_ne!(on_task.config_commit, head);
    }

    #[test]
    fn a_tag_named_like_the_branch_is_ignored() {
        let dir = TempHome::new();
        init_repo(dir.path(), Some(MINIMAL));
        git(dir.path(), &["tag", "main"]);
        std::fs::write(dir.path().join("nook.toml"), FULL).unwrap();
        git(dir.path(), &["commit", "-am", "full config"]);

        let loaded = load(dir.path(), "main").unwrap();
        assert_eq!(loaded.config, parse(FULL).unwrap());
        assert_eq!(
            loaded.config_commit,
            git(dir.path(), &["rev-parse", "refs/heads/main"])
        );
    }

    #[test]
    fn durations_longer_than_a_week_are_rejected() {
        assert_eq!(crate::limit::parse("168h"), Ok(Duration::from_hours(168)));
        assert_eq!(crate::limit::parse("10080m"), Ok(Duration::from_hours(168)));
        for bad in [
            "169h",
            "10081m",
            "604801s",
            "18446744073709551615s",
            "99999999999999999999h",
        ] {
            let message = crate::limit::parse(bad).unwrap_err();
            assert!(
                message.contains("must not exceed 168h"),
                "{bad:?}: {message}"
            );
        }
        let text = MINIMAL.replace(
            "command = \"claude\"",
            "command = \"claude\"\ntimeout = \"169h\"",
        );
        let found = issues(&text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "agent[0].timeout");
        assert!(
            found[0].message.contains("must not exceed 168h"),
            "{:?}",
            found[0]
        );
    }

    fn assert_not_a_regular_file(dir: &Path, found: &str) {
        let issues = issues_in(&load(dir, "main").unwrap_err());
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].path, "nook.toml");
        assert!(
            issues[0].message.contains("must be a regular file")
                && issues[0].message.contains(found),
            "{issues:?}"
        );
    }

    #[test]
    fn nook_toml_that_is_not_a_regular_file_is_rejected() {
        let dir = TempHome::new();
        let repo = dir.path();
        init_repo(repo, None);
        let blob = git(repo, &["hash-object", "-w", "README"]);
        let head = git(repo, &["rev-parse", "HEAD"]);
        for (mode, object, found) in [
            ("120000", &blob, "a symbolic link"),
            ("160000", &head, "a submodule"),
        ] {
            let entry = format!("{mode},{object},nook.toml");
            git(repo, &["update-index", "--add", "--cacheinfo", &entry]);
            git(repo, &["commit", "-m", found]);
            assert_not_a_regular_file(repo, found);
            git(repo, &["rm", "--cached", "-q", "nook.toml"]);
        }
        std::fs::create_dir(repo.join("nook.toml")).unwrap();
        std::fs::write(repo.join("nook.toml/inner.toml"), MINIMAL).unwrap();
        git(repo, &["add", "nook.toml"]);
        git(repo, &["commit", "-m", "directory"]);
        assert_not_a_regular_file(repo, "a directory");
    }

    #[test]
    fn every_duplicate_gate_name_points_at_the_first_use() {
        let text = r#"
            [[agent]]
            name = "claude"
            command = "claude"

            [[gate]]
            name = "a"
            command = "c"

            [[gate]]
            name = "a"
            command = "c"

            [[gate]]
            name = "a"
            command = "c"
        "#;
        let found = issues(text);
        let paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        assert_eq!(paths, ["gate[1].name", "gate[2].name"]);
        for issue in &found {
            assert!(
                issue.message.contains("already used by gate[0]"),
                "{issue:?}"
            );
        }
    }

    #[test]
    fn a_section_of_the_wrong_type_reports_only_the_type() {
        let checks = "[[gate]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(&format!("agent = 1\n{checks}")), ["agent"]);
    }

    #[test]
    fn paths_must_name_something_inside_the_repository() {
        let text =
            format!("{MINIMAL}\n[worktree]\ncopy = [\".\", \"./.env\"]\nshared = [\"./\"]\n");
        let found = issues(&text);
        let paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        assert_eq!(paths, ["worktree.copy[0]", "worktree.shared[0]"]);
        for issue in &found {
            assert!(
                issue
                    .message
                    .contains("must name a file or directory inside the repository"),
                "{issue:?}"
            );
        }
        let text = format!("{MINIMAL}\n[worktree]\ncopy = [\"./.env\"]\n");
        let config = parse(&text).unwrap();
        assert_eq!(config.worktree.copy, [Path::new("./.env")]);
    }

    #[test]
    fn text_values_are_trimmed() {
        let text = r#"
            [[agent]]
            name = "claude"
            command = " claude "
            args = [" -p "]

            [[gate]]
            name = " t"
            command = " cargo test "

            [[gate]]
            name = "t"
            command = "c"
        "#;
        let found = issues(text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "gate[1].name");
        assert!(
            found[0].message.contains("already used by gate[0]"),
            "{:?}",
            found[0]
        );

        let text = r#"
            [[agent]]
            name = "claude"
            command = " claude "
            args = [" -p "]

            [[gate]]
            name = " t "
            command = " cargo test "

            [worktree]
            base = " develop "
            setup = " cargo fetch "

            [env]
            PAD = " x "
        "#;
        let config = parse(text).unwrap();
        assert_eq!(config.agents[0].command, "claude");
        assert_eq!(config.agents[0].args, [" -p "]);
        assert_eq!(config.gates[0].name, "t");
        assert_eq!(config.gates[0].command, "cargo test");
        assert_eq!(config.worktree.base.as_deref(), Some("develop"));
        assert_eq!(config.worktree.setup.as_deref(), Some("cargo fetch"));
        assert_eq!(config.env["PAD"], " x ");
    }

    const TWO_AGENTS: &str = r#"
        [[agent]]
        name = "pstack"
        command = "claude"
        args = ["--", "{prompt}"]
        prompt = "/pstack:poteto-mode {task}"

        [[agent]]
        name = "plain"
        command = "claude"

        [[gate]]
        name = "test"
        command = "cargo test"
        on_fail = "fail"
    "#;

    #[test]
    fn an_agent_is_chosen_by_name_and_the_first_is_the_default() {
        let config = parse(TWO_AGENTS).unwrap();
        assert_eq!(config.agent(None).unwrap().name, "pstack");
        assert_eq!(config.agent(Some("plain")).unwrap().name, "plain");
        let error = config.agent(Some("other")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "no agent named \"other\", only \"pstack\", \"plain\", in nook.toml and \
             ~/.nook/nook.toml"
        );
    }

    #[test]
    fn only_the_home_file_sets_how_the_user_is_notified() {
        let home = |text: &str| Settings::parse(ConfigFile::Home, text).unwrap().notify;
        let notify = |desktop, sound| Notify { desktop, sound };
        assert_eq!(home(""), notify(true, true));
        assert_eq!(home("[notify]\ndesktop = false"), notify(false, true));
        assert_eq!(home("[notify]\nsound = false"), notify(true, false));

        let wrong = "[notify]\nsound = \"loud\"\nvolume = 3";
        let error = Settings::parse(ConfigFile::Home, wrong).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("notify.sound: expected a boolean"),
            "{message}"
        );
        assert!(message.contains("notify.volume: unknown key"), "{message}");

        for (text, paths) in [
            (
                "[notify]\ndesktop = true\nsound = false",
                &["notify.desktop", "notify.sound"][..],
            ),
            ("[notify]", &["notify"]),
            ("notify = true", &["notify"]),
        ] {
            assert_eq!(issue_paths(text), paths, "{text}");
            let message = &issues(text)[0].message;
            assert!(message.contains("~/.nook/nook.toml"), "{message}");
        }
    }

    #[test]
    fn only_the_home_file_turns_copying_off() {
        let copy = |text: &str| {
            let settings = Settings::parse(ConfigFile::Home, text).unwrap();
            settings.clipboard.copy
        };
        assert!(copy(""));
        assert!(copy("[clipboard]\ncopy = true"));
        assert!(!copy("[clipboard]\ncopy = false"));

        let wrong = "[clipboard]\ncopy = \"no\"\npaste = true";
        let message = Settings::parse(ConfigFile::Home, wrong)
            .unwrap_err()
            .to_string();
        for part in [
            "clipboard.copy: expected a boolean",
            "clipboard.paste: unknown key",
        ] {
            assert!(message.contains(part), "{message}");
        }

        let in_a_repository = "[clipboard]\ncopy = false";
        assert_eq!(issue_paths(in_a_repository), ["clipboard.copy"]);
        let message = &issues(in_a_repository)[0].message;
        assert!(message.contains("~/.nook/nook.toml"), "{message}");
    }

    #[test]
    fn only_the_home_file_turns_the_question_for_a_newer_version_off() {
        let check = |text: &str| {
            let settings = Settings::parse(ConfigFile::Home, text).unwrap();
            settings.update.check
        };
        assert!(check(""));
        assert!(check("[update]\ncheck = true"));
        assert!(!check("[update]\ncheck = false"));

        // No file says where an update comes from, least of all that of a repository.
        let text = "[update]\ncheck = 1\nurl = \"https://example.com\"";
        let message = Settings::parse(ConfigFile::Home, text)
            .unwrap_err()
            .to_string();
        for part in [
            "update.check: expected a boolean",
            "update.url: unknown key",
        ] {
            assert!(message.contains(part), "{message}");
        }
        assert_eq!(issue_paths(text), ["update.check", "update.url"]);
        let message = &issues(text)[0].message;
        assert!(message.contains("~/.nook/nook.toml"), "{message}");
    }

    #[test]
    fn only_the_home_file_turns_the_motion_off() {
        let motion = |text: &str| {
            let settings = Settings::parse(ConfigFile::Home, text).unwrap();
            settings.screen.motion
        };
        assert!(motion(""));
        assert!(motion("[screen]"));
        assert!(motion("[screen]\nmotion = true"));
        assert!(!motion("[screen]\nmotion = false"));

        let wrong = "[screen]\nmotion = \"slow\"\nspeed = 3";
        let message = Settings::parse(ConfigFile::Home, wrong)
            .unwrap_err()
            .to_string();
        for part in [
            "screen.motion: expected a boolean",
            "screen.speed: unknown key",
        ] {
            assert!(message.contains(part), "{message}");
        }

        let in_a_repository = "[screen]\nmotion = false";
        assert_eq!(issue_paths(in_a_repository), ["screen.motion"]);
        let message = &issues(in_a_repository)[0].message;
        assert!(message.contains("~/.nook/nook.toml"), "{message}");
    }

    #[test]
    fn the_task_is_put_into_the_prompt_once_and_unchanged() {
        let text = MINIMAL.replace(
            "command = \"claude\"",
            "command = \"claude\"\nargs = [\"{prompt}\"]\nprompt = \"/skill {task} (be brief)\"",
        );
        let config = parse(&text).unwrap();
        let task = " a {task} and a {prompt}, \"two\" 'quotes'\n\n\tmore lines \n";
        assert_eq!(
            config.agents[0].prompt_for(task),
            "/skill  a {task} and a {prompt}, \"two\" 'quotes'\n\n\tmore lines \n (be brief)"
        );
        let plain = parse(MINIMAL).unwrap();
        assert_eq!(plain.agents[0].prompt_for(task), task);
    }

    #[test]
    fn a_gate_fails_the_task_unless_it_says_otherwise() {
        let on_fail = |text: &str| parse(text).unwrap().gates[0].on_fail;
        assert_eq!(on_fail(MINIMAL), OnFail::Fail);
        assert_eq!(on_fail(TWO_AGENTS), OnFail::Fail);
        let review = TWO_AGENTS.replace("\"fail\"", "\"review\"");
        assert_eq!(on_fail(&review), OnFail::Review);
    }

    #[test]
    fn a_gate_is_exclusive_only_if_it_says_so() {
        let gate = |line: &str| {
            let text = TWO_AGENTS.replace("on_fail = \"fail\"", line);
            parse(&text).unwrap().gates.remove(0)
        };
        assert!(!gate("").exclusive);
        assert!(!gate("exclusive = false").exclusive);
        assert!(gate("exclusive = true").exclusive);
    }

    #[test]
    fn a_gate_runs_before_the_agent_ends_only_if_it_says_so() {
        let gate = |line: &str| {
            let text = TWO_AGENTS.replace("on_fail = \"fail\"", line);
            parse(&text).unwrap().gates.remove(0)
        };
        assert!(!gate("").during);
        assert!(!gate("during = false").during);
        assert!(gate("during = true").during);
        // Nothing new is recorded for a project that does not use it.
        let recorded = |line: &str| serde_json::to_value(gate(line)).unwrap();
        assert_eq!(recorded("").get("during"), None);
        assert_eq!(recorded("during = true")["during"], true);
    }

    #[test]
    fn invalid_entries_of_the_lists_are_reported_with_their_key_path() {
        let cases = [
            ("name = \"plain\"", "name = \"pstack\"", "agent[1].name"),
            ("{task}", "the task", "agent[0].prompt"),
            ("/pstack:poteto-mode {task}", " ", "agent[0].prompt"),
            ("{prompt}", "prompt", "agent[0].args"),
            ("\"fail\"", "\"explode\"", "gate[0].on_fail"),
            ("\"fail\"", "1", "gate[0].on_fail"),
            (
                "on_fail = \"fail\"",
                "exclusive = \"yes\"",
                "gate[0].exclusive",
            ),
            ("on_fail = \"fail\"", "during = \"yes\"", "gate[0].during"),
        ];
        for (valid, invalid, path) in cases {
            let text = TWO_AGENTS.replace(valid, invalid);
            assert_eq!(issue_paths(&text), [path], "{invalid}");
        }
        let interactive =
            "args = [\"{prompt}\"]\ninteractive_args = [\"chat\"]\nprompt = \"{task}\"";
        let text = format!("[[agent]]\nname = \"a\"\ncommand = \"a\"\n{interactive}\n");
        assert_eq!(issue_paths(&text), ["agent[0].interactive_args"]);
    }

    #[test]
    fn the_format_of_phase_1_is_rejected_with_the_new_one() {
        let text = r#"
            [agent]
            command = "claude"
            args = ["-p", "{prompt}"]

            [[gate.check]]
            name = "test"
            command = "cargo test"
        "#;
        let found = issues(text);
        let paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        assert_eq!(paths, ["agent", "gate"]);
        assert!(
            found[0].message.contains("write [[agent]]"),
            "{:?}",
            found[0]
        );
        assert!(found[0].message.contains("`name`"), "{:?}", found[0]);
        assert!(
            found[1].message.contains("write [[gate]]"),
            "{:?}",
            found[1]
        );

        let text = format!("{MINIMAL}\n[[gate.check]]\nname = \"lint\"\ncommand = \"c\"\n");
        let found = issues(&text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "gate[0].check");
        assert!(
            found[0].message.contains("write [[gate]]"),
            "{:?}",
            found[0]
        );
    }

    #[test]
    fn only_a_missing_file_counts_as_one_without_settings() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let root = home.path().join("root");
        fs::create_dir(&root).unwrap();
        let load = || super::load_as_written(&nook, &root);
        assert_eq!(load().unwrap().gates, []);

        // It is there, but it cannot be read.
        let file = root.join("nook.toml");
        fs::create_dir(&file).unwrap();
        let error = load().unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("could not read {}", file.display())),
            "{error}"
        );
    }
}
