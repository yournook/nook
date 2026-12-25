//! JavaScript and TypeScript projects, which have a `package.json`.
//!
//! The command of a gate is fixed text, so each package manager has gates of its own. A project
//! has only one manager, so at most one gate of each name applies.

use std::path::Path;

use serde_json::Value;

use crate::rules::{CI, MIGRATIONS};
use crate::{Gate, Parallel, Preset, Rule, Setup};

use Manager::{Bun, Npm, Pnpm, Yarn};

/// A gate in place of the script `$name` if that never ends. It fails at once and says why,
/// because without it, a task would pass although nothing ran the script.
macro_rules! endless {
    ($name:literal) => {
        Gate {
            name: $name,
            command: concat!(
                "echo 'The script ",
                $name,
                " in package.json watches the files and never ends. ",
                "Write a command here that ends.' >&2; exit 1"
            ),
            timeout: "1m",
            agent_runs: "echo",
            applies: |dir| script(dir, $name) == Script::Watches,
        }
    };
}

const CHOICES: &str = r#"# Faster tools that can take the place of a gate above. Each task runs the gates in a
# worktree of its own without a warm cache, so a slow check adds to every task. The
# results are not always the same as those of the tools that your project uses, so
# compare them on your default branch first. Add each tool to the devDependencies.
#
# Oxfmt checks the format:
[[gate]]
name = "fmt"
command = "npx --no-install oxfmt --check"
timeout = "2m"
# Oxlint has many of the rules of ESLint. Turn the slow ones off there, and keep the
# gate `lint` for the others:
[[gate]]
name = "oxlint"
command = "npx --no-install oxlint"
timeout = "2m"
# TypeScript 7 checks the types with the command of the versions before it. Raise the
# version of `typescript` in the package.json for it:
[[gate]]
name = "typecheck"
command = "npx --no-install tsc --noEmit"
timeout = "5m"
# Vitest without isolation. Tests that share state can then fail at random. If a gate has
# another result on the same commit, Nook marks it as flaky, and a person has to look:
[[gate]]
name = "test"
command = "CI=true npx --no-install vitest run --no-isolate"
timeout = "10m""#;

const MUTANTS: &str = r#"# Changes the JavaScript and TypeScript code in the files of the task, and tells whether
# a test notices. It needs https://stryker-mutator.io. Set `thresholds.break` in its
# settings, because it always passes otherwise, and let Git ignore `.stryker-tmp` and
# `reports`.
[[gate]]
name = "mutants"
command = '''
changes=$(git -c core.quotePath=false apply --allow-empty --whitespace=nowarn --numstat "$NOOK_DIFF") || exit 1
files=$(printf '%s\n' "$changes" | cut -f3- | grep -E '\.[cm]?[jt]sx?$' |
  grep -Ev '(^|/)(__tests__|tests?|fixtures)/|(^|/)(test|spec)\.|\.(test|spec|cy|config|d)\.' |
  grep -Ev '(^|/)test-[^/]*$|([-_](test|spec)|Spec)\.[^./]*$' |
  while IFS= read -r file; do if test -f "$file"; then printf '%s,' "$file"; fi; done)
test -z "$files" || npx --no-install stryker run --mutate "${files%,}"'''
timeout = "30m"
on_fail = "review"
exclusive = true"#;

