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

| | macOS | Linux |
| --- | --- | --- |
| Where | developer machine (Apple silicon) | GitHub Actions `ubuntu-latest` |
| OS | macOS 26.7.4 (Darwin 25.6.0) | LINUX_OS |
| Git | 2.55.0 | LINUX_GIT |
| zsh | `/bin/zsh` 5.9 | LINUX_ZSH |
| bash | `/bin/bash` 3.2.57 | LINUX_BASH |

The macOS runner of GitHub Actions (`macos-latest`) runs the same tests in CI.
Its versions are in the log of the **Platform experiments** step.

## 1. Process groups (#9, #18, #21)

Test: `process_groups.rs`, `term_then_kill_to_the_group_leaves_only_processes_that_left_it`.

A shell script runs in its own process group (`process_group(0)`) and starts
children in seven ways. The test sends `SIGTERM` to the group, waits until only
the child that ignores `SIGTERM` is left, sends `SIGKILL` to the group, and waits
until the group is empty.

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
negative process group ID. After `SIGKILL`, wait (with a deadline) until no
process of the group is left rather than assume it. A process that leaves the
group on purpose is out of scope, as #18 already says. The daemon's shutdown
(#9) stops agents the same way.

## 2. Lock release (#9)

Tests: `lock_release.rs`, `a_lock_is_free_as_soon_as_its_holder_is_killed` and
`a_child_of_the_holder_does_not_keep_the_lock`.

A process takes an exclusive lock with `std::fs::File::try_lock` (`flock(2)` on
both platforms). The test checks that the lock is held, kills the process with
`SIGKILL`, reaps it, and takes the lock with one `try_lock`.

| | macOS | Linux |
| --- | --- | --- |
| First `try_lock` after `SIGKILL` | succeeds (about 1 µs) | LINUX_LOCK |
| Holder started a child in its own process group before it was killed | lock still free; the child keeps running | LINUX_LOCK_CHILD |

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
| Longest path that binds | 103 bytes | LINUX_SOCKET |
| One byte more | `InvalidInput`, "path must be shorter than SUN_LEN", no OS error code | LINUX_SOCKET_ERROR |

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

| Case (test) | macOS zsh 5.9 | macOS bash 3.2 | Linux zsh | Linux bash |
| --- | --- | --- | --- | --- |
| Clean profile: time over 10 runs (`a_clean_profile_loads_without_stdin_or_terminal`) | median 19 ms, max 20 ms | median 19 ms, max 20 ms | LINUX_ZSH_TIME | LINUX_BASH_TIME |
| No terminal: `tty` prints | `not a tty` | `not a tty` | LINUX_ZSH_TTY | LINUX_BASH_TTY |
| Profile prints text (`text_a_profile_prints_comes_before_the_environment`) | text comes before the marker on stdout | same | LINUX_SAME | LINUX_SAME |
| Profile runs `read` on stdin (`a_profile_that_reads_stdin_or_the_terminal_does_not_wait`) | `read` gets EOF (status 1), the profile goes on | same | LINUX_SAME | LINUX_SAME |
| Profile reads `/dev/tty` (same test) | fails at once: "device not configured", the profile goes on | same | LINUX_TTY_READ | LINUX_TTY_READ |
| Profile runs `sleep 600` (`a_profile_that_hangs_needs_a_timeout`) | does not finish; killed after 2 s | same | LINUX_SAME | LINUX_SAME |
| Profile runs `exit 3` (`a_profile_that_exits_with_an_error_prints_no_environment`) | exit status 3, no environment printed | same | LINUX_SAME | LINUX_SAME |
| Profile runs `false` (`a_failing_command_in_a_profile_does_not_stop_it`) | exit status 0, the profile goes on | same | LINUX_SAME | LINUX_SAME |

**Decisions for #17.**

- Load the environment with `$SHELL -l -c "printf 'NOOK_ENV_BEGIN\0'; env -0"`,
  and parse only what follows the marker. Text a profile prints to stdout would
  otherwise be glued to the first variable.
- Run the shell with stdin closed, in a new session (so it has no terminal), as
  the leader of its own process group. A profile that asks for input then does
  not wait.
- Give it a timeout. Loading takes about 20 ms, but a profile that runs a slow or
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

| | macOS (Git 2.55.0) | Linux |
| --- | --- | --- |
| Unserialized, 32 at once, 20 rounds (`unserialized_worktree_operations_fail`) | 17 to 19 of 20 rounds failed (two runs) | LINUX_GIT_FAILED |
| Errors by kind (one run) | add: "failed to read .git/worktrees/X/commondir" ×33; remove: same ×4, "Invalid path '.git/worktrees/X'" ×14 | LINUX_GIT_KINDS |
| Errors that mention a lock file | none | LINUX_GIT_LOCK |
| Rounds that left a stale worktree registered | 13 to 15 of 20 | LINUX_GIT_STALE |
| Rounds failed at 2 / 4 / 8 / 16 / 32 at once (`smallest_parallelism_that_fails`) | 0 / 0 / 2–4 / 11–12 / 16–17 of 20 | LINUX_GIT_SWEEP |
| Serialized, 32 threads, 20 rounds (`serialized_worktree_operations_never_fail`) | 0 errors, only the main worktree left | LINUX_GIT_SERIAL |

The race does not show as a lock-file error. While one `git worktree add`
creates `.git/worktrees/X`, another reads every entry there and fails on the
half-created one ("failed to read ... commondir"). `git worktree remove` fails
the same way, or on an entry another `remove` deleted ("Invalid path"). Fewer
than 8 operations at once did not fail in 20 rounds; 32 failed in most rounds.

**Decisions for #16.**

- The unserialized run fails at least once in 20 rounds of 32 on both platforms,
  and the test asserts that, so the race is reproducible in every CI run. With
  about 85% of rounds failing, the five rounds of #16's stress test all pass
  without the fix with a probability of about 0.15⁵ ≈ 0.008%.
- In #16's **Done when**, "No operation fails" and "`git worktree list` lists
  only the main worktree" detect the race. "No error mentions a Git lock file"
  would not detect it on its own, since no observed error does. #16's
  **Done when** does not need to change, but its stress test must assert that
  every operation succeeds, not only that no lock file is named.
- Serializing the operations with one lock per project removes every error.

## 6. Refs shared with worktrees (#34)

Tests: `worktree_refs.rs`, `update_ref_in_a_worktree_moves_main_in_the_repository`
and `a_commit_on_main_from_a_worktree_moves_main_in_the_repository`.

| From inside a task worktree | macOS | Linux |
| --- | --- | --- |
| `git update-ref refs/heads/main <commit>` | moves `main` in the repository; `for-each-ref` there shows it | LINUX_SAME |
| `git tag agent-tag` | the tag appears in the repository's `for-each-ref` | LINUX_SAME |
| `git checkout main` while the repository has `main` checked out | refused: "'main' is already used by worktree at ..." (exit 128) | LINUX_SAME |
| `git checkout --ignore-other-worktrees main` and `git commit` | moves `main` in the repository | LINUX_SAME |

**Decision for #34.** Branches and tags are shared between a repository and all
its worktrees, so comparing `git for-each-ref refs/heads refs/tags` in the
repository before and after the agent sees every change an agent makes from its
worktree, including a commit on `main`. Git's refusal to check out a branch
used by another worktree is not a protection: `--ignore-other-worktrees` or
`update-ref` gets past it.
