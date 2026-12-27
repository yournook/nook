use toml::{Table, Value};

use super::DEVELOPMENT;
use crate::fixture::{allowed, file, gates, needs_localhost, setup, writes};

/// Every program of the gates, in the group that each manager installs.
const WITH_GROUP: &str = "[project]\nname = \"small\"\ndependencies = [\"fastapi>=0.120\"]\n\
                          [dependency-groups]\n\
                          dev = [\"ruff\", \"Mypy>=1\", \"pyright\", \"pytest==9.0\"]\n";

fn names(file: &Table) -> Vec<&str> {
    gates(file).iter().map(|(name, _)| *name).collect()
}

fn runs_alone(file: &Table) -> bool {
    file.get("max_parallel").and_then(Value::as_integer) == Some(1)
}

fn suffix(file: &Table) -> Option<&str> {
    file.get("env")?.get("TOX_PARALLEL_ENV")?.as_str()
}

#[test]
fn the_lock_file_decides_what_installs_the_packages_and_runs_the_programs() {
    let pipfile = "[packages]\nfastapi = \"*\"\n[dev-packages]\nruff = \"*\"\nmypy = \"*\"\n\
                   pyright = \"*\"\npytest = {version = \"*\"}\n";
    for (lock, install, run, agent) in [
        ("uv.lock", "uv sync --locked", "uv run --locked ", "uv run "),
        (
            "poetry.lock",
            "poetry install",
            "poetry run ",
            "poetry run ",
        ),
        ("pdm.lock", "pdm sync", "pdm run ", "pdm run "),
        (
            "Pipfile.lock",
            "pipenv sync --dev",
            "pipenv run ",
            "pipenv run ",
        ),
        (
            "unlocked",
            "python3 -m venv .venv && .venv/bin/python -m pip install -e . && \
             .venv/bin/python -m pip install --upgrade pip && \
             .venv/bin/python -m pip install --group dev",
            ".venv/bin/",
            ".venv/bin/",
        ),
    ] {
        let files = [
            ("pyproject.toml", WITH_GROUP),
            ("Pipfile", pipfile),
            (lock, ""),
        ];
        let file = file("python", &files);
        let pytest = if lock == "unlocked" {
            "python -m pytest"
        } else {
            "pytest"
        };
        assert_eq!(setup(&file), Some(install), "{lock}");
        let caches: &[&str] = match lock {
            "uv.lock" => &["~/.cache/uv"],
            _ => &[],
        };
        assert_eq!(writes(&file), caches, "{lock}");
        let gates = gates(&file);
        let commands: Vec<_> = gates.iter().map(|(_, command)| *command).collect();
        assert_eq!(names(&file), ["lint", "fmt", "mypy", "pyright", "test"]);
        assert_eq!(commands[0], format!("{run}ruff check"));
        let format = format!("|| {run}ruff format --check --force-exclude \"$@\"");
        assert!(commands[1].contains(&format), "{}", commands[1]);
        let others = ["mypy .", "pyright", pytest].map(|program| format!("{run}{program}"));
        assert_eq!(commands[2..], others, "{lock}");
        let programs = ["ruff check", "ruff format", "mypy", "pyright", pytest];
        let programs = programs.map(|program| format!("{agent}{program}"));
        assert_eq!(allowed(&file), programs, "{lock}");
    }
}

#[test]
fn programs_in_an_extra_or_in_another_group_are_installed() {
    let extra = "[project.optional-dependencies]\nqa = [\"pytest\"]\n";
    let group = "[dependency-groups]\nqa = [\"ruff\"]\n";
    let no_program = "[project.optional-dependencies]\ndocs = [\"mkdocs\"]\n\
                      [dependency-groups]\ndocs = [\"sphinx\"]\n";
    let both = format!("{extra}{group}");
    for (lock, pyproject, install) in [
        ("uv.lock", no_program, "uv sync --locked"),
        ("uv.lock", extra, "uv sync --locked --all-extras"),
        ("uv.lock", group, "uv sync --locked --all-groups"),
        (
            "uv.lock",
            &both,
            "uv sync --locked --all-extras --all-groups",
        ),
        ("poetry.lock", extra, "poetry install --all-extras"),
        ("pdm.lock", extra, "pdm sync --group :all"),
    ] {
        let file = file("python", &[("pyproject.toml", pyproject), (lock, "")]);
        assert_eq!(setup(&file), Some(install), "{lock}: {pyproject}");
    }
}