pub(crate) static JAVASCRIPT: Preset = Preset {
    name: "javascript",
    title: "JavaScript or TypeScript",
    found_by: &["package.json"],
    setup: &[
        Setup {
            command: "npm ci",
            applies: |dir| locked_by(dir) == Some(Npm),
        },
        Setup {
            command: "pnpm install --frozen-lockfile",
            applies: |dir| locked_by(dir) == Some(Pnpm),
        },
        Setup {
            command: "yarn install",
            applies: |dir| locked_by(dir) == Some(Yarn),
        },
        Setup {
            command: "bun install --frozen-lockfile",
            applies: |dir| locked_by(dir) == Some(Bun),
        },
        // `npm ci` needs a lock file, and a new one would be part of the change of every task.
        Setup {
            command: "npm install --no-package-lock",
            applies: |dir| locked_by(dir).is_none() && dir.join("package.json").is_file(),
        },
    ],
    // The build is the last one, because it can write files that Git does not ignore. Nook
    // starts no gate in a worktree that differs from the commit.
    prepare: &[],
    teardown: &[],
    reclaim: &["dist"],
    reclaim_with_setup: &["node_modules"],
    env: &[],
    // The caches of the package managers are for installing, which only the setup does.
    write: &[],
    localhost: |_| false,
    gates: &[
        gate("typecheck", "npm run typecheck", |dir| {
            runs(dir, Npm, "typecheck")
        }),
        gate("typecheck", "pnpm run typecheck", |dir| {
            runs(dir, Pnpm, "typecheck")
        }),
        gate("typecheck", "yarn run typecheck", |dir| {
            runs(dir, Yarn, "typecheck")
        }),
        gate("typecheck", "bun run typecheck", |dir| {
            runs(dir, Bun, "typecheck")
        }),
        // Without --no-install, npx would fetch an unrelated package that is called tsc.
        gate("typecheck", "npx --no-install tsc --noEmit", |dir| {
            needs_tsc(dir, Npm)
        }),
        gate("typecheck", "pnpm exec tsc --noEmit", |dir| {
            needs_tsc(dir, Pnpm)
        }),
        gate("typecheck", "yarn run tsc --noEmit", |dir| {
            needs_tsc(dir, Yarn)
        }),
        gate("typecheck", "bun run tsc --noEmit", |dir| {
            needs_tsc(dir, Bun)
        }),
        endless!("typecheck"),
        gate("lint", "npm run lint", |dir| runs(dir, Npm, "lint")),
        gate("lint", "pnpm run lint", |dir| runs(dir, Pnpm, "lint")),
        gate("lint", "yarn run lint", |dir| runs(dir, Yarn, "lint")),
        gate("lint", "bun run lint", |dir| runs(dir, Bun, "lint")),
        endless!("lint"),
        // Some test programs watch the files unless CI is set.
        Gate {
            command: "CI=true npm run test",
            ..gate("test", "npm run test", |dir| runs(dir, Npm, "test"))
        },
        Gate {
            command: "CI=true pnpm run test",
            ..gate("test", "pnpm run test", |dir| runs(dir, Pnpm, "test"))
        },
        Gate {
            command: "CI=true yarn run test",
            ..gate("test", "yarn run test", |dir| runs(dir, Yarn, "test"))
        },
        Gate {
            command: "CI=true bun run test",
            ..gate("test", "bun run test", |dir| runs(dir, Bun, "test"))
        },
        endless!("test"),
        gate("build", "npm run build", |dir| runs(dir, Npm, "build")),
        gate("build", "pnpm run build", |dir| runs(dir, Pnpm, "build")),
        gate("build", "yarn run build", |dir| runs(dir, Yarn, "build")),
        gate("build", "bun run build", |dir| runs(dir, Bun, "build")),
        gate("build", "npx --no-install next build", |dir| {
            needs_next_build(dir, Npm)
        }),
        gate("build", "pnpm exec next build", |dir| {
            needs_next_build(dir, Pnpm)
        }),
        gate("build", "yarn run next build", |dir| {
            needs_next_build(dir, Yarn)
        }),
        gate("build", "bun run next build", |dir| {
            needs_next_build(dir, Bun)
        }),
        endless!("build"),
    ],
    choices: Some(CHOICES),
    review_gate: Some(MUTANTS),
    // Nook compares the tests themselves, but not the files that they read.
    tests: &[
        "**/*.snap",
        "**/__snapshots__/**",
        "**/__fixtures__/**",
        "**/fixtures/**",
    ],
    // Each of them can turn a gate off, also when a task adds it. That of Next.js can make the
    // build ignore wrong types, and that of a package manager can name another shell.
    protect: &[Rule {
        paths: &[
            "**/tsconfig.json",
            "**/tsconfig.*.json",
            "**/jsconfig.json",
            "**/eslint.config.*",
            "**/.eslintrc",
            "**/.eslintrc.*",
            "**/.eslintignore",
            "**/biome.json",
            "**/biome.jsonc",
            "**/.oxlintrc.json",
            "**/.prettierrc",
            "**/.prettierrc.*",
            "**/prettier.config.*",
            "**/.prettierignore",
            "**/jest.config.*",
            "**/vitest.config.*",
            "**/.mocharc.*",
            "**/playwright.config.*",
            "**/cypress.config.*",
            "**/stryker.conf.*",
            "**/stryker.config.*",
            "**/.oxfmtrc.*",
            "**/next.config.*",
            "**/.npmrc",
            "**/.yarnrc",
            "**/.yarnrc.yml",
            "**/bunfig.toml",
        ],
        reason: "Decides how the gates judge a change",
    }],
    risk: &[
        Rule {
            paths: &[
                "**/package.json",
                "**/package-lock.json",
                "**/npm-shrinkwrap.json",
                "**/pnpm-lock.yaml",
                "**/pnpm-workspace.yaml",
                "**/yarn.lock",
                "**/bun.lock",
                "**/bun.lockb",
            ],
            reason: "Dependency change, or a change of the scripts that the gates run",
        },
        MIGRATIONS,
        CI,
    ],
    copy: &[".env", ".env.local"],
    parallel: |_| Parallel::Safe,
};

