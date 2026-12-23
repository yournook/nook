//! Python projects, and what Django and `FastAPI` need on top.
//!
//! The command of a gate is fixed text, so each way to install packages has gates of its own,
//! as in `javascript.rs`.

use std::path::Path;

use toml::{Table, Value};

use crate::changed_files::changed_files;
use crate::rules::{CI, MIGRATIONS};
use crate::{Gate, Parallel, Preset, Rule, Setup};

use Manager::{Pdm, Pip, Pipenv, Poetry, Uv};

/// The gates of each manager. `$run` stands in front of a program in the command of a gate, and
/// `$agent` in front of one that the agent runs.
macro_rules! gates {
    ($($manager:ident: $run:literal, $agent:literal;)+) => {
        &[$(
            Gate {
                name: "lint",
                command: concat!($run, "ruff check"),
                timeout: "2m",
                agent_runs: concat!($agent, "ruff check"),
                applies: |dir| installs(dir, $manager, |it| it.has("ruff")),
            },
            // Black formats some code differently, so a project that has it does not use this.
            Gate {
                name: "fmt",
                command: changed_files!(
                    "*.py | *.pyi", $run, "ruff format --check --force-exclude"
                ),
                timeout: "2m",
                agent_runs: concat!($agent, "ruff format"),
                applies: |dir| {
                    installs(dir, $manager, |it| it.has("ruff") && !it.has("black"))
                },
            },
            Gate {
                name: "mypy",
                command: concat!($run, "mypy"),
                timeout: "10m",
                agent_runs: concat!($agent, "mypy"),
                applies: |dir| {
                    installs(dir, $manager, |it| it.has("mypy")) && mypy_knows_its_files(dir)
                },
            },
            Gate {
                name: "mypy",
                command: concat!($run, "mypy ."),
                timeout: "10m",
                agent_runs: concat!($agent, "mypy"),
                applies: |dir| {
                    installs(dir, $manager, |it| it.has("mypy")) && !mypy_knows_its_files(dir)
                },
            },
            Gate {
                name: "pyright",
                command: concat!($run, "pyright"),
                timeout: "10m",
                agent_runs: concat!($agent, "pyright"),
                applies: |dir| installs(dir, $manager, |it| it.has("pyright")),
            },
            Gate {
                name: "test",
                command: concat!($run, "pytest"),
                timeout: "10m",
                agent_runs: concat!($agent, "pytest"),
                applies: |dir| installs(dir, $manager, Packages::have_pytest),
            },
            // Without --noinput, Django asks whether to delete a database that a stopped run
            // left.
            Gate {
                name: "test",
                command: concat!($run, "python manage.py test --noinput"),
                timeout: "10m",
                agent_runs: concat!($agent, "python manage.py test"),
                applies: |dir| {
                    installs(dir, $manager, |it| !it.have_pytest()) && has_manage_py(dir)
                },
            },
        )+]
    };
}

/// Installs the file of requirements `$file` if there is one.
macro_rules! requirements {
    ($file:literal) => {
        Setup {
            command: concat!(".venv/bin/python -m pip install -r ", $file),
            applies: |dir| manager(dir) == Some(Pip) && dir.join($file).is_file(),
        }
    };
}

/// Installs the project itself with the extra `$name` if that has the programs of the gates.
macro_rules! extra {
    ($name:literal) => {
        Setup {
            command: concat!(".venv/bin/python -m pip install -e '.[", $name, "]'"),
            applies: |dir| is_installed_by_pip(dir) && extra_for_pip(dir) == Some($name),
        }
    };
}

