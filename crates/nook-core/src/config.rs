//! Loading and validation of `nook.toml`.
//!
//! The file is always read from a commit of the repository, never from a
//! working tree, so an agent cannot weaken the checks by editing it in its
//! own worktree. The text is parsed once, here, into [`Config`]. Everything
//! downstream trusts that type.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use toml::{Table, Value};

use crate::Error;

const CONFIG_FILE: &str = "nook.toml";
const DEFAULT_MAX_PARALLEL: NonZeroUsize = NonZeroUsize::new(3).unwrap();
const DEFAULT_AGENT_TIMEOUT: Duration = Duration::from_hours(1);
const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_mins(10);
const MAX_DURATION: Duration = Duration::from_hours(168);

/// The validated contents of `nook.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How many tasks may run at once.
    pub max_parallel: NonZeroUsize,
    /// How to run the coding agent.
    pub agent: Agent,
    /// The gate checks, in file order. Never empty.
    pub checks: Vec<Check>,
    /// How task worktrees are created and prepared.
    pub worktree: Worktree,
    /// Environment variables added to, or overriding, the inherited ones.
    pub env: BTreeMap<String, String>,
}

/// The `[agent]` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The program to run. Never empty.
    pub command: String,
    /// Arguments passed to the program. `{prompt}` is replaced by the caller.
    pub args: Vec<String>,
    /// How long one agent run may take.
    pub timeout: Duration,
}

/// One `[[gate.check]]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// The unique, non-empty name of the check.
    pub name: String,
    /// The shell command to run. Never empty.
    pub command: String,
    /// How long the check may take.
    pub timeout: Duration,
}

/// The `[worktree]` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// The branch task branches start from. `None` means the default branch.
    pub base: Option<String>,
    /// A shell command run once in each new worktree.
    pub setup: Option<String>,
    /// Files copied from the original repository. Relative, without `..`.
    pub copy: Vec<PathBuf>,
    /// Directories symlinked from the original repository. Relative, without `..`.
    pub shared: Vec<PathBuf>,
}

/// A configuration that was read from a specific commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedConfig {
    /// The validated configuration.
    pub config: Config,
    /// The full hash of the commit the configuration was read from.
    pub base_commit: String,
}

/// One problem found in `nook.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    /// The key path of the problem, such as `gate.check[1].timeout`.
    pub path: String,
    /// What is wrong with it.
    pub message: String,
}

impl fmt::Display for ConfigIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// Reads and validates `nook.toml` as committed on the local branch `branch`.
///
/// Only `refs/heads/<branch>` is consulted, so a tag or another ref with the
/// same name cannot stand in for the branch. The branch is resolved to a
/// commit first and the file is read from that commit, so a branch that moves
/// meanwhile cannot cause a mismatch. The working tree is never consulted.
/// `repo` is any path inside the repository.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if `branch` is not a local branch,
/// [`Error::ConfigNotFound`] if its commit has no `nook.toml` at its root,
/// [`Error::InvalidConfig`] if the file is not a regular file or is not valid,
/// and [`Error::Git`] if git cannot be run.
pub fn load(repo: &Path, branch: &str) -> Result<LoadedConfig, Error> {
    let base_commit = resolve_branch(repo, branch)?;
    let entry = git_line(
        repo,
        &["ls-tree", "--full-tree", &base_commit, "--", CONFIG_FILE],
    )?
    .ok_or_else(|| Error::ConfigNotFound {
        branch: branch.to_owned(),
    })?;
    let mode = entry.split_whitespace().next().unwrap_or_default();
    if !matches!(mode, "100644" | "100755") {
        let found = match mode {
            "040000" => "a directory".to_owned(),
            "120000" => "a symbolic link".to_owned(),
            "160000" => "a submodule".to_owned(),
            _ => format!("an entry of mode {mode}"),
        };
        return Err(file_issue(format!("must be a regular file, found {found}")));
    }
    let spec = format!("{base_commit}:{CONFIG_FILE}");
    let bytes = git(repo, &["cat-file", "blob", &spec])?.unwrap_or_default();
    let text = String::from_utf8(bytes)
        .map_err(|_| file_issue("the file is not valid UTF-8".to_owned()))?;
    let config = Config::parse(&text)?;
    tracing::debug!(%branch, %base_commit, "loaded {CONFIG_FILE}");
    Ok(LoadedConfig {
        config,
        base_commit,
    })
}

