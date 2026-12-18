# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Versions stay at `0.x` until 1.0.

## [Unreleased]

### Added

- Control the log level with the `NOOK_LOG` environment variable, and report errors with their cause.
- `nook daemon run` runs the daemon in the foreground. Only one daemon runs per data directory, and `SIGTERM` or `SIGINT` stops it together with the processes it supervises.
- `nook daemon start` makes sure a daemon runs. It starts one in the background when none runs, also over a socket file that a crash or a reboot left behind, and two commands that start at once end up with one daemon. Later commands will start the daemon the same way.
- A daemon of another protocol version, for example after an upgrade, stops when it has no active task, and the command starts a new one. When tasks are active, the command exits with an error that tells the user to run `nook daemon stop` after they finish.
- A daemon that starts after a crash marks the tasks left in Preparing, Running, or Verifying as Error with the reason "daemon stopped unexpectedly", and first stops the processes those tasks left running. Queued tasks stay queued.
- Creating and removing task worktrees and branches takes a lock per project, so these operations run one at a time in a project and in parallel across projects. Commits inside a worktree do not take the lock.
- The daemon loads the environment for agents and checks from the user's login shell (`$SHELL -l`) when it starts, so the result does not depend on the shell that started the daemon. `[env]` in `nook.toml` overrides it, and every process of a task gets `NOOK_TASK_ID`, `NOOK_WORKTREE`, `NOOK_PROJECT`, and `NOOK_BRANCH`. If the login shell fails or takes longer than 5 seconds, the daemon does not start, and the error names the shell, the reason, and its stderr.
- The daemon can run a coding agent in a task's worktree. It starts `agent.command` with `agent.args` directly, without a shell, and replaces `{prompt}` with the task prompt. Exit code 0 moves the task to Verifying. Another exit code, the timeout (`agent.timeout`), or an interruption moves it to Error with the reason. When the agent ends, every process left in its process group is stopped.
- At most `max_parallel` tasks of a project are active at once. The rest wait in Queued and start in the order they were requested when a task ends. The queue survives a restart of the daemon, and a daemon that stops starts no more queued tasks.
- After the agent exits with code 0, Nook commits what it left uncommitted, including untracked files, to the task branch, and records the commit to verify and the changed files with their line counts. Ignored files are not committed, and neither are files from `worktree.copy` and links from `worktree.shared` that the branch does not track. The commit has the author that Git is configured with, runs no hooks, and is not signed. If the commit fails, the task moves to Error with the reason.
- After the commit, Nook runs every `[[gate.check]]` in file order in the worktree with `/bin/sh -c`, with standard input closed. Exit code 0 passes. Another exit code or the check's `timeout` (10 minutes by default) fails, and the remaining checks still run. The task is Passed if every check passed and Failed otherwise, whatever the agent printed. If a check cannot be run, or the daemon stops while one runs, the task is Error. Each result is recorded with the exit code, the duration, the commit, the commit that `nook.toml` was read from, and a hash of the environment. When a check ends, every process left in its process group is stopped.
- The output of setup, the agent, and each check is stored as raw bytes under `~/.nook/projects/<project>/logs/<task-id>/`, with standard output and standard error in separate files: `setup.stdout`, `agent.stderr`, `check-1.stdout`, and so on. Checks are numbered from 1 in file order. Only the owner can read the files. Cleaning a task keeps its logs. If a log file cannot be opened, the task moves to Error.
- If a branch or tag other than the task branch is created, deleted, or moved while the agent runs, the task moves to Error, and the reason names each ref with its old and new commit. This also reports a change that a person makes meanwhile. The branches of other tasks that run or are cleaned in the meantime are not reported.
- `nook init <project-name>` registers the current repository and creates a template `nook.toml` if there is none, to be committed to the base branch. An existing `nook.toml` is never changed. The template runs Claude Code with permission to edit files in the worktree and to run `cargo test` and `cargo clippy`, and checks the result with `cargo test` and `cargo clippy -- -D warnings`.
- `nook run "<prompt>"` creates a task in the project of the current directory, prints its ID, and returns while the daemon runs it. `--branch <name>` names the branch to create. With `--wait`, the command stays until the task ends, prints the result, and exits with 0 if the task passed, 4 if it failed, and 5 if it ended in an error. Ctrl-C then interrupts the task: setup, the agent, or the check that runs is stopped with its process group, and the task moves to Error. A task that is still queued is cancelled instead.
- `nook status` lists the tasks of the current project with their state, branch, and reason. `nook status <task-id>` shows the check results with the exit code or the timeout, the changed files, and the log files of one task. `--json` prints either as JSON, in the shape that [docs/status-json.md](docs/status-json.md) describes.
- `nook task clean <task-id>` removes the worktree of a finished task and prints what it did. The branch is deleted only if it is merged into the base branch. A queued task is cancelled, and an active one is refused.
- `nook daemon stop` stops the daemon and the processes it supervises, and waits until it has stopped. It also stops a daemon of another protocol version, and it starts none if none runs.

### Fixed

- A task no longer stays active when the daemon cannot write to the event store, for example because the disk is full. The daemon tries again every second until the store works, marks the task as Error with the reason, and starts the next queued task. `nook run --wait` keeps waiting meanwhile.

[Unreleased]: https://github.com/yournook/nook/commits/main
