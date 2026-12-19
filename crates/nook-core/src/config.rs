//! Loading and validation of `nook.toml`.
//!
//! The file is always read from a commit of the repository, never from a
//! working tree, so an agent cannot weaken the checks by editing it in its
//! own worktree. The text is parsed once, here, into [`Config`]. Everything
//! downstream trusts that type.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reader::Reader;
use toml::Table;

use crate::Error;
use crate::branch::resolve_branch;
use crate::git::{git, git_line};

mod reader;

const CONFIG_FILE: &str = "nook.toml";
const TEMPLATE: &str = include_str!("template.toml");

/// Replaced in [`Agent::args`] by the whole text for the agent.
pub(crate) const PROMPT: &str = "{prompt}";
/// Replaced in [`Agent::prompt`] by what the user wrote.
const TASK: &str = "{task}";

/// The validated contents of `nook.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How many tasks may run at once.
    pub max_parallel: NonZeroUsize,
    /// The coding agents, in file order. Never empty. The first is the default.
    pub agents: Vec<Agent>,
    /// The gates, in file order. Never empty.
    pub gates: Vec<Gate>,
    /// How task worktrees are created and prepared.
    pub worktree: Worktree,
    /// Environment variables added to, or overriding, the inherited ones.
    pub env: BTreeMap<String, String>,
}

/// One `[[agent]]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The unique, non-empty name of the agent.
    pub name: String,
    /// The program to run. Never empty.
    pub command: String,
    /// Arguments passed to the program. `{prompt}` is replaced by the caller.
    pub args: Vec<String>,
    /// The text around `{task}`, which it always contains.
    pub prompt: String,
    /// How long one agent run may take.
    pub timeout: Duration,
}

impl Agent {
    /// The whole text for the agent: [`Agent::prompt`] with `task`, which is
    /// what the user wrote, in place of `{task}`.
    #[must_use]
    pub fn prompt_for(&self, task: &str) -> String {
        self.prompt.replace(TASK, task)
    }
}

/// One `[[gate]]` entry: a check with a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    /// The unique, non-empty name of the gate.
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
    /// How long `setup` may take.
    pub setup_timeout: Duration,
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
    pub config_commit: String,
}

/// One problem found in `nook.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    /// The key path of the problem, such as `gate[1].timeout`.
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
    let config_commit = resolve_branch(repo, branch)?;
    let entry = git_line(
        repo,
        &["ls-tree", "--full-tree", &config_commit, "--", CONFIG_FILE],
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
    let spec = format!("{config_commit}:{CONFIG_FILE}");
    let bytes = git(repo, &["cat-file", "blob", &spec])?.unwrap_or_default();
    let text = String::from_utf8(bytes)
        .map_err(|_| file_issue("the file is not valid UTF-8".to_owned()))?;
    let config = Config::parse(&text)?;
    tracing::debug!(%branch, %config_commit, "loaded {CONFIG_FILE}");
    Ok(LoadedConfig {
        config,
        config_commit,
    })
}

/// Creates a template `nook.toml` in `root`, the root of a working tree.
///
/// Returns `false`, and changes nothing, if something of that name exists.
///
/// # Errors
///
/// Returns [`Error::CreateConfig`] if the file cannot be written.
pub fn create_template(root: &Path) -> Result<bool, Error> {
    let path = root.join(CONFIG_FILE);
    // `create_new` never opens an existing file, not even one that appears
    // at the same moment.
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(TEMPLATE.as_bytes()));
    match created {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(source) => Err(Error::CreateConfig { path, source }),
    }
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

    /// The agent called `name`, or the default one without a name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AgentNotFound`] if no agent has that name.
    ///
    /// # Panics
    ///
    /// Panics if `agents` is empty, which it never is after [`Config::parse`].
    pub fn agent(&self, name: Option<&str>) -> Result<&Agent, Error> {
        let Some(name) = name else {
            return Ok(&self.agents[0]);
        };
        self.agents
            .iter()
            .find(|agent| agent.name == name)
            .ok_or_else(|| Error::AgentNotFound {
                name: name.to_owned(),
                known: self.agents.iter().map(|agent| agent.name.clone()).collect(),
            })
    }
}

