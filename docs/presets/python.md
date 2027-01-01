# Python

If the top directory of a repository has a `pyproject.toml`, a `requirements.txt`, or a `Pipfile.lock`, `nook init` writes a `nook.toml` for Python. `nook init --preset python` does so without asking. nook looks only at the top directory, so it does not find a project in `backend/`.

## Setup

The lock file determines what prepares each worktree and runs the programs. If there are several, the first one in this table counts.

| File | Setup | Programs run with |
|---|---|---|
| `uv.lock` | `uv sync --locked` | `uv run --locked` |
| `poetry.lock`, or `[tool.poetry]` in the `pyproject.toml` | `poetry install` | `poetry run` |
| `pdm.lock` | `pdm sync` | `pdm run` |
| `Pipfile.lock` | `pipenv sync --dev` | `pipenv run` |
| None of them | `python3 -m venv .venv`, then pip | `.venv/bin/` |

- If an extra contains a program that the gates use, uv, Poetry, and PDM install all extras. If a dependency group other than `dev` contains one, uv installs all groups.
- pip installs the first of these files that exists: `requirements/local.txt`, `requirements/dev.txt`, `requirements/test.txt`, `requirements-dev.txt`, `requirements_dev.txt`, `dev-requirements.txt`, `requirements-test.txt`, and `test-requirements.txt`. It installs `requirements.txt` too, unless that file includes another one with `-r`. If none of them exists, it installs only `requirements.txt`. nook also reads the files that these include.
- pip also installs the project itself if the `pyproject.toml` has a `[build-system]`, or if it has a `[project]` and there is no `requirements.txt`. This includes the first of the extras `dev`, `test`, and `tests` that contains a program that the gates use. The dependency group `dev` is installed too.
- Let Git ignore `.venv`, `__pycache__`, and `*.egg-info/`, which pip makes when it installs the project. What the setup makes [is left out of the change](../task-model.md#what-the-setup-made) in any case, and the details of the task show the lines for the `.gitignore`. A `__pycache__` that the agent or a gate makes is not left out: it becomes part of the change, or stops the gates that run after it.
- Each worktree gets a copy of `.env` if it exists when you run `nook init` and Git does not have it. `nook init` says so before it writes the file. The agent can read the copy.
- `reclaim` lists `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, and `.venv`, so nook [removes them](../security-model.md#what-nook-protects) from the worktree of a task that nobody has continued for a while. The setup runs again before the next run. This has not been tried with Poetry, PDM, and pipenv.

## Gates

A project gets gates only for the programs that the setup installs. A program that is installed only by a tool such as pre-commit gets none.

| Gate | If the project has | Command |
|---|---|---|
| `lint` | Ruff | `ruff check` |
| `fmt` | Ruff and not Black | `ruff format --check --force-exclude` with the Python files that the task changed |
| `mypy` | mypy | `mypy`, or `mypy .` if its settings name no files |
| `pyright` | Pyright | `pyright` |
| `test` | pytest, an extension of it, or settings for it | `pytest`, with pip `python -m pytest` |
| `test` | A `manage.py` and no pytest | `python manage.py test --noinput` |

These count as settings for pytest: a `pytest.ini` or `pytest.toml`, with or without a dot in front, `[tool.pytest]` in the `pyproject.toml`, `[pytest]` in the `tox.ini`, and `[tool:pytest]` in the `setup.cfg`. If a project has them, the setup has to install pytest.

The gate `fmt` skips files that no task touched, because another version of Ruff can format them differently. A task that changes such a file has to format it. If your project uses Ruff only as a linter, delete the gate.

### Mutation testing

The file contains a commented-out gate with [mutmut](https://github.com/boxed/mutmut). It changes the Python code in the files of the task and tells you whether a test notices. To use it:

1. Install mutmut 3. It runs the tests with pytest, so it does not work with `manage.py test`.
2. Add `mutants/` to the `.gitignore`.
3. Remove the `#` signs, and put the prefix of your gate `test`, such as `uv run --locked` or `.venv/bin/`, in front of both occurrences of `mutmut`.

The gate does not change tests, migrations, `conftest.py`, or `setup.py`. The names of the modules come from the paths of the files, without a `src/` in front.

## The test database

Tasks run at the same time. If their tests use the same database on a server, they interfere with each other. nook looks for a driver, such as `psycopg`, `asyncpg`, or `mysqlclient`:

| Project | In the `nook.toml` |
|---|---|
| No driver for a server | Nothing. SQLite is in memory or in the worktree. |
| `pytest-postgresql` or `testcontainers` | Nothing, because the tests start a server of their own |
| Django with `pytest-django` and a driver for PostgreSQL, which reads `DATABASE_URL` | `DATABASE_URL` in `[env]` |
| Any other Django with `pytest-django` | `TOX_PARALLEL_ENV` in `[env]` |
| Any other with tests, such as FastAPI, or Django with `manage.py test` | `max_parallel = 1` |

Django reads `DATABASE_URL` if the project has `django-environ` or `dj-database-url`, or if `DATABASE_URL` is in its settings: `settings.py`, `settings/`, or `config/`, at the top or, for the first two, one directory below. `pytest-django` puts `test_` in front of the name in the URL:

```toml
[env]
DATABASE_URL = "postgres:///nook-$NOOK_TASK_ID-$NOOK_PROJECT"
```

This URL replaces the whole database setting, so the tests use your local server and your user. If they need another host or a password, add it to the URL.

In the other Django projects, `pytest-django` adds the value of `TOX_PARALLEL_ENV` to the name of the test database, and deletes the database after the tests. The variable is meant for tox, but works the same way here:

```toml
[env]
TOX_PARALLEL_ENV = "nook-$NOOK_TASK_ID-$NOOK_PROJECT"
```

Django deletes its test database when the tests end. If they are killed, for example because the task is stopped or a gate takes too long, the database stays. The next tests of the same task delete it first, but nothing deletes it after the last ones. nook writes no command for that, because the name depends on your settings. With the `DATABASE_URL` above and PostgreSQL, this command deletes it when the task ends:

```toml
[worktree]
teardown = "dropdb --if-exists \"test_nook-$NOOK_TASK_ID-$NOOK_PROJECT\""
```

In projects that get `max_parallel = 1`, only your own code knows the name of the database, so one task runs at a time. To run several, read the name from a variable in your settings or in `conftest.py`, set that variable in `[env]` to a value with `$NOOK_TASK_ID`, and delete `max_parallel`.

## What the agent can open

The agent runs in [a sandbox](../terminal-ui/agents.md#open-what-your-tools-need). The `nook.toml` opens in it what the gates need:

| If the project has | In the `[[agent]]` |
|---|---|
| Tests, and a driver for a database server | `sandbox_localhost = true` |
| A `uv.lock` | `sandbox_write = ["~/.cache/uv"]`, because `uv run` opens its cache even if everything is installed |

- With `sandbox_localhost`, the agent can reach every database on your machine, including the one for development.
- Tests that start a server themselves, for example with `pytest-postgresql` or `live_server`, need `sandbox_localhost = true` as well. Add it yourself. `testcontainers` needs Docker, which stays closed, so only the gates can run such tests.
- Codex cannot open a database, so a Codex agent cannot run such tests.

## Files that need a person

| Files | Rule |
|---|---|
| `ruff.toml`, `mypy.ini`, `pyrightconfig.json`, `pytest.ini`, `pytest.toml`, the same names with a dot in front, and `tox.ini` | Protected |
| `conftest.py`, and everything in `__snapshots__`, `fixtures`, and `testdata` | Protected, but a task may add new ones |
| `pyproject.toml`, `setup.cfg`, `setup.py`, `manage.py`, the lock files, `uv.toml`, the files of requirements, `migrations`, `alembic/versions`, and the settings of CI | High risk |

The test files are not protected, because nook compares the tests in them. It knows those of pytest, `unittest`, and Django. A task that [weakens a test](../security-model.md#what-nook-protects) needs a person. A task that only adds or renames tests does not. For what this check misses, see weak tests in [the security model](../security-model.md#what-nook-does-not-protect-against). To see every changed test file, add a `[[protect]]` rule for `**/test_*.py` with `added = false`.

The `pyproject.toml` is high risk because it has the dependencies and often the settings of the gates. If your Alembic migrations are in another directory, add it to the rules.

If a repository is of several kinds, such as Python and JavaScript, a rule that they share, such as the one for CI, is written only once.