pub(crate) static PYTHON: Preset = Preset {
    name: "python",
    title: "Python",
    found_by: &["pyproject.toml", "requirements.txt", "Pipfile.lock"],
    setup: &[
        Setup {
            command: "uv sync --locked",
            applies: |dir| installs(dir, Uv, |it| !it.in_an_extra && !it.in_a_group),
        },
        Setup {
            command: "uv sync --locked --all-extras",
            applies: |dir| installs(dir, Uv, |it| it.in_an_extra && !it.in_a_group),
        },
        Setup {
            command: "uv sync --locked --all-groups",
            applies: |dir| installs(dir, Uv, |it| !it.in_an_extra && it.in_a_group),
        },
        Setup {
            command: "uv sync --locked --all-extras --all-groups",
            applies: |dir| installs(dir, Uv, |it| it.in_an_extra && it.in_a_group),
        },
        Setup {
            command: "poetry install",
            applies: |dir| installs(dir, Poetry, |it| !it.in_an_extra),
        },
        Setup {
            command: "poetry install --all-extras",
            applies: |dir| installs(dir, Poetry, |it| it.in_an_extra),
        },
        Setup {
            command: "pdm sync",
            applies: |dir| installs(dir, Pdm, |it| !it.in_an_extra),
        },
        Setup {
            command: "pdm sync --group :all",
            applies: |dir| installs(dir, Pdm, |it| it.in_an_extra),
        },
        Setup {
            command: "pipenv sync --dev",
            applies: |dir| manager(dir) == Some(Pipenv),
        },
        Setup {
            command: "python3 -m venv .venv",
            applies: |dir| manager(dir) == Some(Pip),
        },
        requirements!("requirements.txt"),
        requirements!("requirements-dev.txt"),
        requirements!("requirements_dev.txt"),
        requirements!("dev-requirements.txt"),
        requirements!("requirements-test.txt"),
        requirements!("test-requirements.txt"),
        Setup {
            command: ".venv/bin/python -m pip install -e .",
            applies: |dir| is_installed_by_pip(dir) && extra_for_pip(dir).is_none(),
        },
        extra!("dev"),
        extra!("test"),
        extra!("tests"),
        // The pip of a new environment can be older than 25.1, the first that knows groups.
        Setup {
            command: ".venv/bin/python -m pip install --upgrade pip && \
                      .venv/bin/python -m pip install --group dev",
            applies: |dir| {
                manager(dir) == Some(Pip) && at(&pyproject(dir), GROUPS).get("dev").is_some()
            },
        },
    ],
    gates: gates! {
        Uv: "uv run --locked ", "uv run ";
        Poetry: "poetry run ", "poetry run ";
        Pdm: "pdm run ", "pdm run ";
        Pipenv: "pipenv run ", "pipenv run ";
        Pip: ".venv/bin/", ".venv/bin/";
    },
    review_gate: None,
    tests: &[
        "**/test_*.py",
        "**/*_test.py",
        "**/tests.py",
        "**/conftest.py",
        "**/test/**",
        "**/tests/**",
    ],
    // Each of them can turn a gate off, also when a task adds it.
    protect: &[Rule {
        paths: &[
            "**/ruff.toml",
            "**/.ruff.toml",
            "**/mypy.ini",
            "**/.mypy.ini",
            "**/pyrightconfig.json",
            "**/pytest.ini",
            "**/.pytest.ini",
            "**/pytest.toml",
            "**/.pytest.toml",
            "**/tox.ini",
        ],
        reason: "Decides how the gates judge a change",
    }],
    risk: &[
        Rule {
            paths: &[
                "**/pyproject.toml",
                "**/setup.cfg",
                "**/setup.py",
                "**/uv.lock",
                "**/uv.toml",
                "**/poetry.lock",
                "**/pdm.lock",
                "**/Pipfile",
                "**/Pipfile.lock",
                "**/*requirements*.txt",
                "**/requirements/**",
            ],
            reason: "Dependency change, or a change of the settings of the gates",
        },
        MIGRATIONS,
        // Those of Alembic, which most FastAPI projects with a database use.
        Rule {
            paths: &["**/alembic/versions/**"],
            reason: "Changes a database",
        },
        CI,
    ],
    copy: &[".env"],
    parallel: |dir| {
        let packages = manager(dir).map(|manager| Packages::of(dir, manager));
        let tested = packages.filter(|it| it.have_pytest() || has_manage_py(dir));
        match tested {
            Some(it) if it.need_a_server() && it.has("pytest-django") => Parallel::With {
                env: &[("TOX_PARALLEL_ENV", "nook-$NOOK_TASK_ID-$NOOK_PROJECT")],
                why: OWN,
            },
            Some(it) if it.need_a_server() => Parallel::OneAtATime { why: SHARED },
            _ => Parallel::Safe,
        }
    },
};

