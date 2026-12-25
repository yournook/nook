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
mod tests {
    use toml::{Table, Value};

    use super::{command, draft};
    use crate::{Env, Gate, Needs, Parallel, Preset, Rule, Setup, Write};

    static WEB: Preset = Preset {
        name: "web",
        title: "Web",
        found_by: &["web.json"],
        setup: &[
            Setup {
                command: "web install --as \"ci\"",
                applies: |_| true,
            },
            Setup {
                command: "web build",
                applies: |dir| dir.join("build").exists(),
            },
        ],
        prepare: &[Setup {
            command: "web prepare",
            applies: |dir| dir.join("build").exists(),
        }],
        teardown: &[Setup {
            command: "web forget --as \"ci\"",
            applies: |dir| dir.join("build").exists(),
        }],
        reclaim: &["out"],
        reclaim_with_setup: &["packages"],
        env: &[Env {
            env: &[("SKIP", "1")],
            why: "The setup\ndid it.",
            applies: |dir| dir.join("skip").exists(),
        }],
        write: &[
            Write {
                dirs: &["~/.web", "~/.cache"],
                applies: |_| true,
            },
            Write {
                dirs: &["~/.lint", "~/.cache"],
                applies: |dir| dir.join("lint").exists(),
            },
        ],
        localhost: |dir| dir.join("port").exists(),
        gates: &[
            Gate {
                name: "lint",
                command: "web run lint",
                timeout: "3m",
                agent_runs: "web run",
                applies: |dir| dir.join("lint").exists(),
            },
            Gate {
                name: "test",
                command: "web run test",
                timeout: "4m",
                agent_runs: "web run",
                applies: |_| true,
            },
        ],
        choices: Some("# Faster:\n[[gate]]\nname = \"quick\""),
        review_gate: None,
        tests: &["**/*.test.web"],
        protect: &[Rule {
            paths: &["web.lint"],
            reason: "lint",
        }],
        risk: &[],
        copy: &[".env", ".env.local", ".env.shared"],
        parallel: |dir| {
            if dir.join("one").exists() {
                Parallel::OneAtATime {
                    why: "The port is\nalways the same.",
                }
            } else if dir.join("port").exists() {
                Parallel::With {
                    env: &[("PORT", "80$NOOK_TASK_ID"), ("HOST", "here")],
                    why: "Each task\nneeds a port.",
                }
            } else {
                Parallel::Safe
            }
        },
    };

