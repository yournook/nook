//! Turning the TOML of a `nook.toml` into [`Settings`], or into a list of every
//! problem in it.

mod retry;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use nook_shell::{DefaultRule, Rule, Rules};
use toml::{Table, Value};

use super::settings::{IssueSettings, Settings, WorktreeSettings};
use super::{
    Agent, Clipboard, ConfigFile, Gate, Kind, Notify, OnFail, PROMPT, Protect, RiskLevel, RiskRule,
    Sandbox, Screen, TASK,
};
use crate::limit;
use crate::room::size;
use crate::update::Update;

pub(super) use retry::RetrySettings;

/// The keys of `[forbid_default]`.
const DEFAULTS: [(&str, DefaultRule); 3] = [
    ("git_push", DefaultRule::GitPush),
    ("gh", DefaultRule::Gh),
    ("nook", DefaultRule::Nook),
];

const DEFAULT_AGENT_TIMEOUT: Duration = Duration::from_hours(1);
const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_mins(10);

// The sections of Phase 1 are not read anymore. These say how to write them now.
const AGENT_IS_A_LIST: &str =
    "the agents are a list: write [[agent]] and give it a `name`, such as name = \"main\"";
const GATE_IS_A_LIST: &str = "the gates are a list: write [[gate]] for each one, also in place of [[gate.check]], and \
     keep its keys";

/// Said of a setting that a project cannot have, because it is for the program in front of the
/// user. That reads it on their own machine, also if the daemon is on another one.
pub const IS_PERSONAL: &str = "belongs to each person, so it can only be set in ~/.nook/nook.toml";

const IS_FOR_ALL_AGENTS: &str =
    "is for the agents of every project, so it can only be set in ~/.nook/nook.toml";

const IS_FOR_ALL_PROJECTS: &str =
    "counts the tasks of every project, so it can only be set in ~/.nook/nook.toml";

const IS_FOR_THE_MACHINE: &str =
    "is about the whole machine, so it can only be set in ~/.nook/nook.toml";

fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_owned()
    } else {
        format!("{parent}.{key}")
    }
}

/// Why Nook cannot turn on a sandbox for an agent of this `kind`, or `None` if it can.
fn no_sandbox(kind: Option<Kind>) -> Option<String> {
    match kind {
        Some(kind) if kind.has_sandbox() => None,
        Some(kind) => Some(format!(
            "{} has no sandbox that Nook can turn on",
            kind.title()
        )),
        None => Some(
            "Nook can turn on a sandbox only for an agent whose `kind` has one, and this one \
             has no `kind`"
                .to_owned(),
        ),
    }
}

/// Walks the parsed TOML and collects every problem, instead of stopping at
/// the first one. Each reader returns a placeholder or nothing after recording
/// an issue, and the caller discards the result if any issue was recorded.
pub(super) struct Reader {
    file: ConfigFile,
    pub(super) issues: Vec<String>,
}

/// One entry of a list whose entries have a `name`.
struct NamedEntry<'a> {
    /// The key path of the entry, such as `gate[1]`.
    path: String,
    name: String,
    table: &'a Table,
}

impl Reader {
    pub(super) fn new(file: ConfigFile) -> Self {
        Self {
            file,
            issues: Vec::new(),
        }
    }

    fn issue(&mut self, path: impl fmt::Display, message: impl fmt::Display) {
        self.issues.push(format!("{path}: {message}"));
    }