#[test]
fn the_older_lists_of_each_manager_count_too() {
    for (lock, pyproject) in [
        ("uv.lock", "[tool.uv]\ndev-dependencies = [\"ruff\"]\n"),
        (
            "pdm.lock",
            "[tool.pdm.dev-dependencies]\nlint = [\"ruff\"]\n",
        ),
        (
            "poetry.lock",
            "[tool.poetry.group.lint.dependencies]\nruff = \"^0.14\"\n",
        ),
        (
            "poetry.lock",
            "[tool.poetry.dev-dependencies]\nruff = \"*\"\n",
        ),
        // Without its lock file, Poetry is still the only one that knows this table.
        ("unlocked", "[tool.poetry.dependencies]\nruff = \"*\"\n"),
    ] {
        let file = file("python", &[("pyproject.toml", pyproject), (lock, "")]);
        assert_eq!(names(&file), ["lint", "fmt"], "{lock}: {pyproject}");
    }
}

/// What the setup of pip installs.
fn installed(files: &[(&str, &str)]) -> String {
    let file = file("python", files);
    let installed = setup(&file).unwrap().to_owned();
    let installed = installed.replace(".venv/bin/python -m pip install ", "");
    installed.replace("python3 -m venv .venv && ", "")
}

#[test]
fn pip_installs_one_file_for_development_and_the_first_that_exists() {
    let base = ("requirements.txt", "ruff\n");
    for (index, expected) in DEVELOPMENT.iter().enumerate() {
        let mut files: Vec<_> = DEVELOPMENT[index..]
            .iter()
            .map(|file| (*file, "-r base.txt\n"))
            .collect();
        files.push(base);
        assert_eq!(installed(&files), format!("-r {expected}"));
    }
    // It has only what it adds, so the other one is still needed.
    let only_more = [base, ("requirements-dev.txt", "pytest\n")];
    let both = "-r requirements.txt && -r requirements-dev.txt";
    assert_eq!(installed(&only_more), both);
    assert_eq!(names(&file("python", &only_more)), ["lint", "fmt", "test"]);
    assert_eq!(installed(&[base]), "-r requirements.txt");
}

#[test]
fn the_packages_of_included_files_count() {
    for include in ["-r ", "-r", "--requirement ", "--requirement="] {
        let top = format!("{include}requirements/base.txt\n");
        let files = [
            ("requirements.txt", &*top),
            ("requirements/base.txt", "-r more.txt\nruff\n"),
            // They include each other.
            (
                "requirements/more.txt",
                "-r base.txt\npyright # a comment\n",
            ),
        ];
        let file = file("python", &files);
        assert_eq!(names(&file), ["lint", "fmt", "pyright"], "{include}");
    }
}

#[test]
fn settings_for_pytest_mean_that_it_runs_the_tests() {
    let pytest = [("test", ".venv/bin/python -m pytest")];
    for (name, content, expected) in [
        ("pytest.ini", "", true),
        (".pytest.ini", "", true),
        ("pytest.toml", "", true),
        (".pytest.toml", "", true),
        ("pyproject.toml", "[tool.pytest.ini_options]\n", true),
        ("tox.ini", "[tox]\n[pytest]\n", true),
        ("setup.cfg", "[tool:pytest]\n", true),
        ("tox.ini", "[tox]\n", false),
        ("pyproject.toml", "[tool.ruff]\n", false),
    ] {
        let files = [("requirements.txt", ""), ("manage.py", ""), (name, content)];
        let file = file("python", &files);
        assert_eq!(gates(&file) == pytest, expected, "{name}: {content}");
        let allowed = allowed(&file);
        assert_eq!(
            allowed == [".venv/bin/python -m pytest"],
            expected,
            "{name}"
        );
    }
}

#[test]
fn pip_installs_a_package_with_its_extra() {
    let install = installed;
    let requirements = ("requirements.txt", "ruff==0.14.0\n");
    let only_settings = ("pyproject.toml", "[project]\nname = \"a\"\n[tool.ruff]\n");
    let both = [requirements, only_settings];
    assert_eq!(install(&both), "-r requirements.txt");
    assert_eq!(names(&file("python", &both)), ["lint", "fmt"]);

    let package = ("pyproject.toml", "[build-system]\nrequires = []\n");
    assert_eq!(
        install(&[requirements, package]),
        "-r requirements.txt && -e ."
    );

    for name in ["dev", "test", "tests"] {
        let pyproject = format!(
            "[project]\nname = \"a\"\n[project.optional-dependencies]\n\
             docs = [\"mypy\"]\n{name} = [\"pytest-cov\"]\n"
        );
        let files = [("pyproject.toml", &*pyproject)];
        assert_eq!(install(&files), format!("-e '.[{name}]'"));
        // Nothing installs the other extra.
        assert_eq!(names(&file("python", &files)), ["test"]);
    }
}