const OWN: &str = "\
Tasks run at the same time, and the tests of one would delete the test database of another.
pytest-django adds the value of TOX_PARALLEL_ENV to the name of the test database, so each
task has its own.";

const SHARED: &str = "\
The project has a driver for a database server, and Nook does not know how to give the tests
of each task a database of their own there. Those of two tasks would disturb each other. If
you put $NOOK_TASK_ID into the name of the database, or if the tests need no server, you can
delete this line.";

/// What installs the packages of a project and runs its programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Manager {
    Uv,
    Poetry,
    Pdm,
    Pipenv,
    /// pip, in an environment in `.venv`.
    Pip,
}

/// The first one that exists counts.
const LOCK_FILES: [(&str, Manager); 4] = [
    ("uv.lock", Uv),
    ("poetry.lock", Poetry),
    ("pdm.lock", Pdm),
    ("Pipfile.lock", Pipenv),
];

/// The files with requirements that the setup installs, see [`requirements`].
const REQUIREMENTS: [&str; 6] = [
    "requirements.txt",
    "requirements-dev.txt",
    "requirements_dev.txt",
    "dev-requirements.txt",
    "requirements-test.txt",
    "test-requirements.txt",
];

/// Packages that talk to a database server.
const DRIVERS: [&str; 11] = [
    "asyncmy",
    "asyncpg",
    "aiomysql",
    "mariadb",
    "mysql-connector-python",
    "mysqlclient",
    "pg8000",
    "psycopg",
    "psycopg2",
    "psycopg2-binary",
    "pymysql",
];

/// Packages with which the tests start a server of their own.
const OWN_SERVERS: [&str; 2] = ["pytest-postgresql", "testcontainers"];

// Where a `pyproject.toml` names packages.
const DEPENDENCIES: &[&str] = &["project", "dependencies"];
const EXTRAS: &[&str] = &["project", "optional-dependencies"];
const GROUPS: &[&str] = &["dependency-groups"];
const UV_DEV: &[&str] = &["tool", "uv", "dev-dependencies"];
const PDM_GROUPS: &[&str] = &["tool", "pdm", "dev-dependencies"];
const POETRY: &[&str] = &["tool", "poetry"];

/// The packages that a project asks for and that the setup installs.
#[derive(Debug, Default)]
struct Packages {
    names: Vec<String>,
    /// Whether an extra has a program of the gates, so that the extras have to be installed.
    in_an_extra: bool,
    /// Whether a group has one that uv does not install unless it is told to.
    in_a_group: bool,
}

impl Packages {
    fn of(dir: &Path, manager: Manager) -> Self {
        let pyproject = pyproject(dir);
        let mut packages = Self::default();
        match manager {
            Pip => {
                for file in REQUIREMENTS {
                    let text = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
                    packages.names.extend(text.lines().map(name_of));
                }
                if is_installed_by_pip(dir) {
                    packages.names.extend(names(&at(&pyproject, DEPENDENCIES)));
                    if let Some(extra) = extra_for_pip(dir) {
                        packages.names.extend(names(&at(&pyproject, EXTRAS)[extra]));
                    }
                }
                let dev = at(&pyproject, GROUPS).get("dev").map(names);
                packages.names.extend(dev.unwrap_or_default());
            }
            Pipenv => {
                let pipfile = table(&dir.join("Pipfile"));
                for list in ["packages", "dev-packages"] {
                    packages.names.extend(names(&at(&pipfile, &[list])));
                }
            }
            Uv | Poetry | Pdm => {
                let poetry = at(&pyproject, POETRY);
                let of_poetry = ["dependencies", "dev-dependencies"];
                let of_poetry = of_poetry.iter().filter_map(|list| poetry.get(list));
                packages.names.extend(of_poetry.flat_map(names));
                for (_, group) in entries(poetry.get("group")) {
                    let list = group.get("dependencies").map(names);
                    packages.names.extend(list.unwrap_or_default());
                }
                for list in [DEPENDENCIES, UV_DEV] {
                    packages.names.extend(names(&at(&pyproject, list)));
                }
                for (_, group) in entries(Some(&at(&pyproject, PDM_GROUPS))) {
                    packages.names.extend(names(group));
                }
                for (name, group) in entries(Some(&at(&pyproject, GROUPS))) {
                    let group = names(group);
                    packages.in_a_group |= name != "dev" && has_a_program(&group);
                    packages.names.extend(group);
                }
                for (_, extra) in entries(Some(&at(&pyproject, EXTRAS))) {
                    let extra = names(extra);
                    packages.in_an_extra |= has_a_program(&extra);
                    packages.names.extend(extra);
                }
            }
        }
        packages
    }

    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|it| it == name)
    }

    /// Whether they have pytest or an extension, which brings it.
    fn have_pytest(&self) -> bool {
        self.names.iter().any(|name| is_pytest(name))
    }

    fn need_a_server(&self) -> bool {
        DRIVERS.iter().any(|driver| self.has(driver))
            && !OWN_SERVERS.iter().any(|server| self.has(server))
    }
}

