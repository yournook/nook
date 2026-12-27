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