#[test]
fn a_project_has_only_the_gates_of_its_programs() {
    for (packages, expected) in [
        ("", &[][..]),
        ("pytest", &["test"]),
        ("pytest-asyncio", &["test"]),
        ("mypy_extensions\npytestify", &[]),
        ("ruff\nblack", &["lint"]),
        ("# ruff\npyright", &["pyright"]),
    ] {
        let file = file("python", &[("requirements.txt", packages)]);
        assert_eq!(names(&file), expected, "{packages}");
    }
}

#[test]
fn mypy_gets_no_argument_if_its_settings_name_the_files() {
    for (name, content, command) in [
        ("pyproject.toml", "[tool.mypy]\nfiles = [\"src\"]\n", "mypy"),
        (
            "pyproject.toml",
            "[tool.mypy]\npackages = [\"a\"]\n",
            "mypy",
        ),
        ("pyproject.toml", "[tool.mypy]\nstrict = true\n", "mypy ."),
        ("mypy.ini", "[mypy]\nstrict = True\nfiles=src\n", "mypy"),
        (".mypy.ini", "[mypy]\nmodules = a\n", "mypy"),
        (
            "setup.cfg",
            "[options]\npackages = find:\n[mypy]\nstrict = True\n[a]\nfiles = b\n",
            "mypy .",
        ),
    ] {
        let files = [("requirements.txt", "mypy"), (name, content)];
        let file = file("python", &files);
        let expected = format!(".venv/bin/{command}");
        assert_eq!(gates(&file), [("mypy", &*expected)], "{content}");
    }
}

#[test]
fn django_without_pytest_runs_its_own_tests_one_task_at_a_time_on_a_server() {
    let with = |requirements| {
        let files = [("requirements.txt", requirements), ("manage.py", "")];
        file("python", &files)
    };
    let on_a_server = with("Django==5.2\npsycopg[binary]==3.2\n");
    let command = ".venv/bin/python manage.py test --noinput";
    assert_eq!(gates(&on_a_server), [("test", command)]);
    assert_eq!(allowed(&on_a_server), [".venv/bin/python manage.py test"]);
    assert!(runs_alone(&on_a_server));
    assert_eq!(suffix(&on_a_server), None);
    assert!(needs_localhost(&on_a_server));

    let on_a_file = with("Django==5.2\n");
    assert!(!runs_alone(&on_a_file));
    assert!(!needs_localhost(&on_a_file));
}

#[test]
fn with_pytest_django_each_task_has_its_own_test_database() {
    let requirements = "Django\npsycopg2-binary\npytest-django\n";
    let files = [("requirements.txt", requirements), ("manage.py", "")];
    let django = file("python", &files);
    assert_eq!(gates(&django), [("test", ".venv/bin/python -m pytest")]);
    assert_eq!(suffix(&django), Some("nook-$NOOK_TASK_ID-$NOOK_PROJECT"));
    assert!(!runs_alone(&django));
    assert!(needs_localhost(&django));

    let without_a_server = file("python", &[("requirements.txt", "pytest-django")]);
    assert_eq!(suffix(&without_a_server), None);
}

#[test]
fn a_project_that_reads_the_url_names_the_database_of_each_task_in_it() {
    let url = "postgres:///nook-$NOOK_TASK_ID-$NOOK_PROJECT";
    let driver = "psycopg\npytest-django\n";
    let with = |requirements: &str, name: &str, content: &str| {
        let files = [("requirements.txt", requirements), (name, content)];
        let file = file("python", &[&files[..], &[("manage.py", "")]].concat());
        let named = file.get("env").and_then(|env| env.get("DATABASE_URL"));
        let named = named.and_then(Value::as_str).map(str::to_owned);
        (named, suffix(&file).is_some(), runs_alone(&file))
    };
    let reads = "url = environ['DATABASE_URL']\n";
    let named = (Some(url.to_owned()), false, false);
    for package in ["django-environ", "dj-database-url"] {
        let requirements = format!("{driver}{package}\n");
        assert_eq!(with(&requirements, "a.txt", ""), named, "{package}");
    }
    for settings in [
        "settings.py",
        "settings/base.py",
        "config/django/base.py",
        "site/settings.py",
        "site/settings/base.py",
    ] {
        assert_eq!(with(driver, settings, reads), named, "{settings}");
    }

    // Nothing shows that the settings read it.
    let suffixed = (None, true, false);
    assert_eq!(with(driver, "config/a.md", reads), suffixed);
    assert_eq!(with(driver, "site/views.py", reads), suffixed);
    assert_eq!(with(driver, "settings.py", "DEBUG = True\n"), suffixed);
    // The URL would name a server of another kind.
    let mysql = "mysqlclient\npytest-django\ndjango-environ\n";
    assert_eq!(with(mysql, "a.txt", ""), suffixed);
    // manage.py test gets no name from Nook.
    let without = "psycopg\ndjango-environ\n";
    assert_eq!(with(without, "a.txt", ""), (None, false, true));
}

