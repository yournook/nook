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