fn is_pytest(name: &str) -> bool {
    name == "pytest" || name.starts_with("pytest-")
}

fn has_a_program(names: &[String]) -> bool {
    let is_one = |name: &String| ["ruff", "mypy", "pyright"].contains(&&**name) || is_pytest(name);
    names.iter().any(is_one)
}

fn manager(dir: &Path) -> Option<Manager> {
    let locked = LOCK_FILES.iter().find(|(file, _)| dir.join(file).is_file());
    if let Some(&(_, manager)) = locked {
        Some(manager)
    } else if !entries(Some(&at(&pyproject(dir), POETRY))).is_empty() {
        Some(Poetry)
    } else {
        let files = ["pyproject.toml", "requirements.txt"];
        let is_python = files.iter().any(|file| dir.join(file).is_file());
        is_python.then_some(Pip)
    }
}

/// Whether `manager` installs the packages of the project, and they are as `are` says.
fn installs(dir: &Path, manager: Manager, are: impl Fn(&Packages) -> bool) -> bool {
    self::manager(dir) == Some(manager) && are(&Packages::of(dir, manager))
}

/// Whether pip installs the project itself. One with a `requirements.txt` can have a
/// `pyproject.toml` only for the settings of its programs.
fn is_installed_by_pip(dir: &Path) -> bool {
    let pyproject = pyproject(dir);
    let is_package = pyproject.contains_key("build-system")
        || pyproject.contains_key("project") && !dir.join("requirements.txt").is_file();
    manager(dir) == Some(Pip) && is_package
}

/// The extra with the programs of the gates.
fn extra_for_pip(dir: &Path) -> Option<&'static str> {
    let extras = at(&pyproject(dir), EXTRAS);
    let has_one = |extra: &&str| {
        extras
            .get(extra)
            .is_some_and(|it| has_a_program(&names(it)))
    };
    ["dev", "test", "tests"].into_iter().find(has_one)
}

fn has_manage_py(dir: &Path) -> bool {
    dir.join("manage.py").is_file()
}

/// Whether the settings of mypy say which files it checks. An argument would replace them.
fn mypy_knows_its_files(dir: &Path) -> bool {
    const FILES: [&str; 3] = ["files", "packages", "modules"];
    let settings = at(&pyproject(dir), &["tool", "mypy"]);
    let in_an_ini = ["mypy.ini", ".mypy.ini", "setup.cfg"].iter().any(|file| {
        let text = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        let lines = text.lines().skip_while(|line| line.trim() != "[mypy]");
        let mut lines = lines.skip(1).take_while(|line| !line.starts_with('['));
        lines.any(|line| {
            let key = line.split_once('=').map(|(key, _)| key.trim());
            key.is_some_and(|key| FILES.contains(&key))
        })
    });
    in_an_ini || FILES.iter().any(|key| settings.get(key).is_some())
}