/// Returns the name of the repository's default branch.
///
/// Only local refs are consulted and nothing is fetched. The candidates, in
/// order, are the branch `origin/HEAD` points to, `init.defaultBranch`,
/// `main` and `master`. The first one that exists as a local branch wins.
///
/// # Errors
///
/// Returns [`Error::DefaultBranchNotFound`] if none of them exists, and
/// [`Error::Git`] if git cannot be run.
pub fn default_branch(repo: &Path) -> Result<String, Error> {
    let origin_head = git_line(
        repo,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )?
    .and_then(|target| {
        target
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned)
    });
    let configured = git_line(repo, &["config", "--get", "init.defaultBranch"])?;
    let fallbacks = ["main", "master"].map(str::to_owned);
    for name in [origin_head, configured]
        .into_iter()
        .flatten()
        .chain(fallbacks)
    {
        if resolve_branch(repo, &name).is_ok() {
            return Ok(name);
        }
    }
    Err(Error::DefaultBranchNotFound)
}

/// Resolves the local branch `branch` to the full hash of its commit.
fn resolve_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let not_found = || Error::BranchNotFound {
        branch: branch.to_owned(),
    };
    if branch.is_empty() || branch.starts_with('-') {
        return Err(not_found());
    }
    let spec = format!("refs/heads/{branch}^{{commit}}");
    git_line(repo, &["rev-parse", "--verify", "--quiet", &spec])?.ok_or_else(not_found)
}

/// Variables that would make git use a repository other than the one `-C`
/// points to, when inherited from the environment.
const GIT_LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Runs git in `repo`. Returns `None` when git exits with status 1, which the
/// commands used here reserve for "not found".
fn git(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Error> {
    let failure = |detail: String| Error::Git {
        command: args.join(" "),
        detail,
    };
    let mut command = Command::new("git");
    for var in GIT_LOCATION_VARS {
        command.env_remove(var);
    }
    let output = command
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|error| failure(error.to_string()))?;
    if output.status.success() {
        Ok(Some(output.stdout))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err(failure(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// Like [`git`], but returns the trimmed output and treats empty output as "not found".
fn git_line(repo: &Path, args: &[&str]) -> Result<Option<String>, Error> {
    Ok(git(repo, args)?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .filter(|line| !line.is_empty()))
}

impl Config {
    /// Parses and validates the text of a `nook.toml`.
    ///
    /// Every problem found is reported, not just the first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidConfig`] if the text is not valid TOML or does
    /// not describe a valid configuration.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let root: Table = text
            .parse()
            .map_err(|error: toml::de::Error| file_issue(error.to_string()))?;
        let mut reader = Reader::default();
        let config = reader.config(&root);
        if reader.issues.is_empty() {
            Ok(config)
        } else {
            Err(Error::InvalidConfig(reader.issues))
        }
    }
}

/// An error for a problem with the file as a whole rather than with one key.
fn file_issue(message: String) -> Error {
    Error::InvalidConfig(vec![ConfigIssue {
        path: CONFIG_FILE.to_owned(),
        message,
    }])
}

fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_owned()
    } else {
        format!("{parent}.{key}")
    }
}

fn parse_duration(text: &str) -> Result<Duration, String> {
    let invalid = || {
        format!(
            "invalid duration {text:?}: expected a positive whole number followed by \
             s, m or h, such as \"90s\", \"10m\" or \"2h\""
        )
    };
    let mut chars = text.chars();
    let unit_secs: u64 = match chars.next_back() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        _ => return Err(invalid()),
    };
    let digits = chars.as_str();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let too_long = || format!("invalid duration {text:?}: must not exceed 168h");
    let count: u64 = digits.parse().map_err(|_| too_long())?;
    if count == 0 {
        return Err(format!(
            "invalid duration {text:?}: must be greater than zero"
        ));
    }
    count
        .checked_mul(unit_secs)
        .map(Duration::from_secs)
        .filter(|duration| *duration <= MAX_DURATION)
        .ok_or_else(too_long)
}

/// Walks the parsed TOML and collects every problem, instead of stopping at
/// the first one. Each reader returns a usable default after recording an
/// issue, and the caller discards the result if any issue was recorded.
#[derive(Default)]
struct Reader {
    issues: Vec<ConfigIssue>,
}