/// An error for a problem with the file as a whole rather than with one key.
fn file_issue(message: String) -> Error {
    Error::InvalidConfig(vec![ConfigIssue {
        path: CONFIG_FILE.to_owned(),
        message,
    }])
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::reader::parse_duration;
    use super::{Config, ConfigIssue, load};
    use crate::Error;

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
        let config = Config::parse(FULL).expect("full config should be valid");
        assert_eq!(config.max_parallel.get(), 5);
        assert_eq!(config.agents[0].args, ["-p", "{prompt}"]);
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
            "{zero_timeout}"
        );
    }

    #[test]
    fn display_lists_every_issue_on_its_own_line() {
        let error = Config::parse("max_parallel = 0\n[[agent]]\nname = \"a\"\n").unwrap_err();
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
            message.ends_with("gate: at least one [[gate]] entry is required"),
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
    fn agent_command_is_required_and_not_defaulted() {
        let text = "[[agent]]\nname = \"a\"\nargs = []\n[[gate]]\nname = \"t\"\ncommand = \"c\"\n";
        assert_eq!(issue_paths(text), ["agent[0].command"]);
    }

    #[test]
    fn at_least_one_agent_and_one_gate_are_required() {
        for text in ["", "agent = []\ngate = []\n"] {
            assert_eq!(issue_paths(text), ["agent", "gate"], "{text:?}");
        }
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

    fn init_repo(dir: &Path, nook_toml: Option<&str>) {
        let repo = TestRepo::init(dir);
        match nook_toml {
            Some(text) => repo.write_nook_toml(text),
            None => repo.write("README", "hi"),
        };
        repo.commit("initial");
    }

    #[test]
    fn missing_file_tells_the_user_to_commit_one() {
        let dir = TempHome::new();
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
        init_repo(dir.path(), Some("max_parallel = 0\n"));
        let error = load(dir.path(), "main").unwrap_err();
        let Error::InvalidConfig(found) = error else {
            panic!("expected invalid config");
        };
        let mut paths: Vec<&str> = found.iter().map(|issue| issue.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["agent", "gate", "max_parallel"], "{found:?}");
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
        assert_eq!(loaded.config, Config::parse(FULL).unwrap());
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
        assert_eq!(loaded.config, Config::parse(FULL).unwrap());
        assert_eq!(
            loaded.config_commit,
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
        assert_eq!(found[0].path, "agent[0].timeout");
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
            assert!(issue.message.contains("already used by gate[0]"), "{issue}");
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
            "{}",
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
        let config = Config::parse(text).unwrap();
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
        let config = Config::parse(TWO_AGENTS).unwrap();
        assert_eq!(config.agent(None).unwrap().name, "pstack");
        assert_eq!(config.agent(Some("plain")).unwrap().name, "plain");
        let error = config.agent(Some("other")).unwrap_err();
        assert!(matches!(error, Error::AgentNotFound { .. }), "{error:?}");
        let message = error.to_string();
        for name in ["\"other\"", "\"pstack\"", "\"plain\""] {
            assert!(message.contains(name), "{message}");
        }
    }

    #[test]
    fn the_task_is_put_into_the_prompt_once_and_unchanged() {
        let text = MINIMAL.replace(
            "command = \"claude\"",
            "command = \"claude\"\nargs = [\"{prompt}\"]\nprompt = \"/skill {task} (be brief)\"",
        );
        let config = Config::parse(&text).unwrap();
        let task = " a {task} and a {prompt}, \"two\" 'quotes'\n\n\tmore lines \n";
        assert_eq!(
            config.agents[0].prompt_for(task),
            "/skill  a {task} and a {prompt}, \"two\" 'quotes'\n\n\tmore lines \n (be brief)"
        );
        let plain = Config::parse(MINIMAL).unwrap();
        assert_eq!(plain.agents[0].prompt_for(task), task);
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
        ];
        for (valid, invalid, path) in cases {
            let text = TWO_AGENTS.replace(valid, invalid);
            assert_eq!(issue_paths(&text), [path], "{invalid}");
        }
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
        assert!(found[0].message.contains("write [[agent]]"), "{}", found[0]);
        assert!(found[0].message.contains("`name`"), "{}", found[0]);
        assert!(found[1].message.contains("write [[gate]]"), "{}", found[1]);

        let text = format!("{MINIMAL}\n[[gate.check]]\nname = \"lint\"\ncommand = \"c\"\n");
        let found = issues(&text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "gate[0].check");
        assert!(found[0].message.contains("write [[gate]]"), "{}", found[0]);
    }
}