    pub(super) fn settings(&mut self, root: &Table) -> Settings {
        self.unknown_keys(
            Some(root),
            "",
            &[
                "max_parallel",
                "max_parallel_total",
                "max_in_review",
                "min_free_disk",
                "wait_for_memory",
                "agent",
                "gate",
                "protect",
                "forbid",
                "forbid_default",
                "risk",
                "pull_request",
                "github",
                "retry",
                "worktree",
                "env",
                "notify",
                "clipboard",
                "screen",
                "update",
            ],
        );
        Settings {
            max_parallel: self.limit(root, "max_parallel"),
            max_parallel_total: self.max_parallel_total(root),
            max_in_review: self.limit(root, "max_in_review"),
            min_free_disk: self.min_free_disk(root),
            wait_for_memory: self.wait_for_memory(root),
            agents: self.agents(root),
            gates: self.gates(root),
            protect: self.protect(root),
            forbid: self.forbid(root),
            risk: self.risk(root),
            auto_pull_request: self.auto_pull_request(root),
            github_issues: self.github_issues(root),
            retry: self.retry(root),
            worktree: self.worktree(root),
            env: self.env(root),
            notify: self.notify(root),
            clipboard: self.clipboard(root),
            screen: self.screen(root),
            update: self.update(root),
        }
    }

    /// How many tasks `key` allows.
    fn limit(&mut self, root: &Table, key: &str) -> Option<NonZeroUsize> {
        let count = self.get(Some(root), "", key, "an integer", Value::as_integer)?;
        let limit = usize::try_from(count).ok().and_then(NonZeroUsize::new);
        if limit.is_none() {
            self.issue(key, "must be at least 1");
        }
        limit
    }

    fn max_parallel_total(&mut self, root: &Table) -> Option<NonZeroUsize> {
        let key = "max_parallel_total";
        if self.is_misplaced(root, key, IS_FOR_ALL_PROJECTS) {
            return None;
        }
        self.limit(root, key)
    }

    /// Whether a repository has the setting `key`, which only the home directory can have. That
    /// is reported with `why`.
    fn is_misplaced(&mut self, root: &Table, key: &str, why: &str) -> bool {
        let is_misplaced = self.file == ConfigFile::Project && root.contains_key(key);
        if is_misplaced {
            self.issue(key, why);
        }
        is_misplaced
    }

    fn min_free_disk(&mut self, root: &Table) -> Option<u64> {
        let key = "min_free_disk";
        if self.is_misplaced(root, key, IS_FOR_THE_MACHINE) {
            return None;
        }
        // Without a unit, only 0 is clear.
        if root.get(key).and_then(Value::as_integer) == Some(0) {
            return Some(0);
        }
        let expected = "a string such as \"5GB\", or 0";
        let text = self.get(Some(root), "", key, expected, Value::as_str)?;
        size::parse(text)
            .map_err(|message| self.issue(key, message))
            .ok()
    }

    fn wait_for_memory(&mut self, root: &Table) -> Option<bool> {
        let key = "wait_for_memory";
        if self.is_misplaced(root, key, IS_FOR_THE_MACHINE) {
            return None;
        }
        self.get(Some(root), "", key, "a boolean", Value::as_bool)
    }

    fn agents(&mut self, root: &Table) -> Vec<Agent> {
        let known = [
            "name",
            "kind",
            "command",
            "args",
            "interactive_args",
            "sandbox",
            "sandbox_hosts",
            "sandbox_write",
            "sandbox_localhost",
            "prompt",
            "timeout",
        ];
        self.named_list(root, "agent", AGENT_IS_A_LIST, &known)
            .into_iter()
            .map(|entry| {
                let (table, path) = (Some(entry.table), entry.path.as_str());
                let prompt = self.text(table, path, "prompt");
                if prompt.as_ref().is_some_and(|text| !text.contains(TASK)) {
                    self.issue(
                        join(path, "prompt"),
                        "must contain {task}, which stands for what the user wrote",
                    );
                }
                let mut read_args = |key| -> Option<Vec<String>> {
                    let args = self.strings(table, path, key)?;
                    Some(args.into_iter().map(|(_, arg)| arg).collect())
                };
                let args = read_args("args").unwrap_or_default();
                let interactive_args = read_args("interactive_args");
                for (key, args) in [
                    ("args", Some(&args)),
                    ("interactive_args", interactive_args.as_ref()),
                ] {
                    if prompt.is_some()
                        && args.is_some_and(|args| !args.iter().any(|arg| arg.contains(PROMPT)))
                    {
                        self.issue(
                            join(path, key),
                            "must contain {prompt}, or the agent does not get its `prompt`",
                        );
                    }
                }
                let kind = self.text(table, path, "kind").and_then(|name| {
                    name.parse()
                        .map_err(|error| self.issue(join(path, "kind"), error))
                        .ok()
                });
                Agent {
                    name: entry.name,
                    kind,
                    command: self.required_text(table, path, "command"),
                    args,
                    interactive_args,
                    sandbox: self.sandbox(entry.table, path, kind),
                    prompt: prompt.unwrap_or_else(|| TASK.to_owned()),
                    timeout: self
                        .duration(table, path, "timeout")
                        .unwrap_or(DEFAULT_AGENT_TIMEOUT),
                    file: self.file,
                }
            })
            .collect()
    }

