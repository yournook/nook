# Platform and Git behavior nook relies on

nook relies on how macOS, Linux, and Git behave. This document records the experiments that check
those assumptions, what they found on each platform, and the decision each result leads to. Sections
1 to 6 are for Phase 1 (#40), and sections 7 to 12 are for the interactive sessions of Phase 2
(#86). Sections 13 and 15 are about terminals and section 14 about pipes. These were measured by
hand. Section 16 is about what a step leaves running, which the tests of `nook` check. Sections 17
to 21 are about the disk and the memory that tasks use (#482), and were measured by hand. Section 22
is about a daemon that dies while it starts a step.

The programs that made these measurements are in the history of this repository, in
`crates/nook-platform-experiments` at the commit `da9d3d28`. The tests of `nook` check how nook
handles the results.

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

The lock is released when the last file descriptor of the lock file closes. Rust
opens files with `O_CLOEXEC`, so the program of a child that was started with
`std::process::Command` does not have the descriptor, and an agent that outlives
the daemon does not keep the daemon's lock.

But the child has a copy of it until its program starts. While other threads start
programs, a lock whose file is only closed can therefore stay held for a moment:
on macOS, in 372 of 20,000 tries while four threads started `/usr/bin/true`. With
`File::unlock` before, in none. Nook therefore unlocks before it closes the file.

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
| Profile runs `read` on stdin (`a_profile_that_reads_stdin_or_the_terminal_does_not_wait`) | `read` gets EOF (status 1), the profile continues | same |
| Profile reads `/dev/tty` (same test) | fails at once with "Device not configured" (`ENXIO`), the profile continues | fails at once with "No such device or address" (`ENXIO`), the profile continues |
| Profile runs `sleep 600` (`a_profile_that_hangs_needs_a_timeout`) | does not finish; killed after 2 s | same |
| Profile runs `exit 3` (`a_profile_that_exits_with_an_error_prints_no_environment`) | exit status 3, no environment printed | same |
| Profile runs `false` (`a_failing_command_in_a_profile_does_not_stop_it`) | exit status 0, the profile continues | same |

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

Tests: `git_concurrency.rs`. Each round uses a new repository, runs `git worktree add -b task-N`
from N threads that start together, then runs `git worktree remove --force` on the worktrees that
were added, again all at once. `unserialized_worktree_operations_fail` runs 100 rounds of 32 and
asserts that at least one fails. `smallest_parallelism_that_fails` runs 20 rounds at each of 2, 4,
8, 16, 32, and 64. `serialized_worktree_operations_never_fail` runs 20 rounds of 32 threads that
take one lock around each operation.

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

The race does not show up as a lock-file error. While one `git worktree add` creates
`.git/worktrees/X`, another reads every entry there and fails on the half-created one ("failed to
read ... commondir"). `git worktree remove` fails the same way, or on an entry another `remove`
deleted ("Invalid path"). Even two operations at once can fail, but rarely. The rate grows with the
number of operations. It varies a lot between Linux runs of the same code: from 20% to 70% of rounds
at 32.

**Decisions for #16.**

- At the lowest rate seen (4 of 20 rounds, on Linux), 100 rounds of 32 all pass without
  serialization with a probability of about 0.8¹⁰⁰ ≈ 2 × 10⁻¹⁰. So the unserialized run fails in
  every CI run, and the test asserts it.
- **Five rounds do not prove serialization.** At that rate, five rounds of 32 all pass without it
  with a probability of about 0.8⁵ ≈ 33%. So #16 proves it with a test that holds one operation open
  and shows that a second one waits, which depends on no rate. Its stress test of five rounds is an
  extra check. 100 rounds would have been enough evidence on their own, but the three Git tests here
  together (100 + 120 + 20 rounds) took 25 s on Linux and 158 s on macOS in CI.
- In #16's **Done when**, "No operation fails" and "`git worktree list` lists only the main
  worktree" detect the race. "No error mentions a Git lock file" would not detect it on its own,
  since no observed error does. The stress test must assert that every operation succeeds, not only
  that no lock file is named.
- Serializing the operations with one lock per project removes every error.
- **Only the entry needs the lock, not the files.** Writing the files can hang because of a filter
  such as Git LFS, a hook, or a network disk. So nook runs `git worktree add --lock --no-checkout`
  under the lock. It then does without the lock what Git would do next: run `git reset --hard`,
  remove the file `locked`, and run the hook `post-checkout`. 480 worktrees made in this way, 16 at
  a time and while others were being removed, gave no error (macOS, Git 2.55.0). All of it runs in a
  process group that nook can stop: after a minute under the lock, after an hour for the files, or
  when you stop the task.
- **A `git worktree add` by somebody else does not hold nook's lock.** While the `commondir` of its
  entry is empty, `git worktree list`, `add`, `remove`, and `repair`, `git fetch`, and
  `git rev-list --all` fail with "failed to read ... commondir". While its `HEAD` is only zeros, the
  last two fail with "bad object worktrees/X/HEAD" (macOS, Git 2.50.1 and 2.55.0). So nook retries
  these commands for up to about 4 seconds. `git worktree add -b` makes the branch before it fails,
  so nook first makes the branch itself.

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

Which of the two happens on macOS depends on the program (#386). With a reader that began 0.7 s
after the start or later, all output of `echo` and `perl` was lost, and the reader got the end of
the file. With a reader that began after 0.3 s, nothing was lost. The exit of `sh` waited for 4 s,
the longest delay that was tried, and lost nothing. If another process has the program's end of the
terminal open, `echo` and `perl` wait too and lose nothing. The `Terminal` of `nook-test-support`
therefore keeps that end open.

The daemon lost the last output of an interactive agent in the same way (#392). It was stopped with
`SIGSTOP` while an agent in Perl printed and exited, and continued after 0.6 s. The output was
missing from `agent.stdout`. If `sh` had run on the terminal before, as a child of the agent or as
the program that the agent replaced, the exit of the agent waited for more than 3 s and nothing was
lost.

**Decisions for #87.**

- Use `pty-process`. Its `Command` is made from a Tokio `Command`, so the environment and the
  working directory are set as for any other agent.
- Do not call `process_group(0)` for an interactive agent. The new session is a new process group
  already, and with both, the start fails with `EPERM` on both platforms. The recorded process group
  ID is also the session ID.
- Read the output until the process has exited, even while the agent is being stopped. Without a
  reader, an agent on macOS never finishes its exit.
- Keep the agent's end of the terminal open in the daemon until the output is read, so that an agent
  on macOS always waits for the reader (#392). Close the daemon's end first, because closing the
  agent's end can wait for unread output too.
- Take the end of the session from the exit of the process, not from the end of the output. After
  the exit, read what is left without waiting for more.
- Open the terminal and start the process under the lock that every start of a process takes
  (section 14). `pty-process` marks its end of the terminal as close-on-exec only after it has
  opened it (from its source, not measured). A process started in between would inherit that end and
  keep the terminal open after the daemon is gone.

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

Use `nix::unistd::getsid` for the list, not `rustix::process::getsid`. On Linux, the session ID of a
kernel thread is 0. `rustix` 1.1.6 does not expect that: it panics in a debug build, as the first CI
run of this test did, and is undefined behavior in a release build (from its source). `nix` returns
the 0.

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

**Decision for #87.** A crash of the daemon ends most agents, but not all processes. The next daemon
stops what is left in the same two steps as in section 8. The process group ID that nook records is
enough to find both. But nook needs proof that they still belong to the step, and the agent that led
them has often ended by then. See [section 22](#22-a-daemon-that-dies-while-it-starts-a-step).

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
| The whole recording, with each change of the size at its place | yes, even byte by byte |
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

- Record every change of the size together with its position in the output. The log of the output
  alone is not enough.
- A client that attaches gets the recording from its start, with the sizes, and then the new output.
  It feeds both to a `vt100` parser and draws the screen of the parser.
- Do not write the recording to the user's terminal. It contains questions to the terminal (section
  12), which the terminal would answer again.
- The recording has to be whole. A task log is cut off at 64 MiB and loses what comes after that, so
  a session cannot use one as its recording. It needs a recording of its own, or a snapshot at the
  point of the cut.

## 12. Claude Code in a terminal (#87, #88)

This section needed a Claude Code account.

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

**Trust.** Claude Code asks whether to trust a new folder, and the answer selected at first is "No,
exit". It did not ask in a subfolder of a trusted repository, or in a worktree of such a repository
outside of its folder.

**Terminal.** Claude Code asks for the device attributes, the version of the
terminal, and the keyboard protocol. It works without an answer. With the settings of
the project only, it did not use the alternate screen or the mouse. With the
settings of the developer, it used both.

**Decisions for #87.**

- Exit code 0 continues with Verifying, as #87 says. All three ways for a user to leave Claude Code
  give 0, so nook cannot tell "finished" from "left".
- When nook itself ends the session, nook's reason decides, and the exit code, which can be 0, is
  ignored.
- Send `SIGTERM` and wait before `SIGKILL`, so that Claude Code can stop its commands. After
  `SIGKILL`, a command can be left that nook cannot find by group or session.
- Nothing is needed for trust if the user has trusted the repository. If not, the question appears
  in the session, and a refusal ends the task as Error.

## 13. Notifications through the terminal (#143)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, because it needs the
real terminals. A script sent one sequence after the other and logged what the terminal reported.
The log of the macOS Notification Center showed which of them became a notification, and from which
app. For tmux and herdr, the script ran inside them on a pseudo-terminal, and the bytes that they
sent to the outer terminal were compared.

| | Ghostty 1.4.0 | Orca 1.4.314 | tmux 3.8a | herdr 0.9.1 |
| --- | --- | --- | --- | --- |
| `BEL` | no notification; by default a mark in the title and the Dock | a notification of Orca, "Bell in" and the workspace | passed on | passed on |
| `OSC 9`, ended by `ST` or `BEL` | notification | nothing | dropped | dropped |
| `OSC 777` | notification | nothing | dropped | dropped |
| `OSC 99` | nothing | nothing | dropped | dropped |
| An `OSC` in the passthrough of tmux (`ESC P tmux; ... ESC \`) | not tried | not tried | dropped by default, passed on with `allow-passthrough on` | not tried |

- In tmux with `allow-passthrough on` inside Ghostty, the wrapped `OSC 9` and `OSC 777` became
  notifications.
- herdr dropped the sequences with each of `off`, `herdr`, and `terminal` as the `delivery` of its
  own notifications.
- Ghostty answered `CSI ? 1004 h` with the state of the focus at once. Orca reported nothing as long
  as the focus did not change. tmux asks the outer terminal only with `focus-events on`.

The screen was locked during the test, so the sound itself was not heard. What a
terminal does with a `BEL` follows its settings.

**Decision.** Send `OSC 9` for the notification and `BEL` for the sound, in this order. `OSC 9` and
`OSC 777` arrive in the same places here. `OSC 9` is a single text, so it has no parts to separate
with a `;`. End it with `ST`, so that only the bell is a `BEL`. Begin the text with a word, because
`OSC 9` with a number is a command of ConEmu, for example for a progress bar. Wrap it if `TMUX` is
set or `TERM` begins with `tmux`. Send both as long as the terminal has not reported its focus.

## 14. A pipe while another process starts (#214)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, because
the window is too short to hit reliably.

macOS has no call that creates a pipe with close-on-exec already set. The standard
library creates the pipe and sets the flag right after. A process that another thread
starts in between inherits the pipe.

Four threads ran `/usr/bin/true` with `Command::output` for 25 seconds, while another
thread started 3611 processes `sleep 4`. Of about 48,000 calls, 4 took 4.0 seconds
instead of milliseconds. Each had waited for a `sleep` that held its pipe.

In the daemon, the pipe belonged to a `git` that reads `nook.toml` for a subscription, and the
process was an agent. The client got no message until the agent ended. With a library that waits 3
ms after each `pipe`, 2 of 7 runs of a test hung like this, and `lsof` showed both ends of the pipe
in the agent.

Linux creates the pipe and sets the flag in one call, `pipe2`.

**Decision.** The daemon starts every process through `nook-core/src/system/spawn.rs`. It
holds one lock from the creation of the pipes until the process has started. Clippy
refuses any other start in `nook-core`.

## 15. Writing the clipboard through the terminal (#168)

Measured by hand on 2026-12-20, on macOS 26.7.4. There is no test for this, for the same reason as
in section 13. A script wrote a text of a known size as `OSC 52` to its terminal and compared it
with the clipboard of macOS. For tmux, herdr, and SSH, it ran inside them on a pseudo-terminal, and
the bytes that they sent to the outer terminal were compared. The sizes are those of the text,
before Base64 makes it a third longer.

| | What arrived |
| --- | --- |
| tmux 3.8a, default configuration | nothing, neither plain nor in the passthrough of tmux |
| tmux with `set-clipboard on`, plain | whole at 1 KB, 75 KB, and 750 KB; nothing from 1 MB on |
| tmux with `allow-passthrough on`, in the passthrough | the same |
| herdr 0.9.1 | herdr writes the clipboard of macOS itself: whole up to 196,000 bytes, nothing from 200,000 on |
| herdr 0.9.1 with `SSH_CONNECTION` and `SSH_TTY` set | passed on to the outer terminal: whole at 1 KB and 75 KB, nothing at 600 KB |
| SSH, to a server on the same machine | whole at every size up to 3 MB; 10 MB did not arrive within 4 seconds |
| Ghostty 1.4.0 | not measured |
| Orca 1.4.314 | not measured |

- A text that is too long is dropped as a whole. No part of one arrived, and the clipboard kept what
  it had. Nothing reports this.
- The limit of tmux fits its `input-buffer-size` of 1 MiB, and that of herdr fits 256 KiB of Base64.
  Both are conclusions from the numbers.
- The screen of the Mac was locked during the test. A new window of Ghostty did not start its
  program then. In Orca nothing arrived at any size, but that says nothing about Orca with an open
  screen. The default configuration of Ghostty has `clipboard-write = allow` and a limit of 64 MiB.

**Decision.** Copy with `OSC 52`, ended by `ST`, and wrap it in tmux like the notification of
section 13, so that one setting of tmux is enough for both. Use no program such as `pbcopy`: over
SSH it would write the clipboard of the wrong machine. Set no limit of our own, because the lowest
one depends on what is in between. Say that the text was sent, not that it was copied.

## 16. What a step leaves running (#258)

Tests: `crates/nook-cli/tests/left.rs`, on the real `nook`. The macOS part ran on
macOS 26.7.4. The Linux part runs in CI.

A process that moves to another group or session cannot be found through the group of its step. So
each step inherits the write end of a pipe, and so does everything that it starts, whatever its
group, session, or parent. Nothing is ever written to the pipe. When the group has been stopped,
nook reads the pipe:

- If the pipe is at its end, no process has the write end, so nothing is left.
- Otherwise something is still running. nook looks for the processes that have the write end, and
  then reads the pipe once more. If it is at its end by then, the process was just exiting, and nook
  reports nothing.

The descriptor has the number 10 or higher, because scripts use the lower ones for their own files.

**Finding the processes.**

| | How |
| --- | --- |
| macOS | `lsof -F pfti` lists the open files of all processes, each with its type and the number of its file. The pipe is a named one, of the type `FIFO`, see below. `ps` has the commands. |
| Linux | Both ends of a pipe are links to the same name in `/proc/<pid>/fd`, such as `pipe:[4026]`. The command is in `/proc/<pid>/cmdline`. |

Neither shows the files of another user's process, unless nook runs as root. In that case, nook says
that something is running that it could not find. `lsof` gets 20 seconds, because it can hang on a
network drive that does not answer.

**The mark of the pipe** distinguishes it from other pipes: `pipe:[4026]` on Linux, and
`fifo:[<number>]` on macOS. nook records it with the process group, so that the next daemon
recognizes the processes of the step too
([section 22](#22-a-daemon-that-dies-while-it-starts-a-step)).

macOS has no such mark for a pipe without a name. `lsof` shows only a value made from its address in
memory, which another pipe can get later. So nook uses a named pipe there. It creates
`~/.nook/trace.pipe`, opens both ends, and deletes the name at once. The daemon's `TMPDIR` would not
work: it comes from whoever started the daemon. That can be an agent, and then the directory is
removed with that agent's task. If the pipe cannot be created, as on a full disk, nook uses a pipe
without a name, and the step runs anyway. Whatever the step leaves then counts as something that
nook could not find.

**What is not noticed.**

- A program that closes the descriptors that it does not know. Many daemons do that when they start.
  Some libraries do it for every program that they start, such as Python's `subprocess` by default.
- What a step left outside its group when the daemon stopped or crashed during the step. The next
  daemon looks only at the group and at the session of its leader.

**Decisions.**

- Accept that a program that closes every descriptor is not noticed. To find it, nook would have to
  list all processes repeatedly while a step runs and track which one started which, and it would
  still miss one whose parent ended in between. The pipe never names a process that does not belong
  to the step.
- Have no setting for programs that may stay. nook only reports what is running. It does not stop
  it, and the state of the task stays the same, so there is nothing to allow.

## 17. What a task leaves on the disk (#482)

Measured by hand on 2026-12-25 with a debug build of nook at `97e581e8`. There is no test
for this. Sections 17 to 21 belong together. #497, #498, and #499 build on them.

| | macOS | Linux |
| --- | --- | --- |
| System | macOS 26.7.4, Apple silicon, 10 cores, 32 GB, APFS | Debian 13 in a container of Docker Desktop on the same Mac, Linux 7.0.14, aarch64, ext4 |
| Rust | 1.100.1 | 1.100.1 |
| Node.js | 26.15.1 | 20.19.2 |
| Ruby, Rails | 4.0.10, 8.1.4.1 | 3.3.14, 8.1.4.1 |
| Python, uv | 3.9.6 of Xcode, 0.14.0 | 3.13.5, 0.14.0 |
| Go | 1.27.5 | 1.24.4 |

**What the container changes.** It shares the kernel and the disk of Docker's virtual machine. The
sizes and the processes are those of Linux. The free disk space and the memory are those of the
virtual machine, not those of a real computer.

Each kind of project had its own home, daemon, and empty cache, as in `scripts/e2e.sh`. The
`nook.toml` was the one from `nook init`, with a fake agent that adds one line to a source file. A
`[[protect]]` rule made each task wait for a decision. The projects were small: a command with 5
dependencies for Rust, React with Vite, Vitest, and ESLint for TypeScript, a new Rails application
with one scaffold, a FastAPI application with pytest, Ruff, and mypy, and a Go server with chi and
testify. "nook" is this repository with its own gates, on macOS only.

```sh
git -C <worktree> ls-files -oi --exclude-standard --directory   # what Git ignores
du -sk <worktree>/<directory>
```

**The size of a worktree**, in MB of 1024 KB:

| | After the setup, macOS | After the gates, macOS | After the setup, Linux | After the gates, Linux | What takes the space |
| --- | --- | --- | --- | --- | --- |
| nook | 24 | 4276 | not tried | not tried | `target/`: 4253, of which `incremental/` is 2683 |
| Rust | 0 | 173 | 0 | 216 | `target/` |
| TypeScript, npm | 99 | 99 | 130 | 131 | `node_modules/`; `dist/` has 0.2 |
| Python, uv | 99 | 124 | 112 | 127 | `.venv/`: 98 and 119; `.mypy_cache/`: 25 and 7 |
| Rails | 11 | 19 | 12 | 20 | `tmp/cache/` |
| Go | 0 | 0 | 0 | 0 | nothing |

- **After the approval, every worktree had the same size as after the gates.** Nothing is removed
  until the worktree is.
- Four more rounds of changes, Clippy, and a build of the tests left the `target/` of nook at 4267
  MB. This did not reproduce the 9 GB that #482 names. What caused them is not known.
- The logs of a task had less than 0.4 MB.

**What is shared.** These directories are in the home of the user, and all projects use them.
The size is after the first task:

| | macOS | Linux |
| --- | --- | --- |
| Cargo | `~/.cargo`: 23 MB, for nook 172 MB | 24 MB |
| npm | `~/.npm`: 274 MB | 160 MB |
| uv | `~/.cache/uv`: 108 MB | 123 MB |
| RubyGems, Bundler | `$GEM_HOME`: 97 MB, `~/.bundle`: 31 MB | 216 MB, 31 MB |
| Go | `~/Library/Caches/go-build`: 140 MB, `~/go`: 3 MB | `~/.cache/go-build`: 110 MB, `~/go`: 4 MB |

A second task added less than 1 MB to each of them.

**What `du` reports is not always what is freed.** Some package managers do not copy files from
their cache into the worktree. On APFS they clone them, and on ext4 they link them. The directories
below were removed on an APFS volume that nothing else wrote to, and `df -k` was read before and
after:

| Removed on macOS | `du -sk` | Freed |
| --- | --- | --- |
| `target/` of nook, 28,725 files | 4267 MB | 4205 MB |
| `target/` of the Rust project | 172 MB | 172 MB |
| `node_modules/` of npm 11.21.3 | 96 MB | 98 MB |
| `node_modules/` of pnpm 12.6.0 | 97 MB | **2 MB** |
| `node_modules/` of Bun 1.3.3 | 96 MB | **1 MB** |
| `.venv/` of uv | 98 MB | **1 MB** |
| `tmp/` of Rails | 19 MB | 20 MB |

On Linux, 2517 of the 2993 files in the `.venv/` of uv were hard links to the cache, and only 7 of
its 119 MB were nowhere else. The `.venv/` of `python3 -m venv` and pip shares nothing.

- Without removing anything, macOS can report how much space belongs to a file alone, with
  `getattrlist` and `ATTR_CMNEXT_PRIVATESIZE`. The sums match the table within 2 MB. The exception
  is the `target/` of nook, where the sum was 4095 MB before the four additional rounds. Files in it
  probably share space with each other.
- `du -sk` took 0.06 to 0.09 s in 7 runs for a `target/` of nook with 19,211 files and directories,
  which were in the system's cache.
- `rm -rf` took 8.8 s for the `target/` of nook and at most 1.0 s for each of the others, in one run
  each, while other builds ran.
- Building the `target/` of nook again for its gates took 67, 84, and 90 s, against 12, 13, and 16 s
  with it after a small change. Other builds kept the load of the 10 cores between 30 and 88, so a
  quiet machine is faster.

**What is left outside the worktree.** After `nook task drop`, the worktree was gone, and the branch
and the logs were still there, as intended. These were left too:

| | Where | Size |
| --- | --- | --- |
| Node.js, through npm and TypeScript | `$TMPDIR/node-compile-cache` | about 9 MB more for each task on macOS, nothing on Linux with Node.js 20 |
| The Python of Xcode | `~/Library/Caches/com.apple.python/<path of the worktree>` | 4.7 MB for each task |
| uv | `$TMPDIR/uv-<hash>.lock` | an empty file for each worktree |

nook did not set `TMPDIR` when this was measured, so all tasks and all other programs of the user
shared one, and nothing in it showed which task had made what. Since #497, each task has its own.

**What nook's own agents left.** This is from the Mac on which nook develops nook, inspected without
changing anything:

- Claude Code gives the commands in its sandbox one `TMPDIR` for all of its sessions,
  `/tmp/claude-<uid>`. It contained 158 directories of nook tasks, 5.6 MB in total, and 1 of these
  worktrees still existed. It also contained 80 `nk*` directories from nook's tests.
- In 3 of the transcripts from 171 worktrees of nook tasks, the agent had built with
  `cargo --target-dir` in `/tmp/claude-<uid>`. Such a directory can be as large as the `target/` in
  the worktree, and nothing in it shows whose it is. The two that they named were already gone, so
  their size is not known.
- A job of the developer removes each `/tmp/nk*` once it is 3 hours old. It removed 1928 of them in
  32 hours. The most that one of its hourly runs freed was 162 MB.
- The same job records the free space once an hour. In these 32 hours, the minimum was 5 GB, and the
  largest drop within one hour was 27 GB.

**Decisions.**

- #497 gives each task a directory for temporary files, sets `TMPDIR` to it in every step, and
  removes it with the worktree. Only this lets nook prove which files are its own. The sandbox of
  Claude Code still replaces `TMPDIR` for its commands, so what an agent builds there stays out of
  reach.
- The sizes that nook shows are what `du` counts, so the text says "up to". The sum of the private
  sizes would be exact, but it needs `unsafe` code, which this workspace forbids.

## 18. Which directories can go before the worktree (#482)

Measured like section 17. While a task waited for a decision, the directory was removed, and then
`nook task recheck` ran all gates again.

| | Removed | The next run |
| --- | --- | --- |
| Rust | `target/` | makes it again, the gates pass |
| Rails | `tmp/cache/`, `log/`, `storage/` | makes them again, the gates pass |
| Python with uv | `.venv/`, `.mypy_cache/`, `.pytest_cache/`, `.ruff_cache/` | makes them again, because `uv run` does, and the gates pass |
| TypeScript with npm | `node_modules/`, `dist/` | **every gate fails**, with exit code 127 on macOS, and 127 or 2 on Linux |
| Python with pip (macOS only) | `.venv/` | **every gate fails**, with exit code 127 |

`git status` was empty after each removal, and the branch pointed to the same commit.

The reason is that nook runs the setup only once for a worktree. A recheck, a retry, a fix, a
conversation, or an update in the same worktree [does not run it
again](task-model.md#what-the-setup-made). `nook task retry` did not help either: the agent
ran, and the same gates failed. So a removed `node_modules/` turns a task that waits for a
decision into a failed one. After `nook task drop`, a retry gets a new worktree, and the setup
runs there.

**What can be removed, and what never.**

| | Made again by the gates | Made again only by the setup | Never, because it is shared |
| --- | --- | --- | --- |
| Rust | `target/` | | `~/.cargo`, `~/.rustup`, a `target/` that `CARGO_TARGET_DIR` puts outside the worktree |
| JavaScript, TypeScript | `dist/` and other output of the script `build` | `node_modules/` | `~/.npm`, `~/Library/pnpm`, `~/.bun`, the cache of Yarn |
| Ruby | `tmp/cache/` | gems, if the project installs them into `vendor/bundle` | `$GEM_HOME`, `~/.bundle`, `~/.cache/rubocop_cache` |
| Python | `.mypy_cache/`, `.pytest_cache/`, `.ruff_cache/`, `__pycache__/`, and the `.venv/` of uv | the `.venv/` of pip, Poetry, PDM | `~/.cache/uv`, `~/Library/Caches/pip` |
| Go | nothing is in the worktree | | `~/go`, `~/Library/Caches/go-build`, `~/.cache/go-build` |

Only the directories that are also in the previous table were tried. pnpm, Bun, Yarn, Poetry, PDM,
and `vendor/bundle` were not tried with a recheck.

**Decisions for #497.**

- Remove a directory only if Git ignores it and tracks no file in it. Otherwise it may contain work.
  `dist/` and `tmp/` are committed in some projects.
- Leave out `log/` and `storage/` of Rails. They can be made again, but they were smaller than 0.1
  MB, and `storage/` can have uploads.
- If only the setup can restore a directory, remove it only if nook also runs the setup before the
  next run in that worktree. #497 does so after every removal, if there is a setup, because nook
  cannot know what the setup made.
- Keep a directory that has a `.git` file or directory anywhere below it. Git does not report a
  repository inside a directory that it ignores, so #497 looks for a `.git` in every directory
  before it moves the output out. On macOS, this took 0.18 to 0.58 s for `target/debug` of nook,
  with 2,553 directories and 44,222 files, and 0.21 to 0.53 s for 6,001 directories and 48,000 files
  made to look like a `node_modules/`. These are 7 and 14 runs of a debug build, with the
  directories in the system's cache, while other programs ran. This was not tried on Linux, or with
  directories that are not in the cache. Deleting the same `target/` takes seconds (section 17).
- The output of a build that clones a repository into it, as `FetchContent` of CMake does, is
  therefore not removed before the worktree. The tests of nook had such a repository in `target/` as
  well, and now keep it under another name.

## 19. Processes that outlive their task (#482)

Measured like section 17. Each gate started one program and ended.
`ps -axo pid,ppid,pgid,rss,command` was read after the gates, after `nook task approve`, after
`nook task drop`, and after `nook daemon stop`. The gates that `nook init` writes left no process in
any of the five projects, on either macOS or Linux.

| Started by a gate | After the gate | Named by nook (section 16) | After the worktree was removed | Memory |
| --- | --- | --- | --- | --- |
| a server with `&`, or with `nohup` and `&` | stopped with its group | | | |
| a server with `setsid` | runs | yes | runs, even after the daemon stopped | 55 MB |
| a server that Node.js started with `detached: true` | runs | no on macOS, yes on Linux | the same | 55 MB |
| `dmypy run --timeout 120` (mypy 1.19.1) | runs | yes | runs | 69 MB |
| `rubocop --server` (RuboCop 1.93.0) | runs | yes | runs | 88 MB |
| the daemon of Nx 24.2.1 | runs | **no** | ends by itself within 3 s | 134 MB |
| `turbo run` (Turborepo 2.11.17) | leaves nothing | | | |

The last four were tried on macOS only. `spring`, Watchman, Gradle, and `sccache` were not
tried.

**How to find such a process later.**

| | macOS | Linux |
| --- | --- | --- |
| `NOOK_WORKTREE` in its environment, which every step gets | `ps -Eww -p <pid>`; found for dmypy and Nx, not for RuboCop, which writes over it | `/proc/<pid>/environ`, tried with a `sleep` |
| Its working directory is the worktree | `lsof -a -u <uid> -d cwd -Fpn`; found for all three, even after the worktree was removed; 0.6 s in one run | the link `/proc/<pid>/cwd`, which ends in ` (deleted)` once the worktree is gone; a few ms |

The working directory alone does not prove that nook started the process. A shell that a person
opened in the worktree has the same one.

**Decision for #497 and #498.** A process belongs to a task if one of these is true: a step named it
when the step ended, and it still has the same ID and the same start time; or `NOOK_WORKTREE` in its
environment is the worktree of the task. Stop only such a process, and only if its working directory
is also in the worktree or in the task's directory for temporary files. If a process belongs to the
task but works elsewhere, log it and do not stop it. Asking `lsof` can take long, and an ID can be
reused in the meantime, so #497 compares the ID and the start once more right before each signal.

The check of the working directory is needed because of servers that all of the user's programs
share, such as that of `sccache` or the daemon of Gradle. Such a server inherits the environment of
the task that started it first. Stopping it would break the builds of other tasks and of the user.
The servers of RuboCop, dmypy, and Nx work in the worktree, as measured above. It was not tested
that those of `sccache` and Gradle work elsewhere.

Such a server also inherits `TMPDIR`, which is the task's directory for temporary files. So #497
keeps this directory, with its mark, while a process of the task is running, or if the processes
cannot be listed. By default, the server of `sccache` ends after 10 minutes without work, and the
daemon of Gradle after 3 hours. #498 removes the directory after that.

A step can also leave something that nook could not find (section 16), or that an older version
recorded without its start. In that case, nook can never tell that it has ended, whatever later
steps name. So #544 keeps the directory until the computer restarts. Each step records the ID of the
boot before it starts, so the records of the task show in which boot something unknown was left.

#498 looks for the remains of closed tasks, and of tasks that have ended and whose worktree is gone.
It does so when the daemon starts, after each task that is closed, and every 24 hours. It lists the
processes once for all tasks, and each task that has something left goes through the steps of #497,
under the lock of its project. It asks `lsof` about every process, with the same limit of 20 s,
to name in the log which ones still work in a worktree that is gone. When the daemon stops, it does not
wait for this, and the next daemon looks when it starts.

`git worktree remove` deletes the files one after the other and forgets the worktree last. If it is
interrupted, Git still knows the worktree, and the next drop would commit the missing files as
deleted by the agent. So the worktree is first moved, in one step, to `.nook-left-<number>` in the
task's directory for temporary files. Then Git forgets it, which works without its directory. If Git
fails, the worktree is moved back. Git refuses if something else is at the path by then, for example
because a watcher has made the directory again, and then the worktree cannot be moved back either. So
nook removes the entry in `.git/worktrees` itself and leaves the new directory alone. If the worktree cannot be moved, such as when there is no room
for the directory of the task, Git removes it where it is, as before.

Deleting 50,000 files took about 3 s on APFS. So once Git has forgotten the worktree, it moves to
`<task>.gone/<number>` next to the directory of the task, and the task is closed. The files there
are deleted right after that, without the lock of the project, or by the next daemon if this one is
killed. If something needs room on the disk, it waits for that before nook removes output from other
tasks.

On macOS, a file with the flag `uchg` cannot be deleted, but the directories above it can be moved.
On Linux, the same is true of a directory of another user, which a container can leave. So nook
looks for both first. If it finds one, the worktree stays in `.nook-left-<number>` and is deleted
before the task is closed, so that the answer can name what is left. Each later look tries the
deletion again.

If Git was removing the worktree in place when the daemon was killed, the rest is still at the path
of the worktree. A drop or a clean then closes the task and names the directory, but does not delete
it. The reason is that Git also forgets a worktree while its disk is not connected, and such a
worktree can contain work that was never committed.

Before it stops any process, #497 asks `lsof` only about the processes of the task:
`lsof -w -b -a -p <pids> -d cwd -Fpn`. If it asked about every process of the user, `lsof` could
hang on a network drive that has nothing to do with the task. `-b` avoids the system calls that can
block. On macOS, `lsof` still shows the working directory with this option, even after the directory
was removed. It was not tested that `lsof` with `-b` does not hang on a drive that does not answer.
If `lsof` fails or says nothing about a process, that process keeps running.

A daemon starts in the directory of its parent and moves elsewhere a moment later. So #497 asks
again right before `SIGKILL`, and spares a process that works elsewhere by then. The first answer
counts only if there is no new one.

The environment of a running process cannot always be read. On Linux, `/proc/<pid>/environ` gave
nothing or `permission denied` in 402 of 120,000 reads while the process started another program
with `exec`, and in 219 of 400 reads after a signal, before it was a zombie. On macOS, the arguments
can change between the two calls of `ps`, and then they cannot be distinguished from the
environment. So #497 treats a process as ended only if it is no longer listed or is a zombie. What
was once seen in its environment counts until then. For a process that a step named, the ID and the
start are enough. If the system does not say where a process works, #497 asks up to three times.

#497 also compares `NOOK_TASK_ID`. A later task can get the path of a worktree that is gone, so
the path alone could point to a process of the wrong task.

## 20. Reading the free disk and the memory (#482)

Measured with a small release build in Rust that repeats each call, 1000 times for a system call and
50 times for a program, while other builds ran.

| | How | macOS: median (lowest to highest) | Linux container: median (lowest to highest) |
| --- | --- | --- | --- |
| Free disk | `statvfs`, `f_bavail * f_frsize` | 0.7 µs (0.6 to 6.4) | 0.5 µs (0.4 to 2.5) |
| | `df -k <path>` | 5.6 ms (3.0 to 16.2) | 0.7 ms (0.3 to 1.1) |
| Memory | `sysctlbyname` of `kern.memorystatus_vm_pressure_level` | 1.3 µs (1.2 to 4.5) | |
| | `/usr/sbin/sysctl -n kern.memorystatus_vm_pressure_level kern.memorystatus_level` | 2.3 ms (1.5 to 7.0) | |
| | `vm_stat` | 2.3 ms (1.5 to 5.0) | |
| | `/proc/meminfo` | | 4.3 µs (4.2 to 12.6) |
| | `/proc/pressure/memory` | | 3.3 µs (3.2 to 10.3) |
| | `memory.max`, `memory.current` in `/sys/fs/cgroup` | | 2.6 µs (2.5 to 13.2) each |

**The disk.**

- `f_bavail` is what a normal user can still write. `f_bfree` also counts what ext4 reserves for
  root: 440 GB instead of 417 GB in the container. On APFS both are the same.
- On macOS, `statvfs` does not count what the system would delete when space runs short. It reported
  46 GB when `NSURLVolumeAvailableCapacityForImportantUsageKey` reported 59 GB. So a limit based on
  `statvfs` is reached too early rather than too late.
- On macOS, the block counts of `statvfs` have 32 bits. With blocks of 4 KB, a disk with a little
  more than 17.6 TB free would look full. Those of `statfs` have 64 bits, and its
  `f_bavail * f_bsize` is the number that `df -k` gives. No disk of that size was available to try
  this.
- The worktrees, the temporary directory, and the caches can be on different disks. In the
  container, `/dev/shm` had 64 MB, next to a disk of 453 GB.

**The memory on macOS.**

- `kern.memorystatus_vm_pressure_level` is 1 for normal, 2 for a warning, and 4 for critical.
- "Free" memory is no indication: `top` showed 943 MB unused of 32 GB at level 1.
- The level was read every 17 s for 18 minutes, while two other tasks and these measurements were
  building. It was 2 in 25 of 64 readings, in four stretches. Three of them lasted 51 to 86 s, and
  the last one more than 3 minutes. The builds of these measurements continued without an error. The
  level was never 4, so what happens then was not tried.
- `kern.memorystatus_level`, the percentage of memory that is available, was between 36 and 53. It
  does not distinguish the two levels: level 1 occurred at 38 to 53, and level 2 at 36 to 44.
- The Mac had run out of memory before: `/Library/Logs/DiagnosticReports` has a `JetsamEvent` from
  the previous night, which macOS writes when it stops processes to get memory.

**The memory on Linux.**

- `MemAvailable` in `/proc/meminfo` is that of the whole computer, even in a container. With
  `docker run --memory 256m`, it reported 5.7 GB while a process was killed because the container
  had no memory left.
- `memory.current` includes files that are only cached. The container was at its limit with 0.4 MB
  of program memory and 247 MB of `inactive_file` in `memory.stat`. Files that were read more than
  once are in `active_file`, and the system reclaims them too, only later. A build reads most of its
  files repeatedly. So the available memory is
  `memory.max - (memory.current - inactive_file - active_file)`.

**What a build needs.** Clippy and the build of the tests of nook, with changes in three crates,
used up to 2.8 GB in 10 processes at the same time. This is the sum of `rss` in `ps`, which counts
shared memory more than once.

**Decisions for #499.**

- Read the disk with `rustix::fs::statvfs`, and on macOS with `rustix::fs::statfs`, for the
  directory of the worktrees, the temporary directory, and the repository. This is cheap enough for
  nook to do whenever it looks at the queue.
- On macOS, run `/usr/sbin/sysctl` for the memory, because calling `sysctlbyname` needs `unsafe`
  code. On Linux, use `MemAvailable` or what is left of the limit of the group, whichever is lower.
- Keep 5 GB free by default. That is a little more than the largest `target` in section 17, 4.3 GB,
  and nook checks again before each start. 10 GB would keep a laptop with a small disk from working
  at all. On macOS, the limit is reached too early rather than too late, as described above.
- On macOS, count memory as short only at level 4. Level 2 lasted for minutes while the builds
  continued. If it counted, a machine that builds all day would stand still, even if level 2 had to
  last for a while first.
- On Linux, memory is short below 1 GB, or below a tenth of the total if that is less than 10 GB. A
  fixed limit alone would always be reached in a small container.

## 21. `fseventsd` and worktrees (#482)

While nook was being developed with nook, macOS's `fseventsd` once used about 58 GB of memory. This
process records every change to a file and notifies the programs that watch directories.

A script made a repository with 200 files. For 25 s it did nothing. For 25 s it added and removed 4
worktrees at a time with `git worktree add` and `git worktree remove`. For another 25 s it did the
same while a program watched the directory with `fs.watch` of Node.js, which uses FSEvents. It
repeated this 6 times. The memory was read after each part:

```sh
top -l 1 -stats pid,mem,cmprs,time,command | grep fseventsd
```

| | Memory of `fseventsd` | Its CPU time in 6 parts |
| --- | --- | --- |
| At the start | 6.2 MB | |
| After a part without worktrees | 5.4 to 7.1 MB | 28 s |
| After a part with worktrees, 1432 in all | 5.5 to 6.3 MB | 116 s |
| After a part with worktrees and a program that watches, 1476 in all | 5.6 to 6.3 MB | 133 s |
| At the end | 6.2 MB | |

- **Creating and removing 2908 worktrees did not make it grow.** Neither did the builds that ran at
  the same time: over the 18 minutes of section 20, its `rss` was between 5.3 and 7.3 MB.
- It costs CPU. `fseventsd` was busy for more than two thirds of the time while worktrees came and
  went.
- A report that macOS wrote by itself agrees. On 2026-12-21, while nook was being developed,
  `fseventsd` had at most 9.0 MB in 21 hours
  (`/Library/Logs/DiagnosticReports/fseventsd_2026-12-21-224131_*.diag`, `Footprint`).

**How sure this is.** Other builds ran on the machine. They could hide a small effect but not a
large one, because they too only add changes. So it is close to certain that worktrees alone are not
the cause. The cause remains unknown. The current `fseventsd` started on 2026-12-24, and none of the
reports that macOS kept shows the previous one growing. One guess is a program that watches
directories and stops reading, so that `fseventsd` has to keep its changes. That was not tried,
because it could make a system service grow.

**Decision.** nook does nothing about `fseventsd`. It does not watch directories itself, and it
never stops a process of the system.

## 22. A daemon that dies while it starts a step

Tests: `crates/nook-cli/tests/launch.rs`, on the real `nook`, and those of `launch.rs` and
`run/recovery/groups.rs` in `crates/nook-core/src`. The times were measured by hand on macOS 26.7.4.

The next daemon finds the processes of a step through the recorded process group. The ID of the
group is known only once the process has started, and recording it takes a few milliseconds, or
longer on a slow disk. If a daemon was killed in between, it left a process that nothing knew about.

So the process of a step first runs `nook` itself, as `nook __launch`. It waits for the daemon, and
becomes the command of the step with `exec` once the group is recorded. The two communicate through
a pair of sockets, and until then the process has its end as its standard input. If the daemon is
gone, or the group could not be recorded, the process reads the end of the input and exits. In that
case, the command never ran.

A recorded group therefore does not show that its command ran. For an agent, nook records that
separately, once the command runs. If an agent never ran, the text that you wrote for it goes to the
next one.

The same holds at the other end of a step. If a daemon stops in order, it is the shutdown that ends
the processes, and one that ignores SIGTERM has 5 seconds. The step is over only after that, also if
its leader ended at once. So a daemon that is killed in these seconds leaves an active task, and the
next one looks for the group.

What a daemon leaves when it dies, and what the next one does, is also a model that a program checks in
small sizes, see [formal/tla](../formal/tla/README.md).

**What the command sees of it.** Nothing, on either system. `exec` keeps the process ID, the group,
the session, the terminal with its size and any input that was already typed, the environment, and
the directory. The standard input is replaced, and the sockets close. The signals and their mask are
as after any other start, because the standard library resets them before `exec`. The error for a
command that does not exist is the same, because the process sends the error number to the daemon.

**What `nook` sees of the command.** Not its environment. macOS loads the libraries in
`DYLD_INSERT_LIBRARIES` into each program that it does not protect, and Linux loads those in
`LD_PRELOAD` into each program that is linked dynamically. That would put code of the project into
`nook`. If the setup has yet to build the library, macOS ends `nook` with signal 6, so the setup
could never start. So `nook` waits without any variables, and gets those of the command through the
socket, together with the signal to continue. It is all or nothing: if a part is missing, the
command does not run. If they were passed as arguments, every user of the computer could read them
with `ps`.

**What it costs.** `/usr/bin/true` from its start to its exit, 400 times each, in turn:

| | Median | 90% are faster than |
| --- | --- | --- |
| Started directly | 1.1 ms | 1.2 ms |
| Through `nook`, built for a release | 3.7 ms | 4.0 ms |

These times are from before the environment went through the socket. With the small program of the
unit tests in place of `nook`, 60 variables of 90 bytes made a start less than 0.1 ms slower than
none.

On macOS, each step also waits for one call of `ps`, which reports when its process started. That
took 1.6 ms, and 90% were faster than 1.8 ms, while `/usr/bin/true`, run alternately with it, took
1.2 ms. Linux reads one file in `/proc` instead. The named pipe of
[section 16](#16-what-a-step-leaves-running-258) takes less than 0.1 ms more than one without a
name.

**Why `nook` waits and not the process that `fork` made.** The forked process still has every file
of the daemon open, such as its lock and the sockets of other steps, so nobody would notice when the
daemon dies. It may call only a few functions, and nook could make it wait only with `unsafe` code.
A shell that waits would change variables such as `SHLVL`, and a missing command would show up as an
exit code.

**The program** has to be the daemon's own. While tasks run, an update or a rollback can put another
version in its place, and `brew upgrade` deletes it. An older version cannot wait. On Linux,
`/proc/self/exe` leads to the daemon's file even after that. macOS has no equivalent, so the daemon
keeps a copy of its program, `~/.nook/daemon-nook`. On APFS, a copy takes no space of its own while
the program is there, and it was made in 0.2 ms.

Steps start from the copy only once there is another file, or none, where the program was. The
daemon checks this before each step. It compares the device, the number, and the size of the file,
and the times when it was modified and changed. The number alone would not be enough, because
`cp new-nook ~/bin/nook` writes into the same file. The time of the change is set by the system, so
it also reveals a tool that resets the time of the modification, and a file that is only half
written. Until then, the copy is not started, because macOS checks each new program on its first
start, which can take a second.

The copy is not a hard link. When one name of a file is removed, macOS 26.7.4 sometimes ends, with
signal 9, a program that is starting from another name of the same file at that moment. This was
measured with 8 threads that started `nook` while names of it came and went: 4 of 17,500 starts were
ended with hard links, and none of 38,000 with copies.

The copy is made as `daemon-nook.new` and then renamed, so the copy of an earlier daemon stays until
the new one is complete. That copy can be the last `nook` that is left, and you can start the daemon
from it. The daemon then sees that it is the same file, and leaves it as it is. Making the copy is
the first thing the daemon does, because your login shell and the tasks of an earlier daemon can
take many seconds after that.

If no copy can be made, as on a full disk, the log says so, and the path of `nook` is used. If that
path later has a program that cannot wait, the step fails, and the reason of the task says so. If
the file is already gone when the daemon starts, or has different content after it was copied, the
daemon ends with an error, because no step could start. The next command starts a daemon from the
`nook` that is there by then.

**If something kills the process while it waits,** such as the system when memory is short, the
command never ran. So this counts as an error of the task, not as a failed gate or setup.

**The next daemon stops a group only with proof** that it still belongs to the step. A record can be
old, especially that of a teardown: the teardown can have ended long ago while the worktree stayed,
and another program can have the ID of its group, such as a shell that you opened in the worktree.
So nook records the start time of the process that leads the group of a step, while that process is
still waiting. The start time stays the same after `exec`. The time of the record would not be
enough, because the clock can be set. Any one of these proves the group:

- Its leader has the ID and the start that were recorded.
- One of its processes has the `NOOK_WORKTREE` and the `NOOK_TASK_ID` of the task in its
  environment. No other group gets the ID while a process of the first one is left. macOS hides the
  environment of its own programs, such as `/bin/sh`.
- One of its processes has the pipe open that everything inherits from the step
  ([section 16](#16-what-a-step-leaves-running-258)). When the daemon ends, the terminal of an agent
  hangs up ([section 9](#9-the-daemon-dies-87)). So the agent has often ended when the next daemon
  looks, and only a job that ignores the hangup is left. The pipe proves it, even if macOS hides its
  environment.

**If another process has the ID of the leader,** which its start reveals, the group is certainly
gone. The system reuses the ID only once nothing is left in the group and in the session. So nothing
of the step is running there, and nook does not report anything.

**Without proof either way,** nothing is stopped, and the task lists the processes of the group
under `still ran afterwards`. They are recorded without their start, so the record never makes a
later daemon mistake them for those of the task, even when the worktree is removed. They may need
the temporary files, so those stay until the computer restarts. This happens if the leader has
ended, and what is left hides its environment and has closed the pipe. It also happens if the system
did not say when the leader started. If the system does not answer in time, that is a different
case, see [below](#a-busy-machine-after-a-crash).

**nook asks the same questions before it starts an agent by itself,** for an automatic retry and for
each resume after a usage limit. nook may have failed to stop the last run, or the daemon may have
been killed while it was stopping everything. So nook looks for the last recorded group of the task,
but stops nothing. A group that is proven to be gone does not count, whatever has its ID now. If
there is no proof either way, something may still be running. The start then waits, and
`nook status` says why. After a resume whose agent never ran, nook tries again. A recorded group
alone does not show that the agent ran, because its command may still have been waiting.

**Right before each signal, the group is proven again,** with one new list of the processes. Asking
`lsof` which processes have the pipe open can take seconds, and so does the wait between SIGTERM and
SIGKILL. In the meantime, the group can end, and one of your shells can get its ID. It is enough
that one process that was in the group when it was proven is still in it, with the same ID and
start. If there is none, the group gets no signal, and what runs there is only listed. If the list
fails, there is no signal either, but nook keeps what it knew and tries again.

If a list does not prove a group that was proven before, nook asks all questions again as long as
there is time: the processes may have been replaced by others of the step, which a list on macOS
does not show. A group that is still there when the time is up is listed as belonging to the task,
and is stopped before the worktree is removed.

**A signal can end what proved the group,** such as its leader, and leave a process that ignores
SIGTERM. Before the signal, nook waits for only one proof, so it may not know when that remaining
process started. But an ID that was in use at the time of the signal is not reused within 5 seconds,
so whatever is seen in the group in that time belongs to the step and proves the group. It does not
matter which question found it, or whether the system says when it started.

What counts is the moment right after the list that contained the process, however long the looks at
single processes and the rest of the answer take. From that moment on, the 5 seconds start again, as
they do right before SIGKILL. Once the system has reported the start of a process, that start proves
the group for good. So the list that SIGKILL needs is often enough by itself. That list is made when
the time to end is over, or right after a late SIGTERM.

Until then, nook looks every half second at the groups that got SIGTERM, and asks for the start of
each process that it does not know yet. This begins once all groups have received their SIGTERM, and
keeps them certain if they have more than 5 seconds to end. If the daemon's startup is over before
SIGKILL could be sent, the next look of the same daemon continues in the same way.

What remains is a process that keeps running because nothing else, such as the pipe, proves it. It
is listed without its start. There are three cases:

- SIGTERM ended whatever proved the group, and nook got no new list of what is in it for 5 seconds
  after that, or after the last list that contained one of its processes. Either the system did not
  provide the list, or a daemon that was starting had to record the end of other tasks first.
- The daemon ended between SIGTERM and SIGKILL. The next one knows only what was recorded when the
  step started.
- Whatever proved the group ended by itself before SIGTERM, and there was no time to ask when the
  process started.

**The daemon does this before it opens its socket,** and a command waits 10 seconds for a new
daemon. So everything that the daemon waits for has a common deadline, 8 seconds after its start.
The rest of the time is for the daemon's own work.

| | Until | If nothing hangs |
| --- | --- | --- |
| The login shell | 5 s, then the daemon says so and ends | 10 to 47 ms ([section 4](#4-login-shell-environment-17)) |
| Finding out which groups are still those of the steps | half of what is left | one list and some single questions, see [the times](#a-busy-machine-after-a-crash) |
| Letting them end after SIGTERM | five eighths of what was left | as long as they need |
| SIGKILL, with the lists before and after it | the end | the same |

So a step has almost 5 seconds to end if the login shell is quick, and between 1 and 2 seconds if
the shell uses all of its time. If the processes cannot be listed until then, SIGTERM can come
later, up to the middle of the time for SIGKILL, and what ignores it is killed at once.

`lsof` is asked once for all groups, and only about those that nothing else proves and that have a
process. It gets at most half of the time that its part has left, so if it hangs, there is still
time for other questions. A question about the processes, by contrast, runs until the end, and after
half of the time the same question is asked a second time in parallel. The first good answer counts.
So a question that hangs is asked again, and the answer to one that is only slow is not lost. On a
network drive that does not answer, `lsof` can hang every time. So if it does not answer and another
group is already proven, it is not asked again after half of the time for questions, because the
proven group is waiting for its SIGTERM.

What cannot be proven in this time is not stopped yet, and the daemon
[looks at it again](#a-busy-machine-after-a-crash). If the daemon was so slow that less than 2
seconds are left for all this, it takes 2 seconds, because a slow disk must not be the reason that a
process keeps running.

The daemon's own work has no time limit, for example when it waits for a database that another
program has locked. It must not be left half done. If it takes longer than the command waits, the
command says that a daemon is running and may still be starting, and where its log is. Opening the
socket earlier would not help: a command would only wait for its answer instead, for the same 10
seconds, or see tasks as running that no daemon runs. The command does not wait longer either,
because a person would see nothing happen in that time.

**Git, while it makes the diff for a gate,** has neither the environment nor a leader that is Git.
The leader is a shell that only waits. It ignores the signal that asks the group to end, as a filter
can. Once Git has ended, nook gives the remaining filters 5 seconds, and only then lets the shell
end. If the daemon is gone, the shell stays, so the next daemon can prove the group. Once nook has
begun to stop the group, no other Git process starts in it. Such a process would have missed the
signal, and the stop would wait for it.

**A teardown that was already running** at the crash is looked for too, although its task was over
before the teardown began. It runs again the next time the worktree is removed.

### A busy machine after a crash

Tests: those of `system/left/group.rs`, `run/recovery/unsaid.rs`, and
`service/scheduler/look_again.rs` in `crates/nook-core/src` cover what nook does with the answers.

**On macOS, listing all processes with their arguments is slow while many programs are starting,**
as in builds and tests. Processor load alone has no effect on it. These are median times in seconds
on macOS 26.7.4 with about 900 processes, while the given number of loops started `/usr/bin/true`
again and again:

| | 0 loops | 25 loops | 100 loops |
| --- | --- | --- | --- |
| All processes with their arguments | 0.04 | 0.17 | 1.24 |
| All processes with their environment | 0.05 | 0.22 | 1.6 |
| Only the ID, the group, and the state of all processes | 0.017 | 0.095 | 0.35 |
| `ps -p` with one ID | 0.002 | 0.009 | 0.05 |
| `ps -p` with several IDs | 0.035 | 0.25 | 1.16 |

On a GitHub runner with 3 cores and 25 loops, the first two took up to 2.3 and 3.2 seconds. Linux
reads `/proc`, where this does not happen.

**So nook asks for less.** It lists only the ID, the group, and the state of each process, and
`getsid` says at once whether a process is in the session of the leader of a recorded group. nook
asks `ps` for the start, the arguments, and the environment only for the processes in the group or
the session, and for whatever has the ID of a leader now. It asks about one process per call, with 8
calls in parallel. With several IDs, `ps` reads the arguments of all processes and filters
afterwards. Nothing is lost by this: a process that left the group but not the session is found by
its session, and a reused ID is recognized by the start of the process that has it.

**No answer does not mean that a process ended.** If a process is there and `ps` says nothing about
it, or nook has not looked at it in time, it counts as running. If a process ends after the list was
made, even after `ps` has reported everything about it, it may have started another one. In that
case, the group does not count as empty, and nook lists the processes again. For an agent, whose
jobs can have groups of their own, two empty lists are needed.

**No group waits long for another one.** A build can have hundreds of processes, and at 0.2 seconds
each, 8 at a time, looking at 250 of them takes more than 6 seconds. So the groups take turns. For
each, nook first looks at what can prove it: its leader, and then what was in it when it was proven
before. Before a signal, it looks at nothing else, and stops as soon as each group has its proof.
After 2 seconds without an answer about one process, nook continues without it. When the time is
over, the answers received so far count, and everything else counts as unanswered. The next look
begins with the processes that nook has looked at least often. The proof for a signal is never older
than 5 seconds.

**Only an answer that proves the group adds to what can prove it later.** If `ps` says nothing about
a process that proved the group, nook still knows its start and asks again. The other processes in
the group then get no signal on that basis, and are recorded without their start, so that they are
never mistaken for processes of the task. Only in the first seconds after a signal is
[no other proof needed](#22-a-daemon-that-dies-while-it-starts-a-step).

**If the answer still does not come while the daemon is starting,** the daemon opens its socket and
looks again by itself. It does so at once and then 5 seconds after each look, or without a pause if
it has just sent a signal and does not know its effect yet. A look may take 10 seconds for the
questions, and 20 with the signals. This ends once everything is answered, and after 5 minutes at
the latest. If everything was answered at the start and what was proven has ended, nothing is asked
again.

- **An active task stays active until then.** Nothing is recorded for it, so if the daemon is killed
  in the meantime, the next one finds the same situation. The task keeps its slot, and you can stop
  it. When the answers are there, it becomes
  [what it would have become at the start](resume.md#after-the-daemon-stopped-unexpectedly), and a
  retry starts by itself. After 5 minutes without an answer, a person has to look.
- **You can pull in the meantime.** The daemon is already serving you, so it asks the remote
  [whether a branch that moved was only pulled](security-model.md#what-nook-protects), as after each
  step. It does not ask if the worktree cannot be opened, because then it cannot know whether a
  setting changed, or if something of the task may still be running. In these cases, a person has to
  look. A daemon that is starting does not ask, because you would have to wait for the answer.
- **A teardown** is recorded at the start as something that may still be running, because its files
  can disappear at any moment. If it is proven later, it is stopped. The record stays, and so do the
  temporary files until the computer restarts. Without the start of its leader, such a group is not
  looked at again: the environment of the task would also match its next step. If this daemon ends
  before that, the next one does not look for the group again, because its record says that it was
  left running.
- **The program of [a lead](lead.md)** is looked at again in the same way. If somebody opens that lead
  in the meantime, its earlier program is stopped first, or the lead does not start.
- **If you stop a waiting task,** it ends after the current look or the next one. If it could not be
  determined which of its processes are running, that is recorded, and nook keeps looking at the
  group until the 5 minutes are over, as it does for a teardown.
- **A process that is proven and does not end** is looked at again in the same way, and gets both
  signals each time.
- **What the system refuses permanently** is no reason to look again. On Linux, that is the
  environment and the files of another user's process.
- **No signal is sent without proof,** at any look. What an earlier daemon recorded without a start
  is still never taken to belong to the task. A second look is different: it asks for the group that
  the step recorded, with the start of its leader, as the first one did.

**Before nook starts an agent by itself,** it asks in the same way for up to 5 seconds. If there is no answer, the start waits, and nook tries
again at least once a minute for as long as the start is planned.

**The log of the daemon** records how long each of these questions took if that was a second or
more, and whether it was given up.