/// The `pyproject.toml`, or an empty table if it is missing or no TOML.
fn pyproject(dir: &Path) -> Table {
    table(&dir.join("pyproject.toml"))
}

fn table(file: &Path) -> Table {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.parse().unwrap_or_default()
}

/// What is at `path` in `table`, or an empty table if nothing is.
fn at(table: &Table, path: &[&str]) -> Value {
    let start = Value::Table(table.clone());
    let found = path.iter().try_fold(&start, |value, key| value.get(key));
    found.cloned().unwrap_or_else(|| Value::Table(Table::new()))
}

/// The keys of a table and what they stand for.
fn entries(table: Option<&Value>) -> Vec<(&String, &Value)> {
    let table = table.and_then(Value::as_table);
    table.into_iter().flatten().collect()
}

/// The names of the packages in a list of requirements, or in a table that has them as keys.
fn names(packages: &Value) -> Vec<String> {
    match packages {
        Value::Array(list) => list.iter().filter_map(Value::as_str).map(name_of).collect(),
        Value::Table(table) => table.keys().map(|name| name_of(name)).collect(),
        _ => Vec::new(),
    }
}

/// The name in a requirement such as `psycopg[binary]>=3.2`, as the package index writes it.
fn name_of(requirement: &str) -> String {
    let requirement = requirement.trim_start();
    let end = requirement.find(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c));
    let name = &requirement[..end.unwrap_or(requirement.len())];
    name.to_ascii_lowercase().replace(['_', '.'], "-")
}

#[cfg(test)]
mod tests {
    use toml::{Table, Value};

    use super::REQUIREMENTS;
    use crate::fixture::{allowed, file, gates, setup};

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
            assert_eq!(setup(&file), Some(install), "{lock}");
            let gates = gates(&file);
            let commands: Vec<_> = gates.iter().map(|(_, command)| *command).collect();
            assert_eq!(names(&file), ["lint", "fmt", "mypy", "pyright", "test"]);
            assert_eq!(commands[0], format!("{run}ruff check"));
            let format = format!("|| {run}ruff format --check --force-exclude \"$@\"");
            assert!(commands[1].contains(&format), "{}", commands[1]);
            let others = ["mypy .", "pyright", "pytest"].map(|program| format!("{run}{program}"));
            assert_eq!(commands[2..], others, "{lock}");
            let programs = ["ruff check", "ruff format", "mypy", "pyright", "pytest"];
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

    #[test]
    fn pip_installs_each_file_of_requirements_and_a_package_with_its_extra() {
        let install = |files: &[(&str, &str)]| {
            let file = file("python", files);
            let installed = setup(&file).unwrap().to_owned();
            let installed = installed.replace(".venv/bin/python -m pip install ", "");
            installed.replace("python3 -m venv .venv && ", "")
        };
        let all: Vec<_> = REQUIREMENTS.iter().map(|file| (*file, "")).collect();
        let expected: Vec<_> = REQUIREMENTS.iter().map(|f| format!("-r {f}")).collect();
        assert_eq!(install(&all), expected.join(" && "));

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

        assert!(!runs_alone(&with("Django==5.2\n")));
    }

    #[test]
    fn with_pytest_django_each_task_has_its_own_test_database() {
        let requirements = "Django\npsycopg2-binary\npytest-django\n";
        let files = [("requirements.txt", requirements), ("manage.py", "")];
        let django = file("python", &files);
        assert_eq!(gates(&django), [("test", ".venv/bin/pytest")]);
        assert_eq!(suffix(&django), Some("nook-$NOOK_TASK_ID-$NOOK_PROJECT"));
        assert!(!runs_alone(&django));

        let without_a_server = file("python", &[("requirements.txt", "pytest-django")]);
        assert_eq!(suffix(&without_a_server), None);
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
        }
    }

    #[test]
    fn someone_can_name_the_kind_before_there_is_a_project() {
        let file = file("python", &[]);
        assert_eq!(setup(&file), None);
        assert_eq!(gates(&file), []);
    }
}