#[test]
fn other_tests_with_a_driver_for_a_server_run_one_task_at_a_time() {
    for (requirements, alone) in [
        ("fastapi\nasyncpg\npytest\n", true),
        ("fastapi\nasyncpg\n", false),
        ("fastapi\npytest\n", false),
        ("fastapi\nasyncpg\npytest\ntestcontainers\n", false),
    ] {
        let file = file("python", &[("requirements.txt", requirements)]);
        assert_eq!(runs_alone(&file), alone, "{requirements}");
        assert_eq!(needs_localhost(&file), alone, "{requirements}");
    }
}

/// How the gate for mutants ends in a project with `files`, all changed by the task, and
/// what it prints. `mutmut run` ends with `code`, and `mutmut results` prints `results`.
fn run_mutants(files: &[&str], code: u8, results: &str) -> (Option<i32>, String) {
    let gate: Table = super::MUTANTS.parse().unwrap();
    let gate = &gate["gate"][0];
    assert_eq!(gate["on_fail"].as_str(), Some("review"));
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let mut diff = Vec::new();
    for name in files {
        if *name != "gone.py" {
            std::fs::create_dir_all(path(name).parent().unwrap()).unwrap();
            std::fs::write(path(name), "").unwrap();
        }
        diff.push(format!(
            "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-a\n+b\n"
        ));
    }
    std::fs::write(path("task.diff"), diff.concat()).unwrap();
    std::fs::write(path("results"), results).unwrap();
    let mutmut = format!(
        "mutmut() {{ if test \"$1\" = run; then echo \"$@\"; return {code}; fi; cat results; }}"
    );
    let command = format!("{mutmut}\n{}", gate["command"].as_str().unwrap());
    let mut shell = std::process::Command::new("/bin/sh");
    shell.args(["-c", &command]).current_dir(dir.path());
    let output = shell.env("NOOK_DIFF", path("task.diff")).output().unwrap();
    let printed = String::from_utf8(output.stdout).unwrap();
    (output.status.code(), printed)
}

#[test]
fn the_gate_for_mutants_changes_only_the_code_of_the_task_and_no_test() {
    for (files, run) in [
        (&["shop/cart.py", "a.py"][..], "run shop.cart.x* a.x*\n"),
        (
            &["src/shop/__init__.py", "src/shop/latest.py"],
            "run shop.x* shop.latest.x*\n",
        ),
        (
            &[
                "tests/a.py",
                "test/a.py",
                "shop/test_a.py",
                "a_test.py",
                "shop/tests.py",
                "shop/tests_a.py",
                "conftest.py",
                "setup.py",
                "shop/migrations/0001_a.py",
                "b.py",
            ],
            "run b.x*\n",
        ),
        (&["README.md", "a.pyi", "gone.py", "tests/a.py"], ""),
    ] {
        assert_eq!(run_mutants(files, 0, ""), (Some(0), run.to_owned()));
    }
}

#[test]
fn the_gate_for_mutants_fails_if_one_survives_or_mutmut_fails() {
    let left = "    a.x_b__mutmut_1: not checked\n    a.x_b__mutmut_2: timeout\n";
    for (code, result, expected) in [
        (0, "", 0),
        (0, "    a.x_b__mutmut_3: survived\n", 1),
        (0, "    a.x_b__mutmut_3: no tests\n", 1),
        (2, "", 1),
    ] {
        let (ended, printed) = run_mutants(&["a.py"], code, &format!("{left}{result}"));
        assert_eq!(ended, Some(expected), "{result}");
        assert_eq!(printed, format!("run a.x*\n{result}"));
    }
    let gate: Table = super::MUTANTS.parse().unwrap();
    let mut shell = std::process::Command::new("/bin/sh");
    shell.args(["-c", gate["gate"][0]["command"].as_str().unwrap()]);
    let output = shell.env("NOOK_DIFF", "/missing").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn someone_can_name_the_kind_before_there_is_a_project() {
    let file = file("python", &[]);
    assert_eq!(setup(&file), None);
    assert_eq!(gates(&file), []);
}
