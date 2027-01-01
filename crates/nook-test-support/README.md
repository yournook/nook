# nook-test-support

Helpers that make nook's tests deterministic. The crate is only a dev-dependency (`publish = false`). It does not depend on `nook-core`, so the unit tests of `nook-core` can use it without getting a second copy of `nook-core`'s types.

## Rules for a test

- Never touch the real `~/.nook` or the real home directory. Use a `TempHome`. CI runs the tests with an unwritable `HOME` (`scripts/test-with-unwritable-home.sh`), so a test that breaks this rule fails there.
- No network.
- No real agent. Use a `FakeAgent`, a shell script with known behavior.
- Never rely on another test in the same process, such as through a `static`. The script runs the tests with [nextest](https://nexte.st), which gives each test its own process, while `cargo test` runs all tests of a binary in one process. A test has to pass with both. nextest also runs the tests of several binaries at the same time.
- No fixed sleeps to wait for a state. Use `wait_until`.
- Never let a result depend on how long a fake agent sleeps. To act while an agent or its child is running, make it wait on a `Step::WaitForFile` gate, check that it is waiting, act, then create the file.
- If a test reads a file while the script that writes it is still running, the script must write the file under another name and then rename it. Otherwise the test may find it empty or half written. `FakeAgent`, `FakeCli` and `FakeGitHub` do this for their files. The same applies to a file that a test writes while a script may be reading it. If a script appends lines to a file, the test ignores a last line that has no newline yet.
- Never write a waiting loop or a long `sleep` into a script by hand. See [How a script waits](#how-a-script-waits).
- Run Git through `isolate_git`, `git` or `TestRepo`, never plain `git`, so the developer's Git setup cannot change the result.
- Test at the lowest layer that makes the decision. If a decision depends on what Git found, pass those facts to the function that decides, and let one test show that Git finds them. A test that starts a scheduler and a repository for each case takes much longer and proves nothing more.

## How a script waits

A script that a test runs as an agent, a gate, or `gh` waits with one of these functions of this crate. Each returns a shell command:

| The script | Command |
| --- | --- |
| waits until a file or a directory is there | `wait_until_exists(path)` |
| waits until it is gone | `wait_while_exists(path)` |
| waits until a file is there and not empty | `wait_until_written(path)` |
| waits until a file is not larger than a limit | `wait_while_larger(path, bytes)` |
| waits until its terminal has a size | `wait_for_window_size(rows, columns)` |
| waits until the next second of the clock | `wait_for_a_new_second()` |
| prints a text again and again for a while | `keep_printing(text, times)` |
| runs until it is stopped | `run_until_stopped()` |
| does a few steps before that, such as to lead a new session | `stay_after(steps)` |

In a `FakeAgent`, `Step::WaitForFile` and `Step::RunUntilStopped` do the same.

- **It starts no process while it waits.** Each command is a single `nook-fakes` process, or none if the file is already as it should be. A shell loop with `sleep 0.02` starts up to 50 processes a second, and many tests run at once.
- **It ends when the test is gone.** `cargo mutants` and nextest kill a test that runs too long, and a killed test stops nothing and deletes nothing. So each command watches the process that wrote it, and ends the script with code 1 if that process is gone. Waiting for a file is not enough on its own, because nobody is left to create it. Do not use these commands in a script that has to outlive the process that wrote it. If a test runs its own binary as another process, let the test write the script, and call `end_with_the_parent()` in the other process.
- **`path` is a shell word** including its quotes, such as `'/a/file'` or `"$home/go"`.
- **A trap runs only after the command in the foreground has ended.** If a trap has to run while the script waits, put the command into `wait_with_traps(command)`. If the trap ends the script, it is enough to run `run_until_stopped()` in the background and then `wait`.
- **A loop that works instead of waiting**, such as one that makes commits, has `{test_is_there}` in it, filled in with `test_is_there()`.

`tests/waits.rs` reads the test code of all crates. It fails on Perl, on a shell loop with `sleep`, and on a loop or a `sleep` of 5 seconds or more that keeps running when the test is gone. Its message names the functions above.

## Repositories that tests share

Most tests begin with the same few repositories, and starting git takes much longer than copying files. So git does each step once per test binary, and every other test copies the result. The tests themselves don't notice. The steps are:

- `TestRepo::init` and the repository of `FakeGitHub::new`.
- `TestRepo::set_user`, `TestRepo::git(&["config", "user.…", value])` and `TestRepo::commit` up to the first commit. Tests share a step only if everything in their repositories is the same up to that point: the names, modes and contents of all files, and the message.

A copied commit starts one git process, `git update-index --refresh`. The copied index has the inodes and times of another test's files, and a command that does not refresh it, such as `git apply --index`, would treat the files as changed. Keeping the modification times is not enough, because git compares the inodes too.

If a file in the first commit contains the path of a `TempHome`, such as an agent in `nook.toml`, git makes the commit, because no other test has the same one.

The results are kept in `<test binary>.repositories`, next to the test binary in `target`, because nextest runs every test in its own process. A rebuilt binary starts with none. `NOOK_TEST_REPOSITORIES` names another directory, for a test that has to see git do these steps.

### A home that many tests begin with

If several tests begin with the same work, such as a task that has passed and is in a pull request, do it once and copy the whole home:

```rust
let (home, original) = TempHome::copy_of(&["a task in a pull request", script], || fill(script));
```

`fill` runs once per test binary, and its home is kept next to the shared repositories. Each test gets a copy. In the copy, the path of the home is replaced in every file and every link, and Git has refreshed its view of the files in each repository, worktree, and submodule. No test can change what another one gets. This is worthwhile if the work starts many more processes than the home has repositories, and more than one test begins with it. Follow these rules:

- The first argument names everything that the files depend on: each script, each setting, and each environment variable that ends up in them. Otherwise a test gets the home of another one.
- The path of the home must not be in a commit, because Git compresses its objects. Write `$HOME` or `~` in `nook.toml`, and give submodules a relative address.
- When `fill` returns, nothing may be running in the home or have its database open. A database is copied unchanged, so the caller has to change the paths in it. `original` tells you where the home was, and how long ago.
- After a commit, a fetch, or a push, Git starts a process that packs the repository, and does not wait for it. The settings of `TestRepo::init` and of the repository of `FakeGitHub` turn that off, and the function `git` does so for its command. A clone or a submodule does not have these settings. Set `maintenance.auto`, `gc.auto`, and `receive.autogc` there if an agent, a setup, or nook commits or fetches in it.
- The index of each repository, worktree, and submodule must be up to date when `fill` returns, or `copy_of` fails. Git looks at the files again in every copy, so a test that begins with one could not notice that nook left an index out of date.
- A copy contains only files, and a new `Scheduler` starts from them. A test of what an earlier step left in the daemon's memory therefore cannot begin with a copy.
- A script that waits belongs to the test that wrote it (see [How a script waits](#how-a-script-waits)), so write it again in the copy. `FakeGitHub::at` does that for its programs.

`Fixture::copied` in `nook-core/src/service/scheduler/follow/tests/copied.rs` does this for a project with tasks, except for the names and for other scripts that wait. `Fixture::write_hold` rewrites such a script.

`tests/git_processes.rs` counts the git processes that the tests of `nook-core` and `nook-cli` start, by subcommand and by who started them:

```console
cargo test -p nook-test-support --test git_processes -- --ignored --nocapture
```

## What is here

- `TempHome`: a temporary home with a path of at most 40 bytes under `/tmp`, so a Unix socket inside it fits on macOS. If `NOOK_TEST_TMP` names a directory, the home is created there instead. `scripts/mutants.py` sets it so that it can delete the homes of the tests it killed. `nook_dir()` gives `<home>/.nook`, which is not created; wrap it with `NookDir::new`. `command(program)` builds a command with `HOME`, `XDG_CONFIG_HOME` and Git set for the home and `NOOK_LOG` and `CODEX_HOME` removed, to run the `nook` binary against it. It also sets `NOOK_STOP_WITH_PID` to the pid of the test process. A daemon that the command starts stops when that process is gone, so a killed test leaves no daemon behind. Stop the daemon in the test anyway. The command also gets `NOOK_ROOM_FILE`, so that no test depends on how much disk space and memory the machine has: a daemon finds enough of both until `set_room(free, is_memory_short)` says otherwise. `register_project(name, repo)` adds an entry with the internal name `name` to `projects.toml`, in the format used before projects had a display name, for tests that need to know the project's directories under `.nook`. It replaces the file in one rename, so a daemon may be running or starting at the same time. `copy_of(begins, fill)` gives a copy of a home that is filled only once, see [A home that many tests begin with](#a-home-that-many-tests-begin-with). `start_daemon(nook)` starts `nook daemon run` and keeps its standard error in a file. Call `assert_daemon_runs(&mut child)` while you wait for something of that daemon: if it has exited, the test fails at once and shows what it printed. The home is also a good scratch directory for the rest of the test.
- `isolate_git(&mut Command)` and `git(dir, args)`: Git without the developer's configuration. Inherited `GIT_*` variables are removed, the global and system configuration are ignored, and the author, committer, dates and locale are fixed. nook uses options in `GIT_CONFIG_COUNT` to keep an agent from pushing. The Git that `nook-core` itself runs in its unit tests leaves those options out, so that the tests also pass inside a task of nook.
- `system_path()`: the `PATH` for a test that must not find the programs of the developer, such as `gh`. Use it instead of `/usr/bin:/bin`: on a Mac, `/usr/bin/git` only finds and starts the Git of the developer tools, so each Git command takes three times as long. `system_path()` puts the directory of that same Git first.
- `TestRepo`: a repository on `main` whose commit hashes are the same on every run. It writes files and `nook.toml`, makes commits and creates branches. `set_user()` gives it a user of its own, which it needs if nook commits in it. Without one, Git refuses such a commit on every machine, even where the developer has a name in their settings. `at(dir)` opens the one that is already in a copied home. See [Repositories that tests share](#repositories-that-tests-share).
- `FakeAgent` and `Step`: build a `#!/bin/sh` script from steps (record arguments, working directory and environment; write, edit, delete and commit files; run Git; print to stdout and stderr; sleep; wait for a file; run until it is stopped; start a background process; ignore `SIGTERM`; exit with a code). `write_to(dir)` writes `agent.sh` and a records directory next to it, outside the agent's working directory. `agent.sh` is a link to `launcher.sh`, which runs the steps from `agent.sh.body`, because macOS checks every new executable file when it first runs. An agent that waits for a file or runs until it is stopped ends when the test process is gone. One in a `Step::Sleep` does not, so that step has to take less than 5 seconds. The returned `AgentScript` reads back what the agent recorded.
- `FakeCli`: a script that runs hooks when it starts and before and after each operation, as the agent named by a `Cli` does. The first two below are `claude` and `codex` of `nook-fakes`.
  - `Cli::ClaudeCode` runs the hooks of its last `--settings`, or none of them if `disableAllHooks` is in there. It remembers a conversation by the ID given with `--session-id` and `--resume`: `remembered` returns what it knows, and `will_forget` makes it lose every conversation.
  - `Cli::Codex` runs the hooks of its `-c` and of `config.toml` that the user trusts, and silently skips the others. It works out the hash of a hook by itself, so the tests fail if nook gets one wrong. It chooses the ID of a conversation itself, keeps a record of it in its home, prints the ID with `--json`, and continues with `resume <ID>`. Like the real one, it starts a new conversation for an ID that is not a UUID.
  - `Cli::OpenCode` loads nook's real plugin, and silently skips one that fails. It runs each command in a process group of its own, which ends after the agent. It needs `node` 22 or later in the `PATH` of the tests.

  `configure` writes the settings of the user, `will_call` sets which tools the next run calls, and `results` returns what the agent was told if a hook blocked a call. The only command that is really run is that of a `Bash` that no hook blocks. If a test holds for every agent with hooks, take the `Cli` as a parameter, as `nook-cli/tests/hook.rs` does.
- `fakes()`: the path of the program `nook-fakes`. Apart from the programs of the system, it is all that test scripts run. Its first argument is a command, and each command has a file in `crates/nook-fakes/src` that describes it: the fake agents `claude` and `codex`, `lead`, which is Claude Code as the lead of a project, and the commands behind the functions of [How a script waits](#how-a-script-waits). The crate depends on no crate of nook, because a fake that shared nook's code would share its mistakes too. `build.rs` makes the program once for all tests: Cargo builds that script with the library `nook-fakes`, and the script doubles as the program. So every test built with this crate finds it, whatever its package and target directory are. `scripts/e2e.sh`, which is not built with this crate, uses the program of the package.
- `OTHER_AGENT`: the adapter of a kind of agent that exists only in tests. It adds arguments, a variable and a file, and has its own hook and usage, so a test can show that the core does what an adapter says without knowing the agent. `Kind::new(&OTHER_AGENT)` makes the kind.
- `wait_until_exists(path)` and the other shell commands of [How a script waits](#how-a-script-waits), for other scripts, such as a gate in `nook.toml`.
- `SilentFile`: a file that keeps its readers waiting until it is dropped, like a file on a network disk that does not answer. Put a time limit on whatever the test waits for. After `hold_up(repo)`, Git waits for the file when it looks at the files of `repo`, once there is something at `slow()`. Git is waiting when there is something at `asked()`.
- `starting()`: a lock that the helpers hold while they start a process, as does `nook-core` in its unit tests. A process that starts while nook starts a step inherits the pipe of that step, and then looks like a process that the step left behind.
- `waiter()`: the path of the program in which a step waits until its process group is recorded. `nook` does that itself, but a test of `nook-core` is another program, so pass the path to `Supervisor::with_program`. The unit tests of `nook-core` use it without that. `build.rs` builds it from the same code as `nook`.
- `end_with_the_parent()`: ends a process once its parent is gone, for a test that runs its own binary as another process.
- `assert_malformed_answers_refused(valid, allowed, reads)`, `Allow`, `Change` and `FixedGh`: test that code reading the output of `gh` refuses an answer it cannot read. Pass one complete, valid answer, and an `Allow` with the reason for each path where GitHub may send `null` or leave out a key. The function changes every value of the answer to `null` and to a value of each other JSON type, and also removes it. It fails for a change that `reads` accepts without an `Allow`, and for an `Allow` that `reads` refuses. `FixedGh` is a `gh` that prints what `print` was given, whatever it is asked. The tests are in `crates/nook-core/src/records/pull_request/malformed.rs`.
- `wait_until(timeout, condition)`: polls a condition that returns `Result<T, E>` and returns the first `Ok`. When the time is up, it fails with the last `Err`.
- `live_processes_in_group(pgid)` and `kill_process_group(pgid)`: check that no process is left in a process group, and clean up after a test. Start the process under test with `CommandExt::process_group(0)` so its group is its own pid.
- `Terminal` and `TerminalOptions`: run a program on a pseudo-terminal of a given size, with `TERM=xterm-256color` and without `NO_COLOR` and `COLORTERM` (`TerminalOptions::env` sets variables after that). A thread keeps reading the output into a `vt100` screen, and answers a program's queries as a real terminal does. It reports the background color (`TerminalOptions::background`, or no answer for `None`) and, only together with it, a foreground color of the opposite shade for programs that need both. It also reports the device attributes (`ESC [ c`).
  - `send` types bytes. `screen_text` and `with_screen` read the screen. `output` gives the raw bytes that the program printed.
  - `modes` tells whether the alternate screen, the mouse, bracketed paste and the hidden cursor are on.
  - `wait_for`, `wait_for_text` and `wait_for_exit` wait with `wait_until` and show the screen when they time out.

  What the program prints right before it ends is never lost, however late the thread reads it. The program is killed when the `Terminal` is dropped. It is the leader of its session and of its process group, so `pid` is also its process group. If a program starts a daemon, keep its `Terminal` until the test has stopped the daemon.
- `SettingsRecord`: `wrap(command)` makes a command that runs `command` between two `stty -g`, for a test that runs a program on a `Terminal` and has to know whether it restored the terminal settings. `before`, `after` and `exit_code` read what was saved. `before` and `after` leave out `PENDIN`, a flag that the kernel sets by itself when a program leaves raw mode. `child_processes(pid)` finds the program inside the wrapper, for a test that sends it a signal.
- `assert_golden(path, actual)`: compares text with a file and prints a unified diff on a mismatch. Run the tests with `UPDATE_GOLDEN=1` to rewrite the file.

## Example

This is `tests/example.rs`, which runs with the other tests.

```rust
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, assert_golden, isolate_git, kill_process_group,
    live_processes_in_group, wait_until,
};

const LONG: Duration = Duration::from_secs(30);

#[test]
fn an_agent_commits_and_leaves_a_child_behind() {
    // A short home under /tmp. A real test would pass home.nook_dir() to
    // NookDir::new, or run the nook binary with home.command(...).
    let home = TempHome::new();

    // A repository with a committed nook.toml. Its hashes are the same on
    // every machine.
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write_nook_toml("[[agent]]\nname = \"fake\"\ncommand = \"agent.sh\"\n");
    repo.commit("add nook.toml");

    // An agent that commits a file, starts a background process that waits
    // on a gate the test never opens (so it runs until it is killed), and
    // prints.
    let agent = FakeAgent::new()
        .step(Step::RecordCwd)
        .write("greeting.txt", "hello\n")
        .commit("add greeting")
        .step(Step::Background(vec![Step::WaitForFile(
            home.path().join("gate"),
        )]))
        .step(Step::Stdout("done\n".to_owned()))
        .write_to(&home.path().join("agent"));

    // Run it in its own process group, with Git isolated. Its output goes to a
    // file, because the background process keeps a pipe open.
    let stdout = home.path().join("stdout.txt");
    let mut command = Command::new(agent.path());
    isolate_git(&mut command)
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).unwrap())
        .stderr(Stdio::null())
        .process_group(0);
    let mut leader = command.spawn().unwrap();
    let group = leader.id();
    assert!(leader.wait().unwrap().success());

    assert_eq!(agent.cwd(), repo.path());
    assert_eq!(std::fs::read_to_string(&stdout).unwrap(), "done\n");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "add greeting");

    // The leader has exited, but its background child is still running.
    let child = wait_until(LONG, || {
        agent.children().first().copied().ok_or("no child recorded")
    });
    assert!(live_processes_in_group(group).contains(&child));

    // Kill the group and wait for it to be empty, without a fixed sleep.
    kill_process_group(group);
    wait_until(LONG, || {
        let alive = live_processes_in_group(group);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });

    // The commit hashes are part of the golden file. Rerun with
    // UPDATE_GOLDEN=1 to rewrite it.
    assert_golden(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/example-log.txt"),
        &format!("{}\n", repo.git(&["log", "--format=%H %s"])),
    );
}
```
