# Platform and Git behavior Nook relies on

Nook relies on how macOS, Linux, and Git behave. This document records the
experiments that check those assumptions, what they found on each platform, and
the decision each result leads to. Sections 1 to 6 are for Phase 1 (#40), and
sections 7 to 12 are for the interactive sessions of Phase 2 (#86). Sections 13 and
15 are about terminals and section 14 about pipes. These were measured by hand.
Section 16 is about what a step leaves running, and the tests of `nook` check it.

Each experiment is a test in `crates/nook-platform-experiments/tests/`. The
**Platform experiments** workflow runs all of them, the slow ones included, on
macOS and Linux. It runs when the experiments or `Cargo.lock` change, and once a
week. It prints each finding as a line that starts with the experiment's name in
brackets. To run them locally:

```sh
cargo test -p nook-platform-experiments --locked -- --include-ignored --nocapture --test-threads=1
```

## Versions

The results of sections 1 to 6 come from three runs of every experiment: on a developer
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

## 7. A process on a new pseudo-terminal (#87)

Tests: `terminal_spawn.rs`. The experiments of sections 7 to 11 ran on macOS
26.7.4 (developer machine) and 26.7.3 (CI), on Ubuntu 26.04.1 with Linux
7.0.0-1024-azure (CI), and in a Debian 13 container (Linux 7.0.14, aarch64).

The process is started with the crate `pty-process` 0.5 and its feature
`async`, which wraps Tokio's `Command`. The crate contains the `unsafe` code
that this needs. The experiments use it under the workspace's
`unsafe_code = "forbid"`.

| | macOS | Linux |
| --- | --- | --- |
| Standard input, output, and error | the terminal | same |
| `/dev/tty` | the same terminal | same |
| Session and process group | the process leads both, so both IDs are its process ID | same |
| Byte `0x03` (Ctrl-C) written by the daemon | arrives as `SIGINT` | same |
| The process exits with unread output | **the exit waits until the output is read, or the output is lost after less than a second** (see below) | exits, and the output can still be read |
| End of the output | a read returns 0 bytes | a read fails with `EIO` |
| The process exits and leaves a job in the background | the output ends | **the output does not end while the job runs** |

Which of the two happens on macOS depends on the program (#386). With a reader that
began 0.7 s after the start or later, all output of `echo` and `perl` was lost, and
the reader got the end of the file. With one that began after 0.3 s, nothing was
lost. The exit of `sh` waited for 4 s, the longest delay that was tried, and lost
nothing. If another process has the program's end of the terminal open, `echo` and
`perl` wait too and lose nothing. The `Terminal` of `nook-test-support` therefore
keeps that end open.

The daemon lost the last output of an interactive agent in the same way (#392). It was
stopped with `SIGSTOP` while an agent in Perl printed and exited, and went on after
0.6 s. The output was missing from `agent.stdout`. If `sh` had run on the terminal
before, as a child of the agent or as the program that the agent replaced, the exit of
the agent waited for more than 3 s and nothing was lost.

**Decisions for #87.**

- Use `pty-process`. Its `Command` is made from a Tokio `Command`, so the
  environment and the working directory are set as for any other agent.
- Do not call `process_group(0)` for an interactive agent. The new session is a
  new process group already, and with both, the start fails with `EPERM` on
  both platforms. The recorded process group ID is also the session ID.
- Read the output until the process has exited, also while the agent is being
  stopped. Without a reader, an agent on macOS never finishes its exit.
- Keep the agent's end of the terminal open in the daemon until the output is read, so
  that an agent on macOS always waits for the reader (#392). Close the daemon's end
  first, because closing the agent's end can wait for unread output too.
- Take the end of the session from the exit of the process, not from the end of
  the output. After the exit, read what is left without waiting for more.
- Open the terminal and start the process under the lock that every start of a
  process takes (section 14). `pty-process` marks its end of the terminal as
  close-on-exec only after it has opened it (from its source, not measured). A
  process started in between would inherit that end and keep the terminal open
  after the daemon is gone.

## 8. What is left after the agent is stopped (#87)

Test: `terminal_leftovers.rs`. The agent starts a child and a shell with job
control. The test sends `SIGTERM` and then `SIGKILL` to the agent's group, and
then closes the terminal.

Both platforms gave the same result.

| Process | In the agent's group | In its session | After the group is stopped | After the terminal closes |
| --- | --- | --- | --- | --- |
| Child | yes | yes | gone | gone |
| Job in the foreground | no | yes | gone | gone |
| Stopped job | no | yes | gone | gone |
| Job in the background | no | yes | **left** | **left** |
| Job that ignores `SIGHUP` | no | yes | **left** | **left** |
| Process that called `setsid` | no | no | **left** | **left** |

The kernel hangs up the foreground job and the stopped job when the leader of
the session dies. Nothing signals a job that runs in the background. `getsid`
still returns the ID of the dead leader for such jobs, so they can be found. The
`sess` column of `ps` does not show the session ID on macOS.

**Decision for #87.** Stop an interactive agent in two steps. First stop its
process group as in section 1. Then list the processes whose `getsid` is the ID
of the agent, and send `SIGKILL` to the group of each until none is left.
Closing the terminal does not replace the second step. A process that called `setsid` stays out of
scope, as in section 1. Claude Code runs its commands that way (section 12).

Use `nix::unistd::getsid` for the list, and not `rustix::process::getsid`. On
Linux, the session ID of a kernel thread is 0. `rustix` 1.1.6 does not expect
that: it panics in a debug build, as the first CI run of this test did, and is
undefined behavior in a release build (from its source). `nix` returns the 0.

## 9. The daemon dies (#87)

Tests: `terminal_hangup.rs`. A process that owns the terminal, as the daemon
does, is killed with `SIGKILL`.

| | macOS | Linux |
| --- | --- | --- |
| The agent | gets `SIGHUP` | same |
| Its read from the terminal | 0 bytes (end of file) | `EIO` |
| Its write to the terminal | `EIO` | same |
| An agent that handles `SIGHUP` | keeps running | same |
| A job in the foreground, when the agent dies | gets `SIGHUP` | same |
| A job in the background | gets no signal and keeps running | same |

**Decision for #87.** A crash of the daemon ends most agents, but not all
processes. The next daemon stops what is left in the same two steps as in
section 8. The process group ID that Nook records today is enough for both.

## 10. The size of the terminal (#87)

Test: `terminal_resize.rs`. Both platforms gave the same result.

- A size that is set before the process starts is there from the start.
- A new size sends `SIGWINCH` to the foreground process group, which then reads
  the new size. A job in the background gets no signal.
- Setting the size that the terminal already has sends no signal.

**Decision for #87.** Set the size before the agent starts, and pass each change
on. A client that attaches with the same size cannot make the agent draw its
screen again this way, so the screen has to come from the recording (section 11).

## 11. Restoring the screen for a later client (#87, #88)

Tests: `terminal_screen.rs`, with the crate `vt100` 0.18, which has no `unsafe`
code of its own. It interprets output in the program, so both platforms gave the
same result.

| What the later client gets | Same screen |
| --- | --- |
| The whole recording, with each change of the size at its place | yes, also byte by byte |
| The whole recording at its last size | **no** |
| A snapshot (`Screen::state_formatted`), then new output | **not always** |

A snapshot restores the text, the colors, wide characters, the cursor, and the
mouse and paste modes. Output that follows goes wrong when the snapshot was
taken on the alternate screen, with a scroll region, with a saved cursor, or in
the middle of a character or an escape sequence.

Replaying 10 MB of synthetic output took 89 to 113 ms in five runs of a release
build on the developer machine. The recording of a Claude Code session that only
started and ended had 3 KB.

`avt` 0.21 was compared by hand. Its snapshot restores all of these, but it
takes text instead of bytes and does not keep the mouse modes, which #88 needs.

**Decisions for #87 and #88.**

- Record every change of the size together with its position in the output. The
  log of the output alone is not enough.
- A client that attaches gets the recording from its start, with the sizes, and
  then the new output. It feeds both to a `vt100` parser and draws the screen of
  the parser.
- Do not write the recording to the user's terminal. It contains questions to
  the terminal (section 12), which the terminal would answer again.
- The recording has to be whole. A task log is cut at 64 MiB and loses what comes
  after that, so a session cannot use one as its recording. It needs a recording
  of its own, or a snapshot at the point of the cut.

## 12. Claude Code in a terminal (#87, #88)

This section needs a Claude Code account, so it is a script that does not run in
CI:

```sh
cargo run -p nook-platform-experiments --example claude_code
```

The results come from Claude Code 2.1.353 on macOS 26.7.4, with the settings of
the project only. It was not run on Linux.

**Skills.** A message that begins with `/` and the name of a skill runs the skill
in each of the four ways that were tried: typed and then Enter, with Enter in the
same write, pasted (bracketed paste) and then Enter, and as the prompt argument
of `claude`. The skill had `disable-model-invocation: true`, so only the message
can have started it. The prompt has to come before `--allowedTools`, which takes
every value after it.

**Exit codes.**

| How the session ends | Exit code |
| --- | --- |
| `/exit` | 0 |
| Ctrl-C twice, or Ctrl-D twice | 0 |
| Ctrl-C once while a command runs | does not end; the command stops |
| The user does not trust the folder | 1 |
| The terminal closes, at the prompt | 129 in 17 of 17 runs |
| The terminal closes while a command runs | 129 in 13 of 14 runs, **0 in 1** |
| `SIGTERM` | 143, as an exit code and not as a signal |

**Commands.** Claude Code runs each command in a session of its own, so neither
the group nor the session of the agent contains it. Claude Code stopped the
command when it got `SIGTERM` and when the terminal closed. After `SIGKILL` to
Claude Code, the command was left.

**Trust.** Claude Code asks whether to trust a new folder, and the answer that is
selected first is "No, exit". It did not ask in a subfolder of a trusted
repository, or in a worktree of one that is outside of its folder.

**Terminal.** Claude Code asks for the device attributes, the version of the
terminal, and the keyboard protocol. It works without an answer. With the settings of
the project only, it did not use the alternate screen or the mouse. With the
settings of the developer, it used both.

**Decisions for #87.**

- Exit code 0 continues with Verifying, as #87 says. All three ways in which a
  user leaves Claude Code give 0, so Nook cannot tell "finished" from "left".
- When Nook itself ends the session, the reason of Nook decides, and the exit
  code is ignored. It can be 0.
- Send `SIGTERM` and wait before `SIGKILL`, so that Claude Code can stop its
  commands. After `SIGKILL`, a command can be left that Nook cannot find by group
  or session.
- Nothing is needed for trust if the user has trusted the repository. If not, the
  question appears in the session, and a refusal ends the task as Error.

## 13. Notifications through the terminal (#143)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, because
it needs the real terminals. A script sent one sequence after the other and logged
what the terminal reported. The log of the macOS Notification Center showed which of
them became a notification, and of which app. For tmux and herdr, the script ran in
them on a pseudo-terminal, and the bytes that they sent to the terminal around them
were compared.

| | Ghostty 1.4.0 | Orca 1.4.314 | tmux 3.8a | herdr 0.9.1 |
| --- | --- | --- | --- | --- |
| `BEL` | no notification; by default a mark in the title and the Dock | a notification of Orca, "Bell in" and the workspace | passed on | passed on |
| `OSC 9`, ended by `ST` or `BEL` | notification | nothing | dropped | dropped |
| `OSC 777` | notification | nothing | dropped | dropped |
| `OSC 99` | nothing | nothing | dropped | dropped |
| An `OSC` in the passthrough of tmux (`ESC P tmux; ... ESC \`) | not tried | not tried | dropped by default, passed on with `allow-passthrough on` | not tried |

- In tmux with `allow-passthrough on` inside Ghostty, the wrapped `OSC 9` and
  `OSC 777` became notifications.
- herdr dropped the sequences with each of `off`, `herdr`, and `terminal` as the
  `delivery` of its own notifications.
- Ghostty answered `CSI ? 1004 h` with the state of the focus at once. Orca said
  nothing as long as the focus did not change. tmux asks the terminal around it only
  with `focus-events on`.

The screen was locked during the test, so the sound itself was not heard. What a
terminal does with a `BEL` follows its settings.

**Decision.** Send `OSC 9` for the notification and `BEL` for the sound, in this
order. `OSC 9` and `OSC 777` arrive in the same places here. `OSC 9` is one text, so
nothing in it has to be kept apart by a `;`. End it with `ST`, so that only the bell
is a `BEL`. Begin the text with a word, because `OSC 9` with a number is a command
of ConEmu, for example for a progress bar. Wrap it if `TMUX` is set or `TERM` begins
with `tmux`. Send both as long as the terminal has not reported its focus.

## 14. A pipe while another process starts (#214)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, because
the window is too short to hit reliably.

macOS has no call that creates a pipe with close-on-exec already set. The standard
library creates the pipe and sets the flag right after. A process that another thread
starts in between inherits the pipe.

Four threads ran `/usr/bin/true` with `Command::output` for 25 seconds, while another
thread started 3611 processes `sleep 4`. Of about 48,000 calls, 4 took 4.0 seconds
instead of milliseconds. Each had waited for a `sleep` that held its pipe.

In the daemon, the pipe was that of a `git` that reads `nook.toml` for a subscription,
and the process was an agent. The client got no message until the agent ended. With a
library that waits 3 ms after each `pipe`, 2 of 7 runs of a test hung like this, and
`lsof` showed both ends of the pipe in the agent.

Linux creates the pipe and sets the flag in one call, `pipe2`.

**Decision.** The daemon starts every process through `nook-core/src/spawn.rs`. It
holds one lock from the creation of the pipes until the process has started. Clippy
refuses any other start in `nook-core`.

## 15. Writing the clipboard through the terminal (#168)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, for the
same reason as in section 13. A script wrote a text of a known size as `OSC 52` to its
terminal and compared it with the clipboard of macOS. For tmux, herdr, and SSH, it ran in
them on a pseudo-terminal, and the bytes that they sent to the terminal around them were
compared. The sizes are those of the text, before Base64 makes it a third longer.

| | What arrived |
| --- | --- |
| tmux 3.8a, default configuration | nothing, neither plain nor in the passthrough of tmux |
| tmux with `set-clipboard on`, plain | whole at 1 KB, 75 KB, and 750 KB; nothing from 1 MB on |
| tmux with `allow-passthrough on`, in the passthrough | the same |
| herdr 0.9.1 | herdr writes the clipboard of macOS itself: whole up to 196,000 bytes, nothing from 200,000 on |
| herdr 0.9.1 with `SSH_CONNECTION` and `SSH_TTY` set | passed on to the terminal around it: whole at 1 KB and 75 KB, nothing at 600 KB |
| SSH, to a server on the same machine | whole at every size up to 3 MB; 10 MB did not arrive within 4 seconds |
| Ghostty 1.4.0 | not measured |
| Orca 1.4.314 | not measured |

- A text that is too long is dropped as a whole. No part of one arrived, and the
  clipboard kept what it had. Nobody reports it.
- The limit of tmux fits its `input-buffer-size` of 1 MiB, and that of herdr fits
  256 KiB of Base64. Both are conclusions from the numbers.
- The screen of the Mac was locked during the test. A new window of Ghostty did not
  start its program then. In Orca nothing arrived at any size, but that says nothing
  about Orca with an open screen. The default configuration of Ghostty has
  `clipboard-write = allow` and a limit of 64 MiB.

**Decision.** Copy with `OSC 52`, ended by `ST`, and wrap it in tmux like the
notification of section 13, so that one setting of tmux is enough for both. Use no
program such as `pbcopy`: over SSH it would write the clipboard of the wrong machine.
Set no limit of our own, because the lowest one depends on what is in between. Say that
the text was sent, and not that it was copied.

## 16. What a step leaves running (#258)

Tests: `crates/nook-cli/tests/left.rs`, on the real `nook`. The macOS part ran on
macOS 26.7.4. The Linux part runs in CI.

A process that moves to another group or session cannot be found through the group of
its step. So each step inherits the write end of a pipe, and so does everything that it
starts, whatever its group, session, or parent. Nobody writes to the pipe. When the group
has been stopped, Nook reads the pipe:

- At its end, no process has the write end, so nothing is left.
- Otherwise something still runs. Nook looks for the processes that have the write end,
  and reads the pipe once more afterwards. If it is at its end by then, the process was
  only on its way out, and nothing is said.

The descriptor has a number from 10 on, because scripts use the lower ones for files of
their own.

**Finding the processes.**

| | How |
| --- | --- |
| macOS | `lsof -F pfdn` lists the open files of all processes. The two ends of a pipe have a device each, and each is named `->` and the device of the other. `ps` has the commands. |
| Linux | Both ends of a pipe are links to the same name in `/proc/<pid>/fd`, such as `pipe:[4026]`. The command is in `/proc/<pid>/cmdline`. |

Neither shows the files of a process of another user, unless Nook runs as root. Then
Nook says that something runs that it could not find. `lsof` gets 20 seconds, because it
can hang on a network drive that does not answer.

**What is not noticed.**

- A program that closes the descriptors that it does not know. Many daemons do that when
  they start, and so do some libraries for every program that they start, such as
  `subprocess` of Python by default.
- What a step left when the daemon stopped or crashed during it. The next daemon stops
  the group, but the pipe is gone.

**Decisions.**

- Accept that a program that closes every descriptor is not noticed. To find it, Nook would
  have to list all processes again and again while a step runs and follow who started
  whom, and it would still miss one whose parent ended in between. The pipe never names a
  process that does not belong to the step.
- Have no setting for programs that may stay. Nook only says what runs. It does not
  stop it, and the state of the task stays the same, so there is nothing to allow.
