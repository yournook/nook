//! Turning the TOML of a `nook.toml` into a [`Config`], or into a list of every
//! problem in it.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use toml::{Table, Value};

use super::{Agent, Check, Config, ConfigIssue, Worktree};

const DEFAULT_MAX_PARALLEL: NonZeroUsize = NonZeroUsize::new(3).unwrap();
const DEFAULT_AGENT_TIMEOUT: Duration = Duration::from_hours(1);
const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_mins(10);
const DEFAULT_SETUP_TIMEOUT: Duration = Duration::from_mins(10);
const MAX_DURATION: Duration = Duration::from_hours(168);

fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_owned()
    } else {
        format!("{parent}.{key}")
    }
}

pub(super) fn parse_duration(text: &str) -> Result<Duration, String> {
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
pub(super) struct Reader {
    pub(super) issues: Vec<ConfigIssue>,
}

impl Reader {
    fn issue(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(ConfigIssue {
            path: path.into(),
            message: message.into(),
        });
    }

    pub(super) fn config(&mut self, root: &Table) -> Config {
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
        self.unknown_keys(
            table,
            "worktree",
            &["base", "setup", "setup_timeout", "copy", "shared"],
        );
        Worktree {
            base: self.text(table, "worktree", "base"),
            setup: self.text(table, "worktree", "setup"),
            setup_timeout: self.duration(table, "worktree", "setup_timeout", DEFAULT_SETUP_TIMEOUT),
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