    /// The file for a project with `files`, and whether it says that it has a gate.
    fn file(files: &[&str], presets: &[&'static Preset]) -> (Table, bool) {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let is_tracked = |file: &str| file == ".env.shared";
        let draft = draft(dir.path(), presets, is_tracked, |needs| {
            format!("[[agent]]\nargs = {:?}\n", needs.commands)
        });
        assert!(!draft.text.contains("}\n"), "{}", draft.text);
        (draft.text.parse().expect(&draft.text), draft.has_gate)
    }

    /// The values of `key` in each table of the list `list`.
    fn each<'a>(file: &'a Table, list: &str, key: &str) -> Vec<&'a str> {
        let tables = file[list].as_array().unwrap().iter();
        tables.map(|table| table[key].as_str().unwrap()).collect()
    }

    fn preset(name: &str) -> &'static Preset {
        Preset::named(name).unwrap()
    }

    #[test]
    fn a_rust_project_has_the_gates_of_cargo_and_mutants_only_as_a_comment() {
        let (file, has_gate) = file(&[], &[preset("rust")]);
        assert!(has_gate);
        assert_eq!(
            each(&file, "gate", "command"),
            [
                "cargo fmt --all --check",
                "cargo clippy --workspace --all-targets -- -D warnings",
                "cargo test --workspace",
            ]
        );
        let allowed = ["cargo fmt", "cargo clippy", "cargo test"].map(Value::from);
        assert_eq!(file["agent"][0]["args"], Value::from(allowed.to_vec()));
        assert_eq!(file["risk"]["rule"][0]["level"].as_str(), Some("high"));
        let worktree: Table = "reclaim = ['target']".parse().unwrap();
        assert_eq!(file["worktree"], Value::Table(worktree));

        let gate = preset("rust").review_gate.unwrap();
        let gate: Table = gate.parse().unwrap();
        assert_eq!(each(&gate, "gate", "name"), ["mutants"]);
        assert_eq!(each(&gate, "gate", "on_fail"), ["review"]);
    }

    #[test]
    fn the_file_shows_the_review_gate_with_every_line_as_a_comment() {
        let dir = tempfile::tempdir().unwrap();
        let rust = [preset("rust")];
        let text = draft(dir.path(), &rust, |_| false, |_| String::new()).text;
        let gate = r#"
# # Changes the code that the task added, and tells whether a test notices. It needs
# # https://mutants.rs.
# [[gate]]
# name = "mutants"
# command = 'cargo mutants --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR"'
# timeout = "30m"
# on_fail = "review"
# exclusive = true
"#;
        assert!(text.contains(gate), "{text}");
    }

    #[test]
    fn other_gates_to_choose_from_are_a_comment_after_the_gates() {
        let dir = tempfile::tempdir().unwrap();
        let text = draft(dir.path(), &[&WEB], |_| false, |_| String::new()).text;
        let gates = "command = \"web run test\"\ntimeout = \"4m\"\n\n\
                     # # Faster:\n# [[gate]]\n# name = \"quick\"\n\n# With on_fail";
        assert!(text.contains(gates), "{text}");

        let choices: Table = preset("javascript").choices.unwrap().parse().unwrap();
        let names = ["fmt", "oxlint", "typecheck", "test"];
        assert_eq!(each(&choices, "gate", "name"), names);
    }

    #[test]
    fn a_project_of_no_known_kind_has_no_gate_and_no_rule() {
        let (file, has_gate) = file(&[".env"], &[preset("none")]);
        assert!(!has_gate);
        let keys: Vec<_> = file.keys().map(String::as_str).collect();
        assert_eq!(keys, ["agent", "retry", "worktree"]);
        assert_eq!(file["worktree"], Value::Table(Table::new()));
    }

    #[test]
    fn a_file_has_only_what_the_project_has() {
        let (without, _) = file(&[], &[&WEB]);
        assert_eq!(each(&without, "gate", "name"), ["test"]);
        let setup = &without["worktree"]["setup"];
        assert_eq!(setup.as_str(), Some("web install --as \"ci\""));
        assert_eq!(without["worktree"].get("copy"), None);
        assert_eq!(without["worktree"].get("teardown"), None);

        let (with, _) = file(&["lint", "build", ".env.local"], &[&WEB]);
        assert_eq!(each(&with, "gate", "name"), ["lint", "test"]);
        let setup = &with["worktree"]["setup"];
        let all = "web install --as \"ci\" && web build && web prepare";
        assert_eq!(setup.as_str(), Some(all));
        let teardown = &with["worktree"]["teardown"];
        assert_eq!(teardown.as_str(), Some("web forget --as \"ci\""));
        assert_eq!(with["worktree"]["copy"], Value::from(vec![".env.local"]));
    }

    #[test]
    fn what_only_the_setup_of_a_kind_makes_is_removed_only_if_that_kind_has_one() {
        let reclaim = |files: &[&str], presets: &[&str]| {
            let presets: Vec<_> = presets.iter().map(|name| preset(name)).collect();
            file(files, &presets).0["worktree"]["reclaim"].clone()
        };
        let cases: [(&[&str], &[&str], &[&str]); 6] = [
            (&[], &["javascript"], &["dist"]),
            (
                &["package-lock.json"],
                &["javascript"],
                &["dist", "node_modules"],
            ),
            // The setup of Go does not install the packages of npm.
            (&["go.mod"], &["go", "javascript"], &["dist"]),
            (&[], &["ruby"], &["tmp/cache"]),
            (
                &[],
                &["python"],
                &[".mypy_cache", ".pytest_cache", ".ruff_cache"],
            ),
            (&[], &["rust", "javascript"], &["target", "dist"]),
        ];
        for (files, presets, expected) in cases {
            let expected = Value::from(expected.to_vec());
            assert_eq!(reclaim(files, presets), expected, "{files:?} {presets:?}");
        }
        assert_eq!(
            file(&[], &[preset("go")]).0["worktree"].get("reclaim"),
            None
        );
        let (web, _) = file(&[], &[&WEB]);
        let both = Value::from(vec!["out", "packages"]);
        assert_eq!(web["worktree"]["reclaim"], both);
    }

    #[test]
    fn a_command_of_several_lines_can_be_read_in_the_file() {
        assert_eq!(command("a \"b\""), r#""a \"b\"""#);
        assert_eq!(command("a \"b\" &&\n  c"), "'''\na \"b\" &&\n  c'''");
    }

    #[test]
    fn the_agent_gets_what_the_programs_of_every_kind_need_and_each_only_once() {
        let needs = |files: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            for file in files {
                std::fs::write(dir.path().join(file), "").unwrap();
            }
            let mut found = None;
            let presets = [&WEB, preset("none")];
            let _ = draft(
                dir.path(),
                &presets,
                |_| false,
                |needs| {
                    found = Some(needs.clone());
                    String::new()
                },
            );
            found.unwrap()
        };
        let expected = |write: &[&'static str], localhost| Needs {
            commands: vec!["web run"],
            write: write.to_vec(),
            localhost,
        };
        assert_eq!(needs(&[]), expected(&["~/.web", "~/.cache"], false));
        assert_eq!(
            needs(&["lint", "port"]),
            expected(&["~/.web", "~/.cache", "~/.lint"], true)
        );
    }

    #[test]
    fn only_an_existing_file_that_git_does_not_have_is_copied() {
        let (file, _) = file(&[".env.shared", ".env.local"], &[&WEB]);
        assert_eq!(file["worktree"]["copy"], Value::from(vec![".env.local"]));
    }

    #[test]
    fn what_tasks_need_to_run_at_the_same_time_is_in_the_file_with_the_reason() {
        let text = |files: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            for file in files {
                std::fs::write(dir.path().join(file), "").unwrap();
            }
            draft(dir.path(), &[&WEB], |_| false, |_| String::new()).text
        };
        let max_parallel = "\n# max_parallel = 3\n";
        let env = "\n# [env]\n# RUST_BACKTRACE = \"1\"\n";

        let safe = text(&[]);
        assert!(safe.contains(max_parallel) && safe.contains(env), "{safe}");

        let with = text(&["port"]);
        let variables = "\n[env]\n# Each task\n# needs a port.\nPORT = \"80$NOOK_TASK_ID\"\n\
                         HOST = \"here\"\n";
        assert!(with.contains(variables), "{with}");
        assert!(with.contains(max_parallel) && !with.contains(env), "{with}");

        let alone = text(&["one"]);
        let one = "\n# The port is\n# always the same.\nmax_parallel = 1\n";
        assert!(alone.contains(one) && alone.contains(env), "{alone}");
        assert!(!alone.contains(max_parallel), "{alone}");
    }

    #[test]
    fn a_kind_can_need_variables_and_prepare_after_every_kind_has_installed() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["skip", "build", "port", "package.json"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let kinds = [&WEB, preset("javascript")];
        let text = draft(dir.path(), &kinds, |_| false, |_| String::new()).text;
        let after = "HOST = \"here\"\n# The setup\n# did it.\nSKIP = \"1\"\n";
        assert!(text.contains(after), "{text}");
        let file: Table = text.parse().unwrap();
        let setup = file["worktree"]["setup"].as_str().unwrap();
        let installed = "npm install --no-package-lock && web prepare";
        assert!(setup.ends_with(installed), "{setup}");
    }

    #[test]
    fn only_the_rule_for_the_test_files_ignores_new_ones() {
        let (file, _) = file(&[], &[&WEB]);
        assert_eq!(each(&file, "protect", "reason")[0], "lint");
        assert_eq!(file["protect"][0].get("added"), None);
        assert_eq!(
            file["protect"][1]["paths"][0].as_str(),
            Some("**/*.test.web")
        );
        assert_eq!(file["protect"][1]["added"].as_bool(), Some(false));
    }

    #[test]
    fn two_kinds_are_put_together_without_a_name_or_a_command_twice() {
        let (file, _) = file(&["lint", ".env"], &[preset("rust"), &WEB]);
        assert_eq!(
            each(&file, "gate", "name"),
            ["fmt", "clippy", "rust-test", "lint", "web-test"]
        );
        let allowed = ["cargo fmt", "cargo clippy", "cargo test", "web run"].map(Value::from);
        assert_eq!(file["agent"][0]["args"], Value::from(allowed.to_vec()));
        assert_eq!(file["worktree"]["copy"], Value::from(vec![".env"]));
        assert_eq!(file["protect"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn a_rule_that_two_kinds_have_is_written_once() {
        let kinds = [preset("ruby"), preset("javascript"), preset("python")];
        let (file, _) = file(&[], &kinds);
        for list in [&file["protect"], &file["risk"]["rule"]] {
            let rules = list.as_array().unwrap();
            for (index, rule) in rules.iter().enumerate() {
                assert!(!rules[..index].contains(rule), "{rule}");
            }
        }
        let risks = file["risk"]["rule"].as_array().unwrap().iter();
        let of_ci = risks.filter(|rule| rule["reason"].as_str() == Some("CI change"));
        assert_eq!(of_ci.count(), 1);
    }
}
