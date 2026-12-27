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
