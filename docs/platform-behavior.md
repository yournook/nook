# Platform and Git behavior Phase 1 relies on

Several Phase 1 issues rely on how macOS, Linux, and Git behave. This document
records the experiments that check those assumptions (#40), what they found on
each platform, and the decision each result leads to.

Each experiment is a test in `crates/nook-platform-experiments/tests/`. CI runs
all of them, the slow ones included, on macOS and Linux in the
**Platform experiments** step, which prints each finding as a line that starts
with the experiment's name in brackets. To run them locally:

```sh
cargo test -p nook-platform-experiments --locked -- --include-ignored --nocapture --test-threads=1
```

## Versions

The results below come from three runs of every experiment: on a developer
machine, and in CI (#41) on GitHub Actions' `macos-latest` and `ubuntu-latest`.

| | macOS (developer machine) | macOS (CI, `macos-latest`) | Linux (CI, `ubuntu-latest`) |
| --- | --- | --- | --- |
| OS | macOS 26.7.4 (Darwin 25.6.0), Apple silicon | macOS 26.7.3 (Darwin 25.6.0), Apple silicon | Ubuntu 26.04.1 LTS (Linux 7.0.0-1020-azure), x86_64 |
| Git | 2.55.0 | 2.56.1 | 2.56.1 |
| zsh | `/bin/zsh` 5.9 | `/bin/zsh` 5.9 | `/bin/zsh` 5.9 (installed by CI) |
| bash | `/bin/bash` 3.2.57 | `/bin/bash` 3.2.57 | `/bin/bash` 5.3.9 |

Where the two macOS runs agree, the tables show one macOS column.

## 1. Process groups (#9, #18, #21)

Test: `process_groups.rs`, `term_then_kill_to_the_group_leaves_only_processes_that_left_it`.

A shell script runs in its own process group (`process_group(0)`) and starts
children in seven ways. The test sends `SIGTERM` to the group, waits until only
the child that ignores `SIGTERM` is left, sends `SIGKILL` to the group, and waits
until the group is empty.

Both macOS runs and the Linux run gave the same result.

| How the child is started | macOS | Linux |
| --- | --- | --- |
| `sleep &` (child) | killed | killed |
| `sh -c 'sleep & wait' &` (grandchild) | killed | killed |
| `trap "" TERM` (ignores `SIGTERM`) | survives `SIGTERM`, killed by `SIGKILL` | survives `SIGTERM`, killed by `SIGKILL` |
| `( sleep & ) &` (double fork) | killed | killed |
| `nohup sleep &` | killed | killed |
| `setsid` (new session) | **escapes** | **escapes** |
| `setpgid(0, 0)` (new group) | **escapes** | **escapes** |

On both platforms, a double fork and `nohup` stay in the group, because neither
changes the process group. Only a process that calls `setsid` or `setpgid` leaves
the group, and then nothing sent to the group reaches it.

**Decision.** Run each agent (#18) and each check (#21) as the leader of its own
process group, and stop it by sending `SIGTERM` and then `SIGKILL` to the
negative process group ID. Send `SIGKILL` again, with a deadline, until no
process of the group is left. On macOS, one `SIGKILL` to a group can miss a
process that is being forked at that moment. A process that leaves the group on
purpose is out of scope, as #18 already says. The daemon's shutdown
(#9) stops agents the same way.

## 2. Lock release (#9)

Tests: `lock_release.rs`, `a_lock_is_free_as_soon_as_its_holder_is_killed` and
`a_child_of_the_holder_does_not_keep_the_lock`.

A process takes an exclusive lock with `std::fs::File::try_lock` (`flock(2)` on
both platforms). The test checks that the lock is held, kills the process with
`SIGKILL`, reaps it, and takes the lock with one `try_lock`.

| | macOS | Linux |
| --- | --- | --- |
| First `try_lock` after `SIGKILL` | succeeds (1 to 2 µs) | succeeds (about 2 µs) |
| Holder started a child in its own process group before it was killed | lock still free; the child keeps running | same |

The lock is released when the last file descriptor of the lock file closes. A
child started with `std::process::Command` does not inherit the descriptor,
because Rust opens files with `O_CLOEXEC`, so an agent that outlives the daemon
does not keep the daemon's lock.

**Decision.** #9 takes its single-instance lock with `File::try_lock` from the
standard library, with no extra crate and no `unsafe`. A crashed daemon never
leaves a stale lock, so no cleanup is needed. The daemon must not hand the lock
file's descriptor to a child in any other way (for example with `dup2`).

## 3. Socket path length (#10)

Test: `socket_path.rs`, `the_longest_socket_path_is_one_byte_less_than_sun_path`.

| | macOS | Linux |
| --- | --- | --- |
| Longest path that binds | 103 bytes | 107 bytes |
| One byte more | `InvalidInput`, "path must be shorter than SUN_LEN", no OS error code | same |

The limit is `sizeof(sockaddr_un.sun_path)` minus the terminating NUL: 104 − 1 on
macOS, 108 − 1 on Linux. Rust's `UnixListener::bind` rejects a longer path
before it calls the OS, so the error has no `errno` and its message does not
name the path or the limit.

**Decision.** #10 checks the length of the socket path before binding, and
reports an error that names the path, its length, and the limit (103 bytes on
macOS, 107 on Linux), instead of passing on the standard library's message.
`~/.nook/daemon.sock` adds 17 bytes to `HOME`, so `HOME` can be up to 86 bytes
on macOS. The 40-byte temporary home of #39 fits.

## 4. Login shell environment (#17)

Tests: `login_shell.rs`. Each run uses a temporary `HOME` with a test-written
`.zprofile` and `.bash_profile`, a cleared environment, stdin from `/dev/null`,
and a new session made with Perl's `POSIX::setsid`, so the shell has no
controlling terminal. The command is `printf 'NOOK_ENV_BEGIN\0'; env -0`.

zsh and bash behaved the same in every case on both platforms, except for the
time they took and the wording of one error.

| Case (test) | macOS (zsh 5.9, bash 3.2) | Linux (zsh 5.9, bash 5.3) |
| --- | --- | --- |
| Clean profile: time over 10 runs (`a_clean_profile_loads_without_stdin_or_terminal`) | median 16 to 21 ms, max 23 ms on the developer machine; median 25 to 39 ms, max 47 ms in CI | zsh median 16 ms; bash median 26 ms; max 26 ms in both CI runs |
| No terminal: `tty` prints | `not a tty` | `not a tty` |
| Profile prints text (`text_a_profile_prints_comes_before_the_environment`) | the text comes before the marker on stdout | same |
| Profile runs `read` on stdin (`a_profile_that_reads_stdin_or_the_terminal_does_not_wait`) | `read` gets EOF (status 1), the profile goes on | same |
| Profile reads `/dev/tty` (same test) | fails at once with "Device not configured" (`ENXIO`), the profile goes on | fails at once with "No such device or address" (`ENXIO`), the profile goes on |
| Profile runs `sleep 600` (`a_profile_that_hangs_needs_a_timeout`) | does not finish; killed after 2 s | same |
| Profile runs `exit 3` (`a_profile_that_exits_with_an_error_prints_no_environment`) | exit status 3, no environment printed | same |
| Profile runs `false` (`a_failing_command_in_a_profile_does_not_stop_it`) | exit status 0, the profile goes on | same |

**Decisions for #17.**

- Load the environment with `$SHELL -l -c "printf 'NOOK_ENV_BEGIN\0'; env -0"`,
  and parse only what follows the marker. Text a profile prints to stdout would
  otherwise be glued to the first variable.
- Run the shell with stdin closed, as the leader of its own process group. The
  daemon that a command starts has a session of its own, so it and its login
  shell have no terminal, and a profile that asks for input does not wait.
  `nook daemon run` keeps the terminal it was started from. A profile that reads
  from that terminal waits there until the timeout.
- Give it a timeout. Loading took 10 to 47 ms in every run, but a profile that runs a slow or
  hanging command never finishes on its own. On timeout, kill the process group.
- The open decision of #17 (what to do when the login shell fails or does not
  finish in time): **refuse to start the daemon**, with an error that names the
  shell, its exit status or the timeout, and its stderr. Falling back to the
  daemon's own environment would make verdicts depend on the shell that started
  the daemon, which is what #17 exists to prevent. Both failures came from the
  profile in every run, so the user can fix them; they are not transient.

## 5. Git concurrency (#16)

Tests: `git_concurrency.rs`. Each round uses a new repository, runs
`git worktree add -b task-N` from N threads that start together, then runs
`git worktree remove --force` on the worktrees that were added, again at once.
`unserialized_worktree_operations_fail` runs 100 rounds of 32 and asserts that
at least one fails. `smallest_parallelism_that_fails` runs 20 rounds at each of
2, 4, 8, 16, 32, and 64. `serialized_worktree_operations_never_fail` runs 20
rounds of 32 threads that take one lock around each operation.

Rounds of 32 unserialized operations that failed, in every run so far (the
first runs had 20 rounds, the last 100):

| Where | Git | Runs |
| --- | --- | --- |
| macOS, developer machine | 2.55.0 | 19, 17, 19 of 20; 85 of 100 |
| macOS, CI | 2.56.1 | 18, 18, 20 of 20; 90 of 100 |
| Linux, CI | 2.56.1 | 10, 14, 4, 7 of 20; 62 of 100 |

In the 100-round runs:

| | macOS, developer machine | macOS, CI | Linux, CI |
| --- | --- | --- | --- |
| `worktree add` errors | "failed to read .git/worktrees/X/commondir" ×213 | same ×60 | same ×30 |
| `worktree remove` errors | same ×8; "Invalid path '.git/worktrees/X'" ×76 | ×14; ×165 | ×19; ×64 |
| Errors that mention a lock file | none | none | none |
| Rounds that left a stale worktree registered | 55 of 100 | 88 of 100 | 56 of 100 |

Rounds that failed out of 20, by the number of operations at once:

| At once | 2 | 4 | 8 | 16 | 32 | 64 |
| --- | --- | --- | --- | --- | --- | --- |
| macOS, developer machine | 0 | 1 | 6 | 14 | 18 | 20 |
| macOS, CI | 1 | 1 | 5 | 11 | 20 | 20 |
| Linux, CI | 0 | 0 | 1 | 4 | 7 | 15 |

Serialized, no round failed on any platform, and only the main worktree was
left.

The race does not show as a lock-file error. While one `git worktree add`
creates `.git/worktrees/X`, another reads every entry there and fails on the
half-created one ("failed to read ... commondir"). `git worktree remove` fails
the same way, or on an entry another `remove` deleted ("Invalid path"). Even two
operations at once can fail, but rarely. The rate grows with the number of
operations, and varies a lot between Linux runs of the same code: from 20% to
70% of rounds at 32.

**Decisions for #16.**

- At the lowest rate seen (4 of 20 rounds, on Linux), 100 rounds of 32 all
  pass without serialization with a probability of about 0.8¹⁰⁰ ≈ 2 × 10⁻¹⁰.
  So the unserialized run fails in every CI run, and the test asserts it.
- **Five rounds do not prove serialization.** At that rate, five rounds of 32
  all pass without it with a probability of about 0.8⁵ ≈ 33%. So #16 proves it
  with a test that holds one operation open and shows that a second one waits,
  which depends on no rate. Its stress test of five rounds is an extra check.
  100 rounds would have been enough evidence on their own, but the three Git
  tests here together (100 + 120 + 20 rounds) took 25 s on Linux and 158 s on
  macOS in CI.
- In #16's **Done when**, "No operation fails" and "`git worktree list` lists
  only the main worktree" detect the race. "No error mentions a Git lock file"
  would not detect it on its own, since no observed error does. The stress
  test must assert that every operation succeeds, not only that no lock file is
  named.
- Serializing the operations with one lock per project removes every error.

## 6. Refs shared with worktrees (#34)

Tests: `worktree_refs.rs`, `update_ref_in_a_worktree_moves_main_in_the_repository`
and `a_commit_on_main_from_a_worktree_moves_main_in_the_repository`.

| From inside a task worktree | macOS | Linux |
| --- | --- | --- |
| `git update-ref refs/heads/main <commit>` | moves `main` in the repository; `for-each-ref` there shows it | same |
| `git tag agent-tag` | the tag appears in the repository's `for-each-ref` | same |
| `git checkout main` while the repository has `main` checked out | refused: "'main' is already used by worktree at ..." (exit 128) | same |
| `git checkout --ignore-other-worktrees main` and `git commit` | moves `main` in the repository | same |

**Decision for #34.** Branches and tags are shared between a repository and all
its worktrees, so comparing `git for-each-ref refs/heads refs/tags` in the
repository before and after the agent sees every change an agent makes from its
worktree, including a commit on `main`. Git's refusal to check out a branch
used by another worktree is not a protection: `--ignore-other-worktrees` or
`update-ref` gets past it.
