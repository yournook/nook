# nook-test-support

Helpers that make nook's tests deterministic. The crate is used as a dev-dependency only (`publish = false`). It does not depend on `nook-core`, so the unit tests of `nook-core` can use it without getting a second copy of `nook-core`'s types.

## Rules for a Phase 1 test

- Never touch the real `~/.nook` or the real home directory. Use a `TempHome`. CI runs the tests with an unwritable `HOME` (`scripts/test-with-unwritable-home.sh`), so a test that breaks this rule fails there.
- No network.
- No real agent. Use a `FakeAgent`, a shell script with known behavior.
- Never rely on another test in the same process, such as through a `static`. The script runs the tests with [nextest](https://nexte.st), which gives each test a process of its own, and `cargo test` runs those of a binary in one process. A test has to pass with both. nextest also runs the tests of several binaries at the same time.
- No fixed sleeps to wait for a state. Use `wait_until`.
- Never let a result depend on how long a fake agent sleeps. To act while an agent or its child is running, make it wait on a `Step::WaitForFile` gate, check that it is waiting, act, then create the file.
- If a test reads a file while the script that writes it still runs, the script writes it under another name and renames it. Otherwise the test can read it empty or half written. `FakeAgent`, `FakeCli` and `FakeGitHub` do this for their files. The same holds for a file that a test writes while a script may read it. If a script adds lines to a file, the test leaves out a last line that has no newline yet.
- Never write a loop that waits or a long `sleep` into a script by hand. See [How a script waits](#how-a-script-waits).
- Run Git through `isolate_git`, `git` or `TestRepo`, never plain `git`, so the developer's Git setup cannot change the result.
- Test at the lowest layer that makes the decision. If a decision depends on what Git found, give the function that decides these facts, and let one test show that Git finds them. A test that starts a scheduler and a repository for each case takes much longer, and says no more.

## How a script waits

A script that a test runs as an agent, a gate, or `gh` waits with a function of this crate, which gives a shell command:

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

- **It starts no process while it waits.** Each command is one `nook-fakes`, or none if the file is as it should be already. A loop of the shell with `sleep 0.02` starts up to 50 processes a second, and many tests run at once.
- **It ends when the test is gone.** `cargo mutants` and nextest kill a test that runs too long, and a killed test stops nothing and deletes nothing. So each command looks for the process that wrote it, and ends the script with code 1 if that is gone. To wait for a file alone is not enough, because nobody creates it anymore. Do not use these commands in a script that has to outlive the process that wrote it. If a test runs its own binary as another process, let the test write the script, and call `end_with_the_parent()` in the other process.
- **`path` is a word of the shell** with its quotes, such as `'/a/file'` or `"$home/go"`.
- **A trap runs only after the command in the foreground has ended.** If a trap has to run while the script waits, put the command into `wait_with_traps(command)`. If the trap ends the script, `run_until_stopped()` in the background and then `wait` is enough.
- **A loop that works and does not wait**, such as one that makes commits, has `{test_is_there}` in it, filled in with `test_is_there()`.

`tests/waits.rs` reads the test code of all crates. It fails on Perl, on a loop of the shell with `sleep`, on a loop or a `sleep` of 5 seconds or more that goes on when the test is gone, and names the functions above.

## Repositories that tests share

Most tests begin with the same few repositories, and to start git takes much longer than to copy files. So git does a step once for a test binary, and every other test copies what it did. A test notices nothing of this. The steps are:

- `TestRepo::init` and the repository of `FakeGitHub::new`.
- `TestRepo::set_user`, `TestRepo::git(&["config", "user.…", value])` and `TestRepo::commit` up to the first commit. Tests share a step only if everything in their repositories is the same up to there: the names, the modes and the contents of all files, and the message.

A copied commit starts one git, `git update-index --refresh`. The copied index has the inodes and the times of the files of another test, and a command that does not refresh it, such as `git apply --index`, would take the files as changed. The same modification times are not enough, because git compares the inodes too.

A first commit with the path of a `TempHome` in a file, such as an agent in `nook.toml`, is made by git, because no other test has the same one.

What git did is in `<test binary>.repositories`, next to the test binary in `target`, because nextest runs every test in a process of its own. A binary that was built again begins with none. `NOOK_TEST_REPOSITORIES` names another directory, for a test that has to see git do these steps.

### A home that many tests begin with

If several tests begin with the same work, such as a task that has passed and is in a pull request, do it once and copy the whole home:

```rust
let (home, original) = TempHome::copy_of(&["a task in a pull request", script], || fill(script));
```

`fill` runs once for a test binary, and its home is kept next to the shared repositories. Each test gets a copy, in which the path of the home is replaced in every file and every link, and Git has looked at the files of each repository, worktree, and submodule again. No test can change what another one gets. This pays if the work starts many more processes than the home has repositories, and if more than one test begins with it. Follow these rules:

- The first argument names everything that the files depend on: each script, each setting, and each variable of the environment that ends up in them. Otherwise a test gets the home of another one.
- The path of the home must not be in a commit, because Git compresses its objects. Write `$HOME` or `~` in `nook.toml`, and give submodules a relative address.
- Nothing may run in the home or have its database open when `fill` returns. A database is copied as it is, so the caller changes the paths in there. `original` says where the home was, and how long ago.
- Git starts a process that packs a repository after a commit, a fetch, or a push, and does not wait for it. The settings of `TestRepo::init` and of the repository of `FakeGitHub` turn that off, and the function `git` does for its command. A clone or a submodule does not have these settings. Set `maintenance.auto`, `gc.auto`, and `receive.autogc` there if an agent, a setup, or nook commits or fetches in it.
- The index of each repository, worktree, and submodule must be up to date when `fill` returns, or `copy_of` fails. Git looks at the files again in every copy, so no test that begins with one could notice that nook left an index out of date.
- A copy has only files. A new `Scheduler` begins with it, so a test of what an earlier step left in the memory of the daemon cannot begin with a copy.
- A script that waits belongs to the test that wrote it, see [How a script waits](#how-a-script-waits). Write it again in the copy. `FakeGitHub::at` does that for its programs.

`Fixture::copied` in `nook-core/src/service/scheduler/follow/tests/copied.rs` does this for a project with tasks, except for the names and for other scripts that wait. `Fixture::write_hold` writes such a script again.

`tests/git_processes.rs` counts the processes of git that the tests of `nook-core` and `nook-cli` start, by subcommand and by who started them:

```console
cargo test -p nook-test-support --test git_processes -- --ignored --nocapture
```

## What is here

- `TempHome`: a temporary home with a path of at most 40 bytes under `/tmp`, so a Unix socket inside it fits on macOS. If `NOOK_TEST_TMP` names a directory, the home is in there instead. `scripts/mutants.sh` sets it, to delete the homes of the tests that it killed. `nook_dir()` gives `<home>/.nook`, which is not created; wrap it with `NookDir::new`. `command(program)` builds a command with `HOME`, `XDG_CONFIG_HOME` and Git set for the home and `NOOK_LOG` and `CODEX_HOME` removed, to run the `nook` binary against it. It also sets `NOOK_STOP_WITH_PID` to the pid of the test process. A daemon that the command starts stops when that process is gone, so a test that is killed leaves no daemon behind. Stop the daemon in the test all the same. And it sets `NOOK_ROOM_FILE`, so that no test depends on how much space and memory the machine has: a daemon finds enough of both until `set_room(free, is_memory_short)` says something else. `register_project(name, repo)` adds an entry with the internal name `name` to `projects.toml`, in the format from before projects had a display name, for tests that need to know the project's directories under `.nook`. It replaces the file in one rename, so a daemon may run or start meanwhile. `copy_of(begins, fill)` gives a copy of a home that is filled only once, see [A home that many tests begin with](#a-home-that-many-tests-begin-with). `start_daemon(nook)` starts `nook daemon run` and keeps its standard error in a file. Call `assert_daemon_runs(&mut child)` while you wait for something of that daemon: if it has exited, the test fails at once and shows what it printed. The home is also a good scratch directory for the rest of the test.
- `isolate_git(&mut Command)` and `git(dir, args)`: Git without the developer's configuration. Inherited `GIT_*` variables are removed, the global and system configuration are ignored, and the author, committer, dates and locale are fixed. The Git that `nook-core` itself runs in its unit tests leaves out the options in `GIT_CONFIG_COUNT`, with which nook keeps an agent from pushing, so that the tests pass in a task of nook too.
- `system_path()`: the `PATH` for a test that must not find the programs of the developer, such as `gh`. Use it and not `/usr/bin:/bin`: on a Mac, `/usr/bin/git` only looks for the Git of the developer tools and starts that, so each Git takes three times as long. `system_path()` has the directory of that same Git first.
- `TestRepo`: a repository on `main` whose commit hashes are the same on every run. It writes files, `nook.toml`, commits and creates branches. `set_user()` gives it a user of its own, which it needs if nook commits in it. Without it Git refuses such a commit on every machine, also where the developer has a name in their settings. `at(dir)` is the one that is in a copied home already. See [Repositories that tests share](#repositories-that-tests-share).
- `FakeAgent` and `Step`: build a `#!/bin/sh` script from steps (record arguments, working directory and environment; write, edit, delete and commit files; run Git; print to stdout and stderr; sleep; wait for a file; run until it is stopped; start a background process; ignore `SIGTERM`; exit with a code). `write_to(dir)` writes `agent.sh` and a records directory next to it, outside the agent's working directory. `agent.sh` is a link to `launcher.sh`, which runs the steps from `agent.sh.body`, because macOS checks every new executable file when it first runs. An agent that waits for a file or runs until it is stopped ends when the test process is gone, but one in a `Step::Sleep` does not, so that takes less than 5 seconds. The returned `AgentScript` reads back what the agent recorded.
- `FakeCli`: a script that runs hooks when it starts and before and after each operation, as the agent does that a `Cli` names. `Cli::ClaudeCode` runs those of its last `--settings`, and none of them with `disableAllHooks` in there. It remembers a conversation by its ID, as `--session-id` and `--resume` name it: `remembered` says what it knows, and `will_forget` makes it lose every conversation. `Cli::Codex` runs those of its `-c` and of `config.toml` that the user trusts, and skips the others without a word. It works out the hash of a hook by itself, so a wrong one of nook fails the tests. It chooses the ID of a conversation itself, keeps a record of it in its home, prints the ID with `--json`, and goes on with `resume <ID>`. As the real one does, it starts a new conversation for an ID that is no UUID. `Cli::OpenCode` loads the real plugin of nook, and skips one that fails without a word. It runs each command in a process group of its own, which ends after the agent. `configure` writes the settings of the user, `will_call` says which tools the next run calls, and `results` what the agent was told if a hook blocked a call. Only the command of a `Bash` that no hook blocks is really run. The first two are `claude` and `codex` of `nook-fakes`. `Cli::OpenCode` needs `node` 22 or later in the `PATH` of the tests. If a test holds for every agent with hooks, take the `Cli` as a parameter, as `nook-cli/tests/hook.rs` does.
- `fakes()`: the path of the program `nook-fakes`, which is all that the scripts of tests run besides the programs of the system. Its first argument is a command, and each has a file in `crates/nook-fakes/src` that says more: the fake agents `claude` and `codex`, `lead`, which is Claude Code as the lead of a project, and what the functions of [How a script waits](#how-a-script-waits) use. The crate depends on no crate of nook, because a fake with the code of nook would make its mistakes too. `build.rs` makes the program once for all tests: Cargo builds that script with the library `nook-fakes`, and the script is the program too. So every test finds it that is built with this crate, whatever its package and the target directory are. `scripts/e2e.sh`, which is not built with it, has the program of the package.
- `OTHER_AGENT`: the adapter of a kind of agent that exists only in tests. It adds arguments, a variable and a file, and has a hook and a usage of its own, so a test can show that the core does what an adapter says without knowing the agent. `Kind::new(&OTHER_AGENT)` makes the kind.
- `wait_until_exists(path)` and the other shell commands of [How a script waits](#how-a-script-waits), for other scripts, such as a gate in `nook.toml`.
- `SilentFile`: a file that keeps whoever reads it waiting until it is dropped, as one on a network disk that does not answer. Give what the test waits for a time limit. `hold_up(repo)` lets Git wait for it when it looks at the files of `repo`, once there is something at `slow()`, and Git waits when there is something at `asked()`.
- `starting()`: a lock that the helpers hold while they start a process, and `nook-core` in its unit tests too. A process that starts while nook starts a step inherits the pipe of that step, and the step then seems to have left it.
- `waiter()`: the path of the program in which a step waits until its process group is recorded. `nook` does that itself, but a test of `nook-core` is another program, so give the path to `Supervisor::with_program`. The unit tests of `nook-core` use it without that. `build.rs` builds it from the same code as `nook`.
- `end_with_the_parent()`: ends a process once its parent is gone, for a test that runs its own binary as another process.
- `assert_malformed_answers_refused(valid, allowed, reads)`, `Allow`, `Change` and `FixedGh`: test that a reader of what `gh` prints refuses an answer that it cannot read. Give one complete, valid answer, and an `Allow` for each path where GitHub may send `null` or leave a key out, with the reason. The function changes every value of the answer to `null`, to a value of each other JSON type, and away, and fails for a change that `reads` accepts without an `Allow`, and for an `Allow` that `reads` refuses. `FixedGh` is a `gh` that prints what `print` was given, whatever it is asked. The tests are in `crates/nook-core/src/records/pull_request/malformed.rs`.
- `wait_until(timeout, condition)`: polls a condition that returns `Result<T, E>` and returns the first `Ok`. When the time is up it fails with the last `Err`.
- `live_processes_in_group(pgid)` and `kill_process_group(pgid)`: check that no process is left in a process group, and clean up after a test. Start the process under test with `CommandExt::process_group(0)` so its group is its own pid.
- `Terminal` and `TerminalOptions`: run a program on a pseudo-terminal of a given size, with `TERM=xterm-256color` and without `NO_COLOR` and `COLORTERM` (`TerminalOptions::env` sets variables after that). A thread always reads the output into a `vt100` screen, and answers what a program asks a terminal as a real one does: the background color (`TerminalOptions::background`, or no answer for `None`) and, with it, a foreground color of the opposite shade, as a program that asks for both needs and the device attributes (`ESC [ c`). `send` types bytes, `screen_text` and `with_screen` read the screen, `output` gives the raw bytes that the program printed, `modes` tells whether the alternate screen, the mouse, bracketed paste and the hidden cursor are on, `wait_for`, `wait_for_text` and `wait_for_exit` wait with `wait_until` and show the screen when they time out. What the program prints right before its end is never lost, however late the thread reads it. The program is killed when the `Terminal` is dropped. It is the leader of its session and of its process group, so `pid` is also its process group. Keep the `Terminal` of a program that starts a daemon until the test has stopped the daemon.
- `SettingsRecord`: `wrap(command)` makes a command that runs `command` between two `stty -g`, for a test that runs a program on a `Terminal` and has to know whether it put the terminal settings back. `before`, `after` and `exit_code` read what was saved. `before` and `after` leave out `PENDIN`, a flag that the kernel sets by itself when a program leaves raw mode. `child_processes(pid)` finds the program inside the wrapper, for a test that sends it a signal.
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