/// What installs the packages of a project and runs its scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Manager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

/// The first one that exists counts. Those of npm are last, because a project that uses another
/// manager can still have one from before.
const LOCK_FILES: [(&str, Manager); 6] = [
    ("pnpm-lock.yaml", Pnpm),
    ("yarn.lock", Yarn),
    ("bun.lock", Bun),
    ("bun.lockb", Bun),
    ("package-lock.json", Npm),
    ("npm-shrinkwrap.json", Npm),
];

/// What a script in the `package.json` can do for a gate.
#[derive(Debug, PartialEq, Eq)]
enum Script {
    Missing,
    Ends,
    /// It asks for watching the files itself, so `CI` may not turn that off.
    Watches,
}

/// Words of a script that keep it running.
const WATCHING: [&str; 6] = [
    "watch",
    "--watch",
    "--watch=true",
    "--watchAll",
    "--watchAll=true",
    "nodemon",
];

/// A gate whose command the agent may run too, with any further arguments.
const fn gate(name: &'static str, command: &'static str, applies: fn(&Path) -> bool) -> Gate {
    Gate {
        name,
        command,
        timeout: "10m",
        agent_runs: command,
        applies,
    }
}

fn locked_by(dir: &Path) -> Option<Manager> {
    let mut files = LOCK_FILES.iter();
    let found = files.find(|(file, _)| dir.join(file).is_file());
    found.map(|&(_, manager)| manager)
}

fn is_run_by(dir: &Path, manager: Manager) -> bool {
    locked_by(dir).unwrap_or(Npm) == manager
}