    /// The sandbox of an agent of this `kind`, if it is turned on.
    fn sandbox(&mut self, agent: &Table, path: &str, kind: Option<Kind>) -> Option<Sandbox> {
        let table = Some(agent);
        let is_on = self.get(table, path, "sandbox", "a boolean", Value::as_bool);
        let mut hosts = Vec::new();
        let texts = self.strings(table, path, "sandbox_hosts");
        for (item_path, text) in texts.into_iter().flatten() {
            if Sandbox::is_host(&text) {
                hosts.push(text);
            } else {
                self.issue(
                    item_path,
                    "must be the name of a host, such as \"crates.io\" or \"*.example.com\", \
                     without a scheme, a port, or a path",
                );
            }
        }
        let mut write = Vec::new();
        let texts = self.strings(table, path, "sandbox_write");
        for (item_path, text) in texts.into_iter().flatten() {
            if Sandbox::is_directory(&text) {
                write.push(text);
            } else {
                self.issue(
                    item_path,
                    "must be the path of a directory below / or ~/, such as \"~/.cache/uv\", \
                     without \"..\", \"*\", \"?\", \"[\", or \"]\"",
                );
            }
        }
        let localhost = self.get(
            table,
            path,
            "sandbox_localhost",
            "a boolean",
            Value::as_bool,
        );
        for key in ["sandbox_hosts", "sandbox_write", "sandbox_localhost"] {
            if agent.contains_key(key) && !agent.contains_key("sandbox") {
                self.issue(join(path, key), "has no effect without sandbox = true");
            }
        }
        if is_on != Some(true) {
            return None;
        }
        // A `kind` that is not valid is reported already.
        if (kind.is_some() || !agent.contains_key("kind"))
            && let Some(message) = no_sandbox(kind)
        {
            self.issue(join(path, "sandbox"), message);
        }
        Some(Sandbox {
            hosts,
            write,
            localhost: localhost.unwrap_or(false),
        })
    }

    fn gates(&mut self, root: &Table) -> Vec<Gate> {
        let known = [
            "name",
            "command",
            "timeout",
            "on_fail",
            "exclusive",
            "during",
        ];
        self.named_list(root, "gate", GATE_IS_A_LIST, &known)
            .into_iter()
            .map(|entry| {
                let (table, path) = (Some(entry.table), entry.path.as_str());
                let on_fail = match self.get(table, path, "on_fail", "a string", Value::as_str) {
                    None | Some("fail") => OnFail::Fail,
                    Some("review") => OnFail::Review,
                    Some(other) => {
                        self.issue(
                            join(path, "on_fail"),
                            format!("unknown value {other:?}, expected \"fail\" or \"review\""),
                        );
                        OnFail::Fail
                    }
                };
                let exclusive = self.get(table, path, "exclusive", "a boolean", Value::as_bool);
                let during = self.get(table, path, "during", "a boolean", Value::as_bool);
                Gate {
                    name: entry.name,
                    command: self.required_text(table, path, "command"),
                    timeout: self
                        .duration(table, path, "timeout")
                        .unwrap_or(DEFAULT_CHECK_TIMEOUT),
                    on_fail,
                    exclusive: exclusive.unwrap_or(false),
                    during: during.unwrap_or(false),
                    file: self.file,
                }
            })
            .collect()
    }