impl Reader {
    fn issue(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(ConfigIssue {
            path: path.into(),
            message: message.into(),
        });
    }

    fn config(&mut self, root: &Table) -> Config {
        self.unknown_keys(
            Some(root),
            "",
            &["max_parallel", "agent", "gate", "worktree", "env"],
        );
        Config {
            max_parallel: self.max_parallel(root),
            agent: self.agent(root),
            checks: self.checks(root),
            worktree: self.worktree(root),
            env: self.env(root),
        }
    }

    fn max_parallel(&mut self, root: &Table) -> NonZeroUsize {
        let Some(count) = self.get(
            Some(root),
            "",
            "max_parallel",
            "an integer",
            Value::as_integer,
        ) else {
            return DEFAULT_MAX_PARALLEL;
        };
        usize::try_from(count)
            .ok()
            .and_then(NonZeroUsize::new)
            .unwrap_or_else(|| {
                self.issue("max_parallel", "must be at least 1");
                DEFAULT_MAX_PARALLEL
            })
    }

    fn agent(&mut self, root: &Table) -> Agent {
        let table = self.table(Some(root), "", "agent");
        if table.is_none() && root.contains_key("agent") {
            // Present but not a table: only the type was reported.
            return Agent {
                command: String::new(),
                args: Vec::new(),
                timeout: DEFAULT_AGENT_TIMEOUT,
            };
        }
        self.unknown_keys(table, "agent", &["command", "args", "timeout"]);
        Agent {
            command: self.required_text(table, "agent", "command"),
            args: self
                .strings(table, "agent", "args")
                .into_iter()
                .map(|(_, arg)| arg)
                .collect(),
            timeout: self.duration(table, "agent", "timeout", DEFAULT_AGENT_TIMEOUT),
        }
    }

    fn checks(&mut self, root: &Table) -> Vec<Check> {
        let gate = self.table(Some(root), "", "gate");
        self.unknown_keys(gate, "gate", &["check"]);
        let entries = self.get(gate, "gate", "check", "an array of tables", Value::as_array);
        let missing = match (gate, entries) {
            (_, Some(entries)) => entries.is_empty(),
            (Some(gate), None) => !gate.contains_key("check"),
            // `gate` is absent, or it is not a table and was already reported.
            (None, None) => !root.contains_key("gate"),
        };
        if missing {
            self.issue(
                "gate.check",
                "at least one [[gate.check]] entry is required",
            );
        }

        let mut checks: Vec<Check> = Vec::new();
        let mut first_seen: HashMap<String, usize> = HashMap::new();
        for (index, entry) in entries.into_iter().flatten().enumerate() {
            let path = format!("gate.check[{index}]");
            let Some(table) = entry.as_table() else {
                self.issue(
                    path,
                    format!("expected a table, found {}", entry.type_str()),
                );
                continue;
            };
            self.unknown_keys(Some(table), &path, &["name", "command", "timeout"]);
            let name = self.required_text(Some(table), &path, "name");
            if !name.is_empty() {
                let first = *first_seen.entry(name.clone()).or_insert(index);
                if first != index {
                    self.issue(
                        join(&path, "name"),
                        format!(
                            "duplicate check name {name:?}, already used by gate.check[{first}]"
                        ),
                    );
                }
            }
            checks.push(Check {
                name,
                command: self.required_text(Some(table), &path, "command"),
                timeout: self.duration(Some(table), &path, "timeout", DEFAULT_CHECK_TIMEOUT),
            });
        }
        checks
    }

    fn worktree(&mut self, root: &Table) -> Worktree {
        let table = self.table(Some(root), "", "worktree");
        self.unknown_keys(table, "worktree", &["base", "setup", "copy", "shared"]);
        Worktree {
            base: self.text(table, "worktree", "base"),
            setup: self.text(table, "worktree", "setup"),
            copy: self.relative_paths(table, "worktree", "copy"),
            shared: self.relative_paths(table, "worktree", "shared"),
        }
    }