/// The `package.json`, or null if it is missing or no JSON.
fn package(dir: &Path) -> Value {
    let text = std::fs::read_to_string(dir.join("package.json")).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn script(dir: &Path, name: &str) -> Script {
    match package(dir)["scripts"][name].as_str() {
        None => Script::Missing,
        // `npm init` writes a script `test` that only fails.
        Some(text) if text.contains("no test specified") => Script::Missing,
        Some(text) if text.split_whitespace().any(|word| WATCHING.contains(&word)) => {
            Script::Watches
        }
        Some(_) => Script::Ends,
    }
}

fn runs(dir: &Path, manager: Manager, name: &str) -> bool {
    is_run_by(dir, manager) && script(dir, name) == Script::Ends
}

/// Whether only the compiler itself can check the types. The build of Next.js checks them, and
/// writes declarations that the compiler misses in a new worktree.
fn needs_tsc(dir: &Path, manager: Manager) -> bool {
    is_run_by(dir, manager)
        && dir.join("tsconfig.json").is_file()
        && script(dir, "typecheck") == Script::Missing
        && !has_next(dir)
}

fn needs_next_build(dir: &Path, manager: Manager) -> bool {
    is_run_by(dir, manager) && has_next(dir) && script(dir, "build") == Script::Missing
}

fn has_next(dir: &Path) -> bool {
    let package = package(dir);
    let mut lists = ["dependencies", "devDependencies"].iter();
    lists.any(|list| package[list]["next"].is_string())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use crate::fixture::{allowed, file, gates, setup};

    const SCRIPTS: &str = r#"{"scripts": {
        "typecheck": "tsc", "lint": "eslint .", "test": "vitest", "build": "vite build"
    }}"#;

    #[test]
    fn the_lock_file_decides_what_installs_the_packages_and_runs_the_scripts() {
        for (lock, install, manager) in [
            ("package-lock.json", "npm ci", "npm"),
            ("npm-shrinkwrap.json", "npm ci", "npm"),
            ("pnpm-lock.yaml", "pnpm install --frozen-lockfile", "pnpm"),
            ("yarn.lock", "yarn install", "yarn"),
            ("bun.lock", "bun install --frozen-lockfile", "bun"),
            ("bun.lockb", "bun install --frozen-lockfile", "bun"),
        ] {
            let file = file("javascript", &[("package.json", SCRIPTS), (lock, "")]);
            assert_eq!(setup(&file), Some(install), "{lock}");
            let script = |name: &str| format!("{manager} run {name}");
            let expected = [
                ("typecheck", &*script("typecheck")),
                ("lint", &script("lint")),
                ("test", &format!("CI=true {}", script("test"))),
                ("build", &script("build")),
            ];
            assert_eq!(gates(&file), expected, "{lock}");
            let scripts = ["typecheck", "lint", "test", "build"].map(script);
            assert_eq!(allowed(&file), scripts, "{lock}");
        }
    }

    #[test]
    fn another_manager_comes_before_an_old_lock_file_of_npm() {
        let files = [
            ("package.json", SCRIPTS),
            ("package-lock.json", ""),
            ("yarn.lock", ""),
        ];
        assert_eq!(setup(&file("javascript", &files)), Some("yarn install"));
    }

    #[test]
    fn without_a_lock_file_npm_installs_and_writes_none() {
        let with_scripts = file("javascript", &[("package.json", SCRIPTS)]);
        let install = Some("npm install --no-package-lock");
        assert_eq!(setup(&with_scripts), install);
        assert_eq!(gates(&with_scripts)[1], ("lint", "npm run lint"));

        // Someone can name the kind before there is a project.
        assert_eq!(setup(&file("javascript", &[])), None);
    }

    #[test]
    fn a_script_that_is_missing_gets_no_gate() {
        let of_npm_init = r#"{"scripts": {"test": "echo \"Error: no test specified\" && exit 1"}}"#;
        for (package, names) in [
            (r#"{"scripts": {"lint": "eslint ."}}"#, &["lint"][..]),
            (r#"{"scripts": {"dev": "vite --watch"}}"#, &[]),
            (of_npm_init, &[]),
            ("{}", &[]),
            ("no JSON", &[]),
        ] {
            let file = file("javascript", &[("package.json", package)]);
            let found: Vec<_> = gates(&file).iter().map(|(name, _)| *name).collect();
            assert_eq!(found, names, "{package}");
        }
    }

    #[test]
    fn typescript_without_a_script_is_checked_by_the_compiler() {
        for (lock, command) in [
            ("package-lock.json", "npx --no-install tsc --noEmit"),
            ("pnpm-lock.yaml", "pnpm exec tsc --noEmit"),
            ("yarn.lock", "yarn run tsc --noEmit"),
            ("bun.lock", "bun run tsc --noEmit"),
        ] {
            let files = [("package.json", "{}"), ("tsconfig.json", "{}"), (lock, "")];
            let file = file("javascript", &files);
            assert_eq!(gates(&file), [("typecheck", command)], "{lock}");
            assert_eq!(allowed(&file), [command], "{lock}");
        }

        let files = [("package.json", SCRIPTS), ("tsconfig.json", "{}")];
        let with_a_script = file("javascript", &files);
        assert_eq!(gates(&with_a_script).len(), 4);
        assert_eq!(gates(&with_a_script)[0].1, "npm run typecheck");
    }

    #[test]
    fn a_script_that_watches_gets_a_gate_that_fails_and_says_so() {
        for script in [
            "jest --watch",
            "jest --watchAll",
            "jest --watch=true",
            "jest --watchAll=true",
            "vitest watch",
            "nodemon test.js",
        ] {
            for name in ["typecheck", "lint", "test", "build"] {
                let package = format!(r#"{{"scripts": {{"{name}": "{script}"}}}}"#);
                let file = file("javascript", &[("package.json", &package)]);
                let gates = gates(&file);
                assert_eq!(gates.len(), 1, "{gates:?}");
                let (gate, command) = gates[0];
                assert_eq!(gate, name, "{script}");

                let shell = Command::new("/bin/sh").args(["-c", command]).output();
                let shell = shell.unwrap();
                assert_eq!(shell.status.code(), Some(1), "{command}");
                let expected = format!(
                    "The script {name} in package.json watches the files and never ends. \
                     Write a command here that ends.\n"
                );
                assert_eq!(String::from_utf8(shell.stderr).unwrap(), expected);
            }
        }
    }

    #[test]
    fn a_script_that_turns_watching_off_is_run() {
        for script in ["jest --watchAll=false", "vitest --no-watch", "vitest run"] {
            let package = format!(r#"{{"scripts": {{"test": "{script}"}}}}"#);
            let file = file("javascript", &[("package.json", &package)]);
            assert_eq!(gates(&file), [("test", "CI=true npm run test")]);
        }
    }

    #[test]
    fn next_js_is_built_and_its_build_checks_the_types() {
        for (lock, command) in [
            ("package-lock.json", "npx --no-install next build"),
            ("pnpm-lock.yaml", "pnpm exec next build"),
            ("yarn.lock", "yarn run next build"),
            ("bun.lock", "bun run next build"),
        ] {
            for list in ["dependencies", "devDependencies"] {
                let package = format!(r#"{{"{list}": {{"next": "16.0.0"}}}}"#);
                let files = [
                    ("package.json", &*package),
                    ("tsconfig.json", "{}"),
                    (lock, ""),
                ];
                assert_eq!(gates(&file("javascript", &files)), [("build", command)]);
            }
        }

        let package = r#"{"dependencies": {"next": "16.0.0"}, "scripts": {"build": "next build"}}"#;
        let file = file("javascript", &[("package.json", package)]);
        assert_eq!(gates(&file), [("build", "npm run build")]);
    }

    #[test]
    fn the_gate_for_mutants_changes_only_the_code_of_the_task_and_no_test() {
        let gate: toml::Table = super::MUTANTS.parse().unwrap();
        let gate = &gate["gate"][0];
        assert_eq!(gate["on_fail"].as_str(), Some("review"));
        let command = gate["command"].as_str().unwrap();
        for (names, mutated) in [
            (
                &["src/a.ts", "lib/b c.jsx", "d.mjs"][..],
                "src/a.ts,lib/b c.jsx,d.mjs",
            ),
            (
                &["src/testing.js", "src/latest/a.cts", "test-kit/inspec.js"],
                "src/testing.js,src/latest/a.cts,test-kit/inspec.js",
            ),
            (
                &[
                    "a.test.ts",
                    "b.spec.js",
                    "test.js",
                    "src/spec.js",
                    "src/test-a.js",
                    "a-test.js",
                    "a_test.js",
                    "a-spec.js",
                    "a_spec.js",
                    "aSpec.js",
                    "test/c.js",
                    "src/__tests__/d.ts",
                    "e.ts",
                ],
                "e.ts",
            ),
            (
                &["README.md", "a.json", "vite.config.ts", "b.d.ts", "gone.js"],
                "",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = |name: &str| dir.path().join(name);
            let mut diff = Vec::new();
            for name in names {
                if *name != "gone.js" {
                    std::fs::create_dir_all(path(name).parent().unwrap()).unwrap();
                    std::fs::write(path(name), "").unwrap();
                }
                let end = if name.contains(' ') { "\t" } else { "" };
                diff.push(format!(
                    "diff --git a/{name} b/{name}\n--- a/{name}{end}\n+++ b/{name}{end}\n\
                     @@ -1 +1 @@\n-a\n+b\n"
                ));
            }
            std::fs::write(path("task.diff"), diff.concat()).unwrap();
            // Stands for `npx`, and shows what it gets.
            let command = format!("npx() {{ printf '%s|' \"$@\"; }}\n{command}");
            let mut shell = Command::new("/bin/sh");
            shell
                .args(["-c", &command])
                .env("NOOK_DIFF", path("task.diff"));
            let output = shell.current_dir(dir.path()).output().unwrap();
            assert!(output.status.success(), "{names:?}: {output:?}");
            let expected = if mutated.is_empty() {
                String::new()
            } else {
                format!("--no-install|stryker|run|--mutate|{mutated}|")
            };
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        }

        let mut shell = Command::new("/bin/sh");
        let output = shell
            .args(["-c", command])
            .env("NOOK_DIFF", "/missing")
            .output();
        assert_eq!(output.unwrap().status.code(), Some(1));
    }
}
