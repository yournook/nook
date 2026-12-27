//! The text of a new `nook.toml`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Gate, Parallel, Preset, Rule};

/// The file, with the name of a part in braces where the kinds of the project decide.
const TEMPLATE: &str = include_str!("template.toml");

// What the file has as a comment in place of a part that no kind says something about.
const NO_GATE: &str = r#"#
# There is no gate yet, so a person has to look at every task. Write one such as this:
# [[gate]]
# name = "test"
# command = "make test"
# timeout = "10m""#;
const REVIEW_GATE: &str = r#"[[gate]]
name = "coverage"
command = "scripts/coverage.sh"
timeout = "30m"
on_fail = "review"
exclusive = true"#;
const PROTECT: &str = r#"# [[protect]]
# paths = ["docs/spec/**", "scripts/ci/**"]
# reason = "Specs are approved by humans""#;
const RISK: &str = r#"# [[risk.rule]]
# paths = [".github/**"]
# level = "high"
# reason = "CI change""#;
const SETUP: &str = r#"# setup = "npm ci""#;
const TEARDOWN: &str = r#"# teardown = "dropdb --if-exists \"shop-$NOOK_TASK_ID\"""#;
const COPY: &str = r#"# copy = [".env"]"#;
const RECLAIM: &str = r#"# reclaim = ["build"]"#;
const MAX_PARALLEL: &str = "# max_parallel = 3";
const ENV: &str = r#"# [env]
# RUST_BACKTRACE = "1""#;

/// A `nook.toml` that is not written yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The whole content.
    pub text: String,
    /// Whether it has a gate. Without one, a person has to look at every task.
    pub has_gate: bool,
    /// The files that each worktree gets a copy of. They often have secrets, which the agent
    /// can then read.
    pub copied: Vec<String>,
}

impl Draft {
    /// Says which files each worktree gets a copy of, or nothing if there are none.
    #[must_use]
    pub fn copies(&self) -> Option<String> {
        let files = self.copied.join(", ");
        (!files.is_empty()).then(|| {
            format!(
                "Git does not have {files}. The worktree of each task gets a copy, which the \
                 agent can read."
            )
        })
    }
}

/// What an agent needs so that it can run the gates of a project itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needs {
    /// How the commands start, which can have any further arguments.
    pub commands: Vec<&'static str>,
    /// The directories outside of the worktree that they write to.
    pub write: Vec<&'static str>,
    /// Whether they need a server on this machine.
    pub localhost: bool,
}