    fn env(&mut self, root: &Table) -> BTreeMap<String, String> {
        let table = self.table(Some(root), "", "env");
        let mut env = BTreeMap::new();
        for (key, value) in table.into_iter().flatten() {
            let path = if key.is_empty() {
                "env.\"\"".to_owned()
            } else {
                join("env", key)
            };
            if key.is_empty() || key.contains(['=', '\0']) {
                self.issue(
                    path,
                    "variable names must not be empty or contain '=' or NUL",
                );
            } else if let Some(text) = value.as_str() {
                if text.contains('\0') {
                    self.issue(path, "must not contain NUL");
                } else {
                    env.insert(key.clone(), text.to_owned());
                }
            } else {
                self.issue(
                    path,
                    format!("expected a string, found {}", value.type_str()),
                );
            }
        }
        env
    }

    fn unknown_keys(&mut self, table: Option<&Table>, path: &str, known: &[&str]) {
        for key in table.into_iter().flat_map(Table::keys) {
            if !known.contains(&key.as_str()) {
                self.issue(
                    join(path, key),
                    format!("unknown key, expected one of: {}", known.join(", ")),
                );
            }
        }
    }

    /// Reads `key` from `table` with `pick`, which returns `None` for a value of the wrong type.
    fn get<'a, T>(
        &mut self,
        table: Option<&'a Table>,
        path: &str,
        key: &str,
        expected: &str,
        pick: fn(&'a Value) -> Option<T>,
    ) -> Option<T> {
        let value = table?.get(key)?;
        let picked = pick(value);
        if picked.is_none() {
            self.issue(
                join(path, key),
                format!("expected {expected}, found {}", value.type_str()),
            );
        }
        picked
    }