    /// Reads `[[key]]`, a list whose entries have a unique `name` and no keys but
    /// `known`. A table in its place is the format of Phase 1, and `hint` says how
    /// to write it now.
    fn named_list<'a>(
        &mut self,
        root: &'a Table,
        key: &str,
        hint: &str,
        known: &[&str],
    ) -> Vec<NamedEntry<'a>> {
        if root.get(key).is_some_and(Value::is_table) {
            self.issue(key, hint);
            return Vec::new();
        }
        let list = self.get(Some(root), "", key, "an array of tables", Value::as_array);
        let mut entries = Vec::new();
        let mut first_seen: HashMap<String, usize> = HashMap::new();
        for (index, entry) in list.into_iter().flatten().enumerate() {
            let path = format!("{key}[{index}]");
            let Some(table) = entry.as_table() else {
                self.issue(
                    path,
                    format!("expected a table, found {}", entry.type_str()),
                );
                continue;
            };
            for unknown in table.keys().filter(|name| !known.contains(&name.as_str())) {
                // TOML adds a [[gate.check]] that follows a [[gate]] to that gate.
                let message = if key == "gate" && unknown == "check" {
                    hint.to_owned()
                } else {
                    format!("unknown key, expected one of: {}", known.join(", "))
                };
                self.issue(join(&path, unknown), message);
            }
            let name = self.required_text(Some(table), &path, "name");
            if !name.is_empty() {
                let first = *first_seen.entry(name.clone()).or_insert(index);
                if first != index {
                    self.issue(
                        join(&path, "name"),
                        format!("duplicate {key} name {name:?}, already used by {key}[{first}]"),
                    );
                }
            }
            entries.push(NamedEntry { path, name, table });
        }
        entries
    }

    fn protect(&mut self, root: &Table) -> Vec<Protect> {
        self.tables(Some(root), "", "protect", &["paths", "added", "reason"])
            .into_iter()
            .map(|(path, table)| {
                let added = self.get(Some(table), &path, "added", "a boolean", Value::as_bool);
                Protect {
                    paths: self.required_patterns(table, &path, "paths"),
                    added: added.unwrap_or(true),
                    reason: self.required_text(Some(table), &path, "reason"),
                    file: self.file,
                }
            })
            .collect()
    }

    fn forbid(&mut self, root: &Table) -> Rules {
        let own = self
            .tables(Some(root), "", "forbid", &["commands", "reason"])
            .into_iter()
            .map(|(path, table)| Rule {
                commands: self.required_patterns(table, &path, "commands"),
                reason: self.required_text(Some(table), &path, "reason"),
            })
            .collect();
        let known = DEFAULTS.map(|(key, _)| key);
        let table = self.only_home(root, "forbid_default", &known, IS_FOR_ALL_AGENTS);
        let mut off = Vec::new();
        for (key, rule) in DEFAULTS {
            let is_on = self.get(table, "forbid_default", key, "a boolean", Value::as_bool);
            if is_on == Some(false) {
                off.push(rule);
            }
        }
        Rules { off, own }
    }

    fn risk(&mut self, root: &Table) -> Vec<RiskRule> {
        let table = self.table(Some(root), "", "risk");
        self.unknown_keys(table, "risk", &["rule"]);
        self.tables(table, "risk", "rule", &["paths", "level", "reason"])
            .into_iter()
            .map(|(path, table)| RiskRule {
                paths: self.required_patterns(table, &path, "paths"),
                level: self.risk_level(table, &path),
                reason: self.required_text(Some(table), &path, "reason"),
                file: self.file,
            })
            .collect()
    }

    /// The `level` of a risk rule, which must be present. Returns `Low` after
    /// reporting.
    fn risk_level(&mut self, table: &Table, path: &str) -> RiskLevel {
        let text = self.required_text(Some(table), path, "level");
        match text.as_str() {
            "low" => return RiskLevel::Low,
            "medium" => return RiskLevel::Medium,
            "high" => return RiskLevel::High,
            // Already reported.
            "" => {}
            other => self.issue(
                join(path, "level"),
                format!("unknown value {other:?}, expected \"low\", \"medium\", or \"high\""),
            ),
        }
        RiskLevel::Low
    }

    fn auto_pull_request(&mut self, root: &Table) -> Option<bool> {
        let table = self.table(Some(root), "", "pull_request");
        self.unknown_keys(table, "pull_request", &["auto"]);
        self.get(table, "pull_request", "auto", "a boolean", Value::as_bool)
    }

    fn github_issues(&mut self, root: &Table) -> IssueSettings {
        let github = self.table(Some(root), "", "github");
        self.unknown_keys(github, "github", &["issues"]);
        let path = "github.issues";
        let table = self.table(github, "github", "issues");
        let known = ["sync", "label", "urgent_label", "low_label", "agent"];
        let written = ["write", "write_labels"];
        self.unknown_keys(table, path, &[&known[..], &written].concat());
        IssueSettings {
            write: self.get(table, path, "write", "a boolean", Value::as_bool),
            write_labels: self.get(table, path, "write_labels", "a boolean", Value::as_bool),
            sync: self.get(table, path, "sync", "a boolean", Value::as_bool),
            label: self.text(table, path, "label"),
            urgent_label: self.text(table, path, "urgent_label"),
            low_label: self.text(table, path, "low_label"),
            agent: self.text(table, path, "agent"),
        }
    }

    fn notify(&mut self, root: &Table) -> Notify {
        let default = Notify::default();
        let table = self.personal(root, "notify", &["desktop", "sound"]);
        let mut read = |key| self.get(table, "notify", key, "a boolean", Value::as_bool);
        Notify {
            desktop: read("desktop").unwrap_or(default.desktop),
            sound: read("sound").unwrap_or(default.sound),
        }
    }

    fn clipboard(&mut self, root: &Table) -> Clipboard {
        let table = self.personal(root, "clipboard", &["copy"]);
        let copy = self.get(table, "clipboard", "copy", "a boolean", Value::as_bool);
        Clipboard {
            copy: copy.unwrap_or(Clipboard::default().copy),
        }
    }

    fn screen(&mut self, root: &Table) -> Screen {
        let table = self.personal(root, "screen", &["motion"]);
        let motion = self.get(table, "screen", "motion", "a boolean", Value::as_bool);
        Screen {
            motion: motion.unwrap_or(Screen::default().motion),
        }
    }

    fn update(&mut self, root: &Table) -> Update {
        let table = self.personal(root, "update", &["check"]);
        let check = self.get(table, "update", "check", "a boolean", Value::as_bool);
        Update {
            check: check.unwrap_or(Update::default().check),
        }
    }

    /// The section `name` for the program in front of the user.
    fn personal<'a>(&mut self, root: &'a Table, name: &str, known: &[&str]) -> Option<&'a Table> {
        self.only_home(root, name, known, IS_PERSONAL)
    }

    /// The section `name`, which only `~/.nook/nook.toml` can have, as `why` says. In the file
    /// of a repository, each of its keys is reported.
    fn only_home<'a>(
        &mut self,
        root: &'a Table,
        name: &str,
        known: &[&str],
        why: &str,
    ) -> Option<&'a Table> {
        if self.file == ConfigFile::Project {
            let keys = match root.get(name)? {
                Value::Table(table) => table.keys().cloned().collect(),
                _ => Vec::new(),
            };
            let mut paths: Vec<String> = keys.iter().map(|key| join(name, key)).collect();
            if paths.is_empty() {
                paths.push(name.to_owned());
            }
            for path in paths {
                self.issue(path, why);
            }
            return None;
        }
        let table = self.table(Some(root), "", name);
        self.unknown_keys(table, name, known);
        table
    }

    fn worktree(&mut self, root: &Table) -> WorktreeSettings {
        let table = self.table(Some(root), "", "worktree");
        self.unknown_keys(
            table,
            "worktree",
            &[
                "base",
                "setup",
                "setup_timeout",
                "teardown",
                "teardown_timeout",
                "copy",
                "shared",
                "reclaim",
            ],
        );
        WorktreeSettings {
            base: self.text(table, "worktree", "base"),
            setup: self.text(table, "worktree", "setup"),
            setup_timeout: self.duration(table, "worktree", "setup_timeout"),
            teardown: self.text(table, "worktree", "teardown"),
            teardown_timeout: self.duration(table, "worktree", "teardown_timeout"),
            copy: self.relative_paths(table, "worktree", "copy"),
            shared: self.relative_paths(table, "worktree", "shared"),
            reclaim: self.relative_paths(table, "worktree", "reclaim"),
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

    /// An optional array of tables with no keys but `known`, each with its key
    /// path, such as `protect[0]`.
    fn tables<'a>(
        &mut self,
        table: Option<&'a Table>,
        path: &str,
        key: &str,
        known: &[&str],
    ) -> Vec<(String, &'a Table)> {
        let list = self.get(table, path, key, "an array of tables", Value::as_array);
        let mut tables = Vec::new();
        for (index, entry) in list.into_iter().flatten().enumerate() {
            let path = format!("{}[{index}]", join(path, key));
            if let Some(table) = entry.as_table() {
                self.unknown_keys(Some(table), &path, known);
                tables.push((path, table));
            } else {
                self.issue(
                    path,
                    format!("expected a table, found {}", entry.type_str()),
                );
            }
        }
        tables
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

    /// An optional array of strings, each paired with the key path of its element.
    fn strings(
        &mut self,
        table: Option<&Table>,
        path: &str,
        key: &str,
    ) -> Option<Vec<(String, String)>> {
        let list_path = join(path, key);
        let mut strings = Vec::new();
        let list = self.get(table, path, key, "an array", Value::as_array)?;
        for (index, item) in list.iter().enumerate() {
            let item_path = format!("{list_path}[{index}]");
            match item.as_str() {
                Some(text) => strings.push((item_path, text.to_owned())),
                None => self.issue(
                    item_path,
                    format!("expected a string, found {}", item.type_str()),
                ),
            }
        }
        Some(strings)
    }

    /// An array of patterns that must be present and not empty.
    fn required_patterns<P>(&mut self, table: &Table, path: &str, key: &str) -> Vec<P>
    where
        P: FromStr<Err: fmt::Display>,
    {
        match table.get(key) {
            None => self.issue(join(path, key), "is required"),
            Some(Value::Array(list)) if list.is_empty() => {
                self.issue(join(path, key), "must not be empty");
            }
            Some(_) => {}
        }
        let mut patterns = Vec::new();
        let texts = self.strings(Some(table), path, key);
        for (item_path, text) in texts.into_iter().flatten() {
            match text.parse() {
                Ok(pattern) => patterns.push(pattern),
                Err(error) => self.issue(item_path, error),
            }
        }
        patterns
    }

    /// An optional array of paths that must stay inside the repository.
    fn relative_paths(
        &mut self,
        table: Option<&Table>,
        path: &str,
        key: &str,
    ) -> Option<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for (item_path, text) in self.strings(table, path, key)? {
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
        Some(paths)
    }

    fn duration(&mut self, table: Option<&Table>, path: &str, key: &str) -> Option<Duration> {
        let text = self.get(table, path, key, "a string such as \"10m\"", Value::as_str)?;
        limit::parse(text)
            .map_err(|message| self.issue(join(path, key), message))
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use nook_test_support::OTHER_AGENT;

    use super::{Kind, no_sandbox};

    #[test]
    fn a_kind_without_a_sandbox_is_named() {
        assert_eq!(
            no_sandbox(Some(Kind::new(&OTHER_AGENT))).as_deref(),
            Some("The Other Agent has no sandbox that Nook can turn on")
        );
        assert_eq!(no_sandbox(Some(Kind::of_template())), None);
    }
}
