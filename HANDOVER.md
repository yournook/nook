# Handover: corrections of the terminal of a person (#713)

The branch starts from `claude/nook-solo-work-rhl7tu`, whose last three commits hold most of the
corrections. I compared them with the two reviews, read them, ran them, and did what was left. T6
and `gui/apps/ios` are untouched.

## Each finding

Paths without a crate are in `crates/nook-core/src`; `sched/` is `service/scheduler/`.

| Finding | Where | Test |
|---|---|---|
| T1, E2, E4: when a terminal is in use | `run/shell/programs.rs`, one rule | `run/shell/programs/tests.rs`, `sched/open_terminal/tests/in_use.rs` |
| T1: a lead never ends one | `Shell::ensure_unused`, `Shell::busy`, `sched/restart.rs`, `hello` | `sched/open_terminal/tests/lead.rs` sends each sample of the protocol as a lead, so a new request is in it |
| T2, T3, T4, E6: devices | `Scheduler::close_terminals_of_devices`, `gui/crates/link`, the dialog in `gui/apps/desktop/src/screens/devices.rs` | `sched/open_terminal/tests/devices.rs`, `gui/crates/link/src/tests/revoking.rs` |
| T5, T7: link, size, documents | `run/terminal.rs` (`Recording::create`, `cut`) | `run/terminal/tests.rs` |
| E1: after a failed setup | `Task::why_no_terminal`, `no_worktree` | `task/possible/tests.rs`, `sched/open_terminal/tests.rs` |
| E3: killed daemon | `run/recovery/terminal.rs`, `~/.nook/terminals/<group>.json` | its tests, and `crates/nook-cli/tests/terminal.rs` with a real `kill -9` |
| E5: paste and leave | `Keyboard`, `pass_on` | `service/connection/tests.rs` |
| E7: names of programs | `Error::TerminalInUse`, `describe_now` | `sched/next_start/tests.rs`, `open_terminal/tests.rs` in nook-protocol |
| E8: update of a passed task | `update_unasked` in `sched/push.rs` | `sched/follow/tests/earlier.rs` |
| E9: removal of a project | `hold_terminals` in `sched/project.rs` | `in_use.rs` |
| E10: leaving wakes | `wake_when_left` | `in_use.rs` |
| E11: two lost messages | `Below` in `crates/nook-cli/src/session.rs`, `nook-tui/src/console.rs` | one each |
| E12: rules without a test | `run/seats/tests.rs`, `in_use.rs` | |

## What this session added

- **A shell that the profile starts** (`fish` in `.bash_profile`, without `exec`) counted as in use for
  ever, even at its prompt. It now counts like the first one.
- Tests for what the daemon says about a task without a worktree, which had none.
- Two errors of clippy.
- The tests in `run/shell/programs/tests.rs` ended each process that the list of a session names. With
  a mutant in that list, that is every process of the user: here it ended the whole run of
  cargo-mutants, and it would have ended a runner of CI or a Mac. They now ask about each one first.
- Tests for what only the mutants showed: a process that runs right now, a text that the terminal has
  no room for yet, a restart that only a lead plans, a shell that ends while somebody looks at it, and
  why a recording cannot be created.
- `hello` itself asks whether a person or a lead is there, and only for a client with another protocol.
- The documents say what can still end a terminal for a lead, and that `ctrl+c` waits behind what was
  typed before it while the profile runs.

## Decisions

- **`nook daemon stop` of a lead is not refused.** It is a signal and no request, which the security
  model said already for other things. It is now said beside the promise about leads.
- **A merge can end an idle terminal, also if a lead asked for it.** nook closes a task because GitHub
  says that it is merged, and cannot tell who merged it. A terminal in use stays.
- **While the profile runs, the first thing typed waits for its end, 3 seconds at most.** Otherwise
  nothing tells its programs from those of the person.
- **What a profile starts only after the first command** (such as a helper that a prompt starts again)
  counts as a program of the person: if in doubt, it is in use.
- **A new terminal needs its record.** If that cannot be written, no terminal opens.
- **The end of a conversation closes no terminal that is open,** because a lead can have ended it.

## To try on a Mac

Nothing of this ran on macOS. What differs there:

- **The tests first:** `cargo test -p nook-core --lib --locked -- run::shell run::recovery::terminal
  open_terminal` and `cargo test -p nook-cli --test all --locked terminal`.
- **What the terminal says:** `tcgetattr` and `tcgetpgrp` ask the end of nook, `FIONREAD` the end of
  the shell. In `zsh`, open a terminal, leave it at its prompt, and drop the task: it goes. Then do
  the same with `while :; do :; done` running: nook refuses and names `zsh`.
- **A shell without a line editor:** nook asks `ps -o state=,time= -p <id>` twice. `/bin/sh` on macOS
  edits lines, so try it with `SHELL=/bin/dash`.
- **A real profile:** one with a prompt such as powerlevel10k, whose helper must not count.
- **A killed daemon:** run `nohup sleep 1000 &` in a terminal, leave, `kill -9` the daemon, and start
  it again: `sleep` has to be gone.
- **`gui/apps/desktop`** was changed and not even compiled: the two new texts in
  `screens/devices.rs`, and turning devices off while a phone has a terminal open.

## What to look at first

1. `crates/nook-core/src/run/shell/programs.rs`: when a terminal is in use. Everything else trusts it.
2. `Terminals::hold` and `Shell::ensure_unused` in `run/shell.rs`, and `StartedBy` in `sched/clean.rs`,
   `sched/project.rs`, and `sched/restart.rs`: who may end one.
3. `run_shell` in `sched/open_terminal.rs`: what opens while devices are removed.

## Known and left

- A device whose connection is cut in the very moment in which it asks for a terminal: if the daemon
  reads that request only after the one that closes its terminals, a shell opens. It is in
  `open_terminals`, and the next removal or switch closes it. The README of `gui/crates/link` says
  already that what was passed on before still counts.

## What ran

On Linux x86-64 with Git 2.43, in a container with 4 cores. "As a user" means a normal user, not root.

- `cargo fmt --all --check`, here and in `gui`: nothing to change.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: no warning. In `gui`, the same
  with `--exclude nook-app`: no warning.
- `gui` without `nook-app`, as root: 168 of 170 tests passed. The other two need a directory that
  cannot be written, which root always can; as a user, all 45 tests of their crate passed.
- At `4ce5dbf3`, the last commit with code, as a user: `cargo nextest run --workspace`, 6150 of 6151
  tests passed, and the end-to-end cases (`e2e_script -- --include-ignored`) passed, 30 of 30.
- The one that failed is
  `merge_by_itself::without_a_connection_a_round_looks_at_the_base_branch_for_one_task_only`. It fails
  here every time, also at `a6dfef9a`, before all corrections (4 of 4 runs). I did not look for the
  cause. In the run of cargo-mutants, it counts as a test that fails without a mutant.
- cargo-mutants with `scripts/mutants.py`, for all lines since `a6dfef9a`, at `4ce5dbf3`: 249 mutants,
  196 caught, none missed, 50 do not compile, and 3 are only for macOS and were not tried. Two of
  these are in `list` in `system/supervisor.rs`.
- Two tests failed once each while the computer had far too much to do:
  `daemon::a_killed_daemon_leaves_no_stale_lock` and
  `status::the_tasks_of_each_release_are_the_same_after_an_update`. Both passed in the full run, and
  8 more times in a row. I changed neither.

## What is missing

- Nothing ran on macOS, and `nook-app` was not compiled.
- T6 and `gui/apps/ios`, as agreed.