    fn table<'a>(&mut self, table: Option<&'a Table>, path: &str, key: &str) -> Option<&'a Table> {
        self.get(table, path, key, "a table", Value::as_table)
    }

    /// An optional string that, when present, must not be blank. Returns it trimmed.
    fn text(&mut self, table: Option<&Table>, path: &str, key: &str) -> Option<String> {
        let text = self
            .get(table, path, key, "a string", Value::as_str)?
            .trim();
        if text.is_empty() {
            self.issue(join(path, key), "must not be empty");
            return None;
        }
        Some(text.to_owned())
    }

    /// A string that must be present and not blank. Returns an empty string after reporting.
    fn required_text(&mut self, table: Option<&Table>, path: &str, key: &str) -> String {
        if !table.is_some_and(|table| table.contains_key(key)) {
            self.issue(join(path, key), "is required");
            return String::new();
        }
        self.text(table, path, key).unwrap_or_default()
    }

    /// An array of strings, each paired with the key path of its element.
    fn strings(&mut self, table: Option<&Table>, path: &str, key: &str) -> Vec<(String, String)> {
        let list_path = join(path, key);
        let mut strings = Vec::new();
        for (index, item) in self
            .get(table, path, key, "an array", Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let item_path = format!("{list_path}[{index}]");
            match item.as_str() {
                Some(text) => strings.push((item_path, text.to_owned())),
                None => self.issue(
                    item_path,
                    format!("expected a string, found {}", item.type_str()),
                ),
            }
        }
        strings
    }

    /// An array of paths that must stay inside the repository.
    fn relative_paths(&mut self, table: Option<&Table>, path: &str, key: &str) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for (item_path, text) in self.strings(table, path, key) {
            let candidate = Path::new(&text);
            let first_bad = candidate.components().find(|part| {
                matches!(
                    part,
                    Component::RootDir | Component::Prefix(_) | Component::ParentDir
                )
            });
            if text.is_empty() {
                self.issue(item_path, "must not be empty");
            } else if first_bad == Some(Component::ParentDir) {
                self.issue(item_path, "must not contain a `..` component");
            } else if first_bad.is_some() {
                self.issue(item_path, "must be a relative path");
            } else if !candidate
                .components()
                .any(|part| matches!(part, Component::Normal(_)))
            {
                self.issue(
                    item_path,
                    "must name a file or directory inside the repository",
                );
            } else {
                paths.push(candidate.to_path_buf());
            }
        }
        paths
    }

    fn duration(
        &mut self,
        table: Option<&Table>,
        path: &str,
        key: &str,
        default: Duration,
    ) -> Duration {
        let Some(text) = self.get(table, path, key, "a string such as \"10m\"", Value::as_str)
        else {
            return default;
        };
        parse_duration(text).unwrap_or_else(|message| {
            self.issue(join(path, key), message);
            default
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use super::{Config, ConfigIssue, GIT_LOCATION_VARS, default_branch, load, parse_duration};
    use crate::Error;

    const MINIMAL: &str = r#"
        [agent]
        command = "claude"

        [[gate.check]]
        name = "test"
        command = "cargo test"
    "#;

    const FULL: &str = r#"
        max_parallel = 5

        [agent]
        command = "claude"
        args = ["-p", "{prompt}"]
        timeout = "90m"

        [[gate.check]]
        name = "test"
        command = "cargo test"
        timeout = "15m"

        [[gate.check]]
        name = "lint"
        command = "cargo clippy"

        [worktree]
        base = "develop"
        setup = "cargo fetch"
        copy = [".env", "config/local.toml"]
        shared = ["target"]

        [env]
        RUSTC_WRAPPER = "sccache"
    "#;

    fn issues(text: &str) -> Vec<ConfigIssue> {
        match Config::parse(text) {
            Err(Error::InvalidConfig(issues)) => issues,
            other => panic!("expected invalid config, got {other:?}"),
        }
    }

    fn issue_paths(text: &str) -> Vec<String> {
        issues(text).into_iter().map(|issue| issue.path).collect()
    }

    #[test]
    fn minimal_config_gets_all_defaults() {
        let config = Config::parse(MINIMAL).expect("minimal config should be valid");
        assert_eq!(config.max_parallel.get(), 3);
        assert_eq!(config.agent.command, "claude");
        assert_eq!(config.agent.args, Vec::<String>::new());
        assert_eq!(config.agent.timeout, Duration::from_hours(1));
        assert_eq!(config.checks.len(), 1);
        assert_eq!(config.checks[0].name, "test");
        assert_eq!(config.checks[0].command, "cargo test");
        assert_eq!(config.checks[0].timeout, Duration::from_mins(10));
        assert_eq!(config.worktree.base, None);
        assert_eq!(config.worktree.setup, None);
        assert_eq!(config.worktree.copy, Vec::<PathBuf>::new());
        assert_eq!(config.worktree.shared, Vec::<PathBuf>::new());
        assert_eq!(config.env, BTreeMap::new());
    }

    #[test]
    fn full_config_is_read_as_written() {
        let config = Config::parse(FULL).expect("full config should be valid");
        assert_eq!(config.max_parallel.get(), 5);
        assert_eq!(config.agent.args, ["-p", "{prompt}"]);
        assert_eq!(config.agent.timeout, Duration::from_mins(90));
        let checks: Vec<_> = config
            .checks
            .iter()
            .map(|check| (check.name.as_str(), check.timeout.as_secs()))
            .collect();
        assert_eq!(checks, [("test", 15 * 60), ("lint", 10 * 60)]);
        assert_eq!(config.worktree.base.as_deref(), Some("develop"));
        assert_eq!(config.worktree.setup.as_deref(), Some("cargo fetch"));
        assert_eq!(
            config.worktree.copy,
            [Path::new(".env"), Path::new("config/local.toml")]
        );
        assert_eq!(config.worktree.shared, [Path::new("target")]);
        assert_eq!(config.env["RUSTC_WRAPPER"], "sccache");
    }

    #[test]
    fn every_invalid_value_is_reported_with_its_key_path() {
        let text = r#"
            max_parallel = 0

            [agent]
            command = "claude"
            args = ["-p", 1]
            timeout = "soon"

            [[gate.check]]
            name = "test"
            command = "cargo test"
            timeout = "0m"

            [[gate.check]]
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
            "agent.args[1]",
            "agent.timeout",
            "gate.check[0].timeout",
            "gate.check[1].name",
            "gate.check[1].command",
            "worktree.copy[0]",
            "worktree.shared[0]",
            "env.BAD=NAME",
            "env.PORT",
        ];
        expected.sort_unstable();
        assert_eq!(paths, expected);
        let zero_timeout = found
            .iter()
            .find(|issue| issue.path == "gate.check[0].timeout")
            .unwrap();
        assert!(
            zero_timeout.message.contains("greater than zero"),
            "{zero_timeout}"
        );
    }

    #[test]
    fn display_lists_every_issue_on_its_own_line() {
        let error = Config::parse("max_parallel = 0\n[agent]\n").unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("\nmax_parallel: must be at least 1\n"),
            "{message}"
        );
        assert!(
            message.contains("\nagent.command: is required\n"),
            "{message}"
        );
        assert!(
            message.ends_with("gate.check: at least one [[gate.check]] entry is required"),
            "{message}"
        );
    }

    #[test]
    fn unknown_keys_are_rejected_at_every_level() {
        let text = r#"
            parallel = 2

            [agent]
            command = "claude"
            model = "x"

            [gate]
            level = 1

            [[gate.check]]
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
            "agent.model",
            "gate.level",
            "gate.check[0].retries",
            "worktree.brach",
        ];
        expected.sort_unstable();
        assert_eq!(paths, expected);
    }

    #[test]
    fn agent_command_is_required_and_not_defaulted() {
        let text = "[agent]\nargs = []\n[[gate.check]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(text), ["agent.command"]);
        let text = "[[gate.check]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(text), ["agent.command"]);
    }

    #[test]
    fn at_least_one_check_is_required() {
        let text = "[agent]\ncommand = \"claude\"\n";
        assert_eq!(issue_paths(text), ["gate.check"]);
        let text = "[agent]\ncommand = \"claude\"\n[gate]\ncheck = []\n";
        assert_eq!(issue_paths(text), ["gate.check"]);
    }

    #[test]
    fn toml_syntax_errors_are_reported() {
        let found = issues("max_parallel = ");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "nook.toml");
        assert_ne!(found[0].message, "");
    }

    #[test]
    fn durations_need_a_positive_count_and_a_known_unit() {
        assert_eq!(parse_duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_duration("60m"), Ok(Duration::from_secs(3600)));
        assert_eq!(parse_duration("2h"), Ok(Duration::from_secs(7200)));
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
            assert!(parse_duration(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        for var in GIT_LOCATION_VARS {
            command.env_remove(var);
        }
        let output = command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git should run");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn init_repo(dir: &Path, nook_toml: Option<&str>) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-b", "main"]);
        match nook_toml {
            Some(text) => {
                std::fs::write(dir.join("nook.toml"), text).unwrap();
            }
            None => std::fs::write(dir.join("README"), "hi").unwrap(),
        }
        git(dir, &["add", "."]);
        git(dir, &["commit", "-m", "initial"]);
    }

    #[test]
    fn missing_file_tells_the_user_to_commit_one() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path(), None);
        std::fs::write(dir.path().join("nook.toml"), MINIMAL).unwrap();

        let error = load(dir.path(), "main").unwrap_err();
        assert!(
            matches!(&error, Error::ConfigNotFound { branch } if branch == "main"),
            "{error}"
        );
        let message = error.to_string();
        assert!(message.contains("commit one"), "{message}");
        assert!(message.contains("\"main\""), "{message}");
    }

    #[test]
    fn unknown_branch_is_reported() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path(), Some("max_parallel = 0\n"));
        let error = load(dir.path(), "main").unwrap_err();
        let Error::InvalidConfig(found) = error else {
            panic!("expected invalid config");
        };
        let mut paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            ["agent.command", "gate.check", "max_parallel"],
            "{found:?}"
        );
    }

    #[test]
    fn worktree_edits_have_no_effect() {
        let dir = tempfile::tempdir().unwrap();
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
        assert_eq!(loaded.config, Config::parse(FULL).unwrap());
        assert_eq!(loaded.base_commit, head);
        assert_eq!(load(&repo, "main").unwrap(), loaded);

        git(&task, &["commit", "-am", "weaken checks"]);
        assert_eq!(load(&task, "main").unwrap(), loaded);
        let on_task = load(&task, "task").unwrap();
        assert_eq!(on_task.config.max_parallel.get(), 99);
        assert_ne!(on_task.base_commit, head);
    }

    #[test]
    fn default_branch_prefers_main_and_falls_back_to_master() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path(), Some(MINIMAL));
        assert_eq!(default_branch(dir.path()).unwrap(), "main");

        git(dir.path(), &["branch", "-m", "main", "master"]);
        assert_eq!(default_branch(dir.path()).unwrap(), "master");

        git(dir.path(), &["branch", "-m", "master", "trunk"]);
        assert!(matches!(
            default_branch(dir.path()),
            Err(Error::DefaultBranchNotFound)
        ));
        git(dir.path(), &["config", "init.defaultBranch", "trunk"]);
        assert_eq!(default_branch(dir.path()).unwrap(), "trunk");
    }

    #[test]
    fn default_branch_follows_origin_head_only_when_the_local_branch_exists() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path(), Some(MINIMAL));
        git(dir.path(), &["branch", "develop"]);

        git(
            dir.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        assert_eq!(default_branch(dir.path()).unwrap(), "develop");

        git(
            dir.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/gone",
            ],
        );
        assert_eq!(default_branch(dir.path()).unwrap(), "main");
    }

    #[test]
    fn a_tag_named_like_the_branch_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path(), Some(MINIMAL));
        git(dir.path(), &["tag", "main"]);
        std::fs::write(dir.path().join("nook.toml"), FULL).unwrap();
        git(dir.path(), &["commit", "-am", "full config"]);

        let loaded = load(dir.path(), "main").unwrap();
        assert_eq!(loaded.config, Config::parse(FULL).unwrap());
        assert_eq!(
            loaded.base_commit,
            git(dir.path(), &["rev-parse", "refs/heads/main"])
        );
    }

    #[test]
    fn durations_longer_than_a_week_are_rejected() {
        assert_eq!(parse_duration("168h"), Ok(Duration::from_hours(168)));
        assert_eq!(parse_duration("10080m"), Ok(Duration::from_hours(168)));
        for bad in [
            "169h",
            "10081m",
            "604801s",
            "18446744073709551615s",
            "99999999999999999999h",
        ] {
            let message = parse_duration(bad).unwrap_err();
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
        assert_eq!(found[0].path, "agent.timeout");
        assert!(
            found[0].message.contains("must not exceed 168h"),
            "{}",
            found[0]
        );
    }

    fn assert_not_a_regular_file(dir: &Path, found: &str) {
        match load(dir, "main") {
            Err(Error::InvalidConfig(issues)) => {
                assert_eq!(issues.len(), 1, "{issues:?}");
                assert_eq!(issues[0].path, "nook.toml");
                assert!(
                    issues[0].message.contains("must be a regular file")
                        && issues[0].message.contains(found),
                    "{}",
                    issues[0]
                );
            }
            other => panic!("expected invalid config for {found}, got {other:?}"),
        }
    }

    #[test]
    fn nook_toml_that_is_not_a_regular_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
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
    fn every_duplicate_check_name_points_at_the_first_use() {
        let text = r#"
            [agent]
            command = "claude"

            [[gate.check]]
            name = "a"
            command = "c"

            [[gate.check]]
            name = "a"
            command = "c"

            [[gate.check]]
            name = "a"
            command = "c"
        "#;
        let found = issues(text);
        let paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        assert_eq!(paths, ["gate.check[1].name", "gate.check[2].name"]);
        for issue in &found {
            assert!(
                issue.message.contains("already used by gate.check[0]"),
                "{issue}"
            );
        }
    }

    #[test]
    fn a_section_of_the_wrong_type_reports_only_the_type() {
        let checks = "[[gate.check]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(&format!("agent = 1\n{checks}")), ["agent"]);
        assert_eq!(issue_paths(checks), ["agent.command"]);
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
                "{issue}"
            );
        }
        let text = format!("{MINIMAL}\n[worktree]\ncopy = [\"./.env\"]\n");
        let config = Config::parse(&text).unwrap();
        assert_eq!(config.worktree.copy, [Path::new("./.env")]);
    }

    #[test]
    fn text_values_are_trimmed() {
        let text = r#"
            [agent]
            command = " claude "
            args = [" -p "]

            [[gate.check]]
            name = " t"
            command = " cargo test "

            [[gate.check]]
            name = "t"
            command = "c"
        "#;
        let found = issues(text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "gate.check[1].name");
        assert!(
            found[0].message.contains("already used by gate.check[0]"),
            "{}",
            found[0]
        );

        let text = r#"
            [agent]
            command = " claude "
            args = [" -p "]

            [[gate.check]]
            name = " t "
            command = " cargo test "

            [worktree]
            base = " develop "
            setup = " cargo fetch "

            [env]
            PAD = " x "
        "#;
        let config = Config::parse(text).unwrap();
        assert_eq!(config.agent.command, "claude");
        assert_eq!(config.agent.args, [" -p "]);
        assert_eq!(config.checks[0].name, "t");
        assert_eq!(config.checks[0].command, "cargo test");
        assert_eq!(config.worktree.base.as_deref(), Some("develop"));
        assert_eq!(config.worktree.setup.as_deref(), Some("cargo fetch"));
        assert_eq!(config.env["PAD"], " x ");
    }
}
