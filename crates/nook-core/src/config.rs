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
mod tests;
