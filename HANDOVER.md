# Handover: what a dying daemon and a teardown must not break

This is the third version. The first two were about the TLA+ model and the faults that it found. This one adds the two things that were decided after that, A and B, and the build output (C).

## What changed

**A. What changes in a worktree while nook closes its task is kept.** After the teardown, nook compares the worktree with what it recorded before. If files differ that Git does not ignore, they go into a commit at `refs/nook/kept/<task>/<12 characters of the commit>`. The output of the command, the history, the terminal UI, and the app say where it is and how to look at it, in five languages. Then the worktree goes. If the commit cannot be made, the worktree stays, with the reason. The code is `run/worktree/late.rs`.

**B. A queued task waits for the end of an earlier teardown that may still run.** There is a new reason in `hold.rs`: "its last teardown may still run, in process group N". nook looks every 10 seconds, outside of the transaction, and the task starts by itself once the teardown is over. `nook status` and the apps show the reason.

**C. nook leaves the build output of a worktree alone** while a teardown may still run there (`reclaim.rs`).

**The model** has both A and B. `LooksAgain` is gone. In its place are two corrections, `KeepsChanges` and `QueueLooks`, and TLC finds each fault again without them. So no rule in the README is one that nook breaks anymore.

## Decisions

- **The kept commit is not on the branch of the task.** A retry would start from what a teardown left of the files, and the branch may be merged or pushed already.
- **Git does not push `refs/nook/kept` by itself,** only with `--mirror` or if somebody names it. nook never deletes anything there, so these commits add up until a person deletes them.
- **Every difference counts, also a deleted file.** nook cannot tell a person's change from the teardown's. So a teardown that changes tracked files on purpose makes such a commit each time. The exception is a teardown that deletes the whole worktree: then there is nothing to keep.
- **The commit can contain a file that nook copied into the worktree, such as `.env`,** if somebody changed it since. It stays in the local repository. docs/security-model.md says so.
- **nook looks twice:** right after the teardown, and again once the worktree was moved away and only its deletion is left. Nothing is kept twice. What can still be lost is in docs/task-model.md, "What changes while a task is closed". The second look is left out if the worktree has submodules.
- **Only a teardown holds a queued task back.** A conversation is not held, and a person's retry with a free slot still starts at once, as before.
- **A teardown that nobody has looked at yet counts as still running.** So there is no gap between the look and the transaction.
- **A teardown that never ends holds its task for ever.** The reason names the process group, so that a person can end it.
- **C asks for the last process group of the task,** so it also leaves the output alone beside an agent that could not be stopped.
- **The protocol only grows:** the event `ChangesKept`, the message `teardowns_left`, and the field `teardown_group` of a turn. No version was raised.

## What was checked with TLC

| Tasks | Group IDs | Runs of each | Stops or crashes | Changes by a person | Different states |
| --- | --- | --- | --- | --- | --- |
| 1 | 2 | 3 | 1 | 1 | 2,599,462 |
| 1 | 2 | 2 | 2 | 1 | 2,621,582 |
| 2 | 2 | 1 | 1 | 0 | 12,633,188 |
| 1, that each run and stop ends | 2 | 2 | 1 | 0 | 276,026 |
| 1, with survivors of SIGKILL and the merge | 2 | 2 | 1 | 0 | 563,407 |
| 1, the same, that each run and stop ends | 2 | 1 | 1 | 0 | 97,783 |

No rule is broken in these sizes. TLC finds all eight faults again without their corrections; #580 (`LaunchWaits`) after 6 states. This is no proof: a person wrote the model from the code, and the sizes are small.

## What I ran

On Linux x86-64, 4 cores. As root, except where it says "normal user".

| What | Result |
| --- | --- |
| `cargo fmt --all --check`, clippy for the workspace | Clean |
| nook-core, library | 2402 pass, 14 fail. Three were my own, in expected texts, and are corrected and pass. The other 11 need a normal user, and pass as one |
| nook-core, `--test all` | 275 pass |
| nook-cli, program and `--test all` | 772 pass, 41 fail. See below: each of them passes now |
| End-to-end cases, `e2e_script -- --include-ignored` | 5 pass |
| nook-protocol, nook-tui, nook-client, nook-words, nook-test-support | Pass. One test of nook-client needs a normal user, and passes as one. One of nook-words found a fault in my Japanese text, which is corrected |
| `gui/` without `nook-app`: tests, clippy, fmt | Pass. Two tests of nook-app-link need a normal user, and pass as one |
| `formal/tla/check.sh` | Passes |

The 41 of nook-cli: this container had no `ssh` and no `sshd`, which most of them need. After I had installed both, they pass. Three need a normal user, and pass as one. Two, `recovery::a_killed_daemon_leaves_its_running_task_to_the_next_one` and `leftovers::the_next_daemon_removes_what_a_task_left_whose_daemon_was_killed`, failed once while the computer also built and checked the model, and passed in the next run of the same program.

**Each new rule has a test that fails without it.** I took out, one by one: the kept commit, the second look, the comparison that keeps nothing twice, the hold of a queued task, the look from time to time, and the look of C. For the look from time to time, no test failed at first. I corrected that test. It then failed in 3 of 3 runs without the rule, and passed in 3 of 3 with it.

## What is missing

- On macOS nothing was run, and `nook-app` was not built.
- The job "TLA+" has not run on GitHub.
- The commits of this part have the author that this computer is set up with, `Claude`. Those of the session before have the author of `origin/main`.
- Git that the daemon starts outside of a step is in no process group. After a crash it goes on until it ends by itself. This is from reading.
- The README of the model lists what is not in it.

## Look at this first

1. `run/worktree/late.rs`, and `tear_down` in `run/worktree/teardown.rs`, which calls it. Here a mistake loses somebody's work.
2. `next_to_start` and `hold_of_teardown` in `records/store.rs`, with `look_for_queue` in `service/scheduler/room.rs`.
3. In `Restart.tla`: `RemoveWorktree`, `Queue`, `StartQueued`, and `Begin`, against that code.