/// The `nook.toml` for the project with the top directory `dir`, which is of all the kinds
/// `presets`. It has only what applies to that project.
///
/// `is_tracked` tells whether Git has a file. `agent` gives the text of an `[[agent]]` that has
/// what it needs.
#[must_use]
pub fn draft(
    dir: &Path,
    presets: &[&'static Preset],
    is_tracked: impl Fn(&str) -> bool,
    agent: impl FnOnce(&Needs) -> String,
) -> Draft {
    let gates = gates(dir, presets);
    let has_gate = !gates.is_empty();
    let write = presets.iter().flat_map(|preset| preset.write);
    let write = write.filter(|write| (write.applies)(dir));
    let needs = Needs {
        commands: distinct(gates.iter().map(|(_, gate)| gate.agent_runs)),
        write: distinct(write.flat_map(|write| write.dirs).copied()),
        localhost: presets.iter().any(|preset| (preset.localhost)(dir)),
    };

    let mut gates_and_choices = or_example(gates.iter().map(gate), NO_GATE);
    for choices in presets.iter().filter_map(|preset| preset.choices) {
        gates_and_choices += "\n\n";
        gates_and_choices += &commented(choices);
    }

    let review_gates = distinct(presets.iter().filter_map(|preset| preset.review_gate));
    let review_gates = or_example(review_gates, REVIEW_GATE);

    // Several kinds can have the same rule, such as the one for CI. The file has it once.
    let protect = presets.iter().flat_map(|preset| {
        let tests = (!preset.tests.is_empty()).then(|| {
            let reason = "A changed test can hide a mistake";
            format!("{}\nadded = false", rule("protect", preset.tests, reason))
        });
        let rules = preset.protect.iter();
        let rules = rules.map(|Rule { paths, reason }| rule("protect", paths, reason));
        rules.chain(tests)
    });
    let protect = distinct(protect);

    let risk = presets.iter().flat_map(|preset| preset.risk);
    let risk = risk.map(|Rule { paths, reason }| {
        format!("{}\nlevel = \"high\"", rule("risk.rule", paths, reason))
    });
    let risk = distinct(risk);

    let setup = presets.iter().flat_map(|preset| preset.setup);
    let prepare = presets.iter().flat_map(|preset| preset.prepare);
    let setup = setup.chain(prepare);
    let setup = setup.filter(|setup| (setup.applies)(dir));
    let setup = distinct(setup.map(|setup| setup.command)).join(" && ");
    let setup = (!setup.is_empty()).then(|| format!("setup = {setup:?}"));

    let teardown = presets.iter().flat_map(|preset| preset.teardown);
    let teardown = teardown.filter(|teardown| (teardown.applies)(dir));
    let teardown = distinct(teardown.map(|teardown| teardown.command)).join(" && ");
    let teardown = (!teardown.is_empty()).then(|| format!("teardown = {}", command(&teardown)));

    let copy = presets.iter().flat_map(|preset| preset.copy).copied();
    let copied = distinct(copy.filter(|file| dir.join(file).is_file() && !is_tracked(file)));
    let copy = (!copied.is_empty()).then(|| format!("copy = {copied:?}"));

    let reclaim = presets.iter().flat_map(|preset| {
        let is_made_again = preset.setup.iter().any(|setup| (setup.applies)(dir));
        let by_setup = is_made_again.then_some(preset.reclaim_with_setup);
        preset.reclaim.iter().chain(by_setup.into_iter().flatten())
    });
    let reclaim = distinct(reclaim);
    let reclaim = (!reclaim.is_empty()).then(|| format!("reclaim = {reclaim:?}"));

    let (max_parallel, env) = parallel(dir, presets);

    let text = TEMPLATE
        .replace("{max_parallel}", &max_parallel)
        .replace("{env}", &env)
        .replace("{agent}", &agent(&needs))
        .replace("{gates}", &gates_and_choices)
        .replace("{review_gate}", &commented(&review_gates))
        .replace("{protect}", &or_example(protect, PROTECT))
        .replace("{risk}", &or_example(risk, RISK))
        .replace("{setup}", setup.as_deref().unwrap_or(SETUP))
        .replace("{teardown}", teardown.as_deref().unwrap_or(TEARDOWN))
        .replace("{copy}", copy.as_deref().unwrap_or(COPY))
        .replace("{reclaim}", reclaim.as_deref().unwrap_or(RECLAIM));
    Draft {
        text,
        has_gate,
        copied: copied.into_iter().map(str::to_owned).collect(),
    }
}

/// The lines for `max_parallel` and for `[env]`.
fn parallel(dir: &Path, presets: &[&'static Preset]) -> (String, String) {
    let mut alone = Vec::new();
    let mut env = Vec::new();
    for preset in presets {
        match (preset.parallel)(dir) {
            Parallel::Safe => {}
            Parallel::With { env: pairs, why } => {
                env.push(commented(why));
                env.extend(assignments(pairs));
            }
            Parallel::OneAtATime { why } => alone.push(commented(why)),
        }
    }
    let needed = presets.iter().flat_map(|preset| preset.env);
    for needed in needed.filter(|needed| (needed.applies)(dir)) {
        env.push(commented(needed.why));
        env.extend(assignments(needed.env));
    }
    let max_parallel = if alone.is_empty() {
        MAX_PARALLEL.to_owned()
    } else {
        format!("{}\nmax_parallel = 1", alone.join("\n"))
    };
    let env = if env.is_empty() {
        ENV.to_owned()
    } else {
        format!("[env]\n{}", env.join("\n"))
    };
    (max_parallel, env)
}

/// The lines of `[env]` that set `pairs`.
fn assignments(pairs: &[(&str, &str)]) -> impl Iterator<Item = String> {
    let pairs = pairs.iter();
    pairs.map(|(name, value)| format!("{name} = {value:?}"))
}

/// The gates that apply, each with a name that no other one has.
fn gates(dir: &Path, presets: &[&'static Preset]) -> Vec<(String, &'static Gate)> {
    let gates = presets.iter().flat_map(|preset| {
        let gates = preset.gates.iter().filter(|gate| (gate.applies)(dir));
        gates.map(|gate| (preset.name, gate))
    });
    let gates: Vec<_> = gates.collect();
    let named = gates.iter().map(|&(preset, gate)| {
        let same = gates.iter().filter(|(_, other)| other.name == gate.name);
        let name = if same.count() > 1 {
            format!("{preset}-{}", gate.name)
        } else {
            gate.name.to_owned()
        };
        (name, gate)
    });
    named.collect()
}

fn gate((name, gate): &(String, &Gate)) -> String {
    format!(
        "[[gate]]\nname = {name:?}\ncommand = {}\ntimeout = {:?}",
        command(gate.command),
        gate.timeout
    )
}

/// The value for `command`. One of several lines is written as it is, so that it can be read.
fn command(command: &str) -> String {
    if command.contains('\n') {
        format!("'''\n{command}'''")
    } else {
        format!("{command:?}")
    }
}

fn rule(table: &str, paths: &[&str], reason: &str) -> String {
    format!("[[{table}]]\npaths = {paths:?}\nreason = {reason:?}")
}

/// `parts` with an empty line between them, or `example` if there is none.
fn or_example<T: Into<String>>(parts: impl IntoIterator<Item = T>, example: &str) -> String {
    let parts: Vec<String> = parts.into_iter().map(Into::into).collect();
    if parts.is_empty() {
        example.to_owned()
    } else {
        parts.join("\n\n")
    }
}

fn commented(text: &str) -> String {
    let lines = text.lines().map(|line| format!("# {line}"));
    let lines: Vec<_> = lines.collect();
    lines.join("\n")
}

/// `items` in their order, each only once.
fn distinct<T: PartialEq>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut distinct = Vec::new();
    for item in items {
        if !distinct.contains(&item) {
            distinct.push(item);
        }
    }
    distinct
}

#[cfg(test)]
mod tests;
