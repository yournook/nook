# Review of claude/nook-independent-work-snz3ex (4e875090)

## Verdict

**After corrections.** Both faults are real and both corrections do what they say. But the first one can now keep a daemon from ever stopping (finding 1). The second rule is missing in another place that nook starts by itself (finding 2).

## Findings

### 1. A daemon that stops can wait for ever (new with this change)

`run/step.rs:244`, with `run/task_run/move_branch.rs:97`. **Ran it.**

`move_branch` holds `not_cut_off()` while Git writes a merge with the base branch. `shutdown_after` waits for that guard without a limit, before it signals anything.

1. Git moves the branch. A process of the step cannot be killed: it hangs on a dead network disk, or belongs to another user.
2. The daemon gets SIGTERM, so `is_stopping()` is true.
3. Git's leader ends, or the 10 minutes are over. `Supervisor::stop` fails after its 10 seconds.
4. Before, the step returned `GoesOn`, the guard went, and the shutdown went on. Now the step waits in `left_to_shutdown`, which "never completes" in this case. The guard stays, and the shutdown waits for the step.

No other agent or gate gets a signal, and the daemon keeps its lock. The same follows from reading if the processes cannot be listed (on macOS, `ps` that fails or hangs).

My test ran a step under the guard with a process that nook may not signal. With the change, the shutdown had not ended after 45 seconds. Without it, the step ended after 11.5 seconds and the shutdown after 21.5. HANDOVER.md says that the daemon "gives up after its 5 seconds as before"; that limit comes only after the shutdown.

Proposal: wait only if `stopped.is_ok()`. A group that `stop` left to the shutdown returns `Ok`, so the correction keeps its effect. Add a test with the guard.

### 2. nook still starts a teardown by itself beside an old one

`service/scheduler/follow.rs:266` (`close_merged`, called by each round). **Ran it.** The fault is older than the change, but it is the one that the change says it corrects.

1. A person cleans a passed task with a pull request. The daemon is killed during the teardown.
2. The next daemon gets no answer in time and records that the teardown may still run.
3. The pull request is merged. nook closes the task by itself and runs the teardown again beside the first.

My test recorded a live group for the task, as the author's does, and merged. The new teardown ran while the old one was alive, and the task became Merged. `wait_until_over` knows only the runs of this daemon.

Proposal: ask `ensure_over` there for a close that nobody asked for, and try again later, as for other closes that fail.

### 3. An update refused for a moment is refused for good

`service/scheduler/push.rs:210`. **Ran it.**

The next daemon goes on looking at such a teardown for up to 5 minutes and stops it if it can (`unsaid.others`). If the merge is seen in that time, `leave_to_user` records a failure with `tries_again: false`. In my test the old group ended right after that, and five further rounds did not update the task. The card goes on saying that the group "may still run". The documents admit that a person has to act, but the cause is often gone in seconds.

Proposal: leave the task alone while the group may run, and look again in the next round.

### 4. The daemon test does not test the next daemon

`nook-cli/tests/recovery.rs:389`. **Ran it.**

It waits for the Error and then kills the daemon. With the correction, the Error comes only once the group is gone, so the second daemon finds nothing to end. The test does fail without the correction, but its name and comment describe something that never happens in it.

I killed the daemon one second after SIGTERM instead. The task was still Running, and the next daemon ended the group and recorded "the daemon was stopped". So the code is right. Proposal: use that order.

### 5. Where Restart.tla is not the code

From reading, except where it says otherwise.

- **Closing by itself is missing.** `Close` is only a person's step, and `Beside` leaves teardowns out, so no rule can see finding 2. I added such a step and a rule: TLC breaks it after 42 states. README.md says "nook starts nothing by itself beside it", which is too much.
- **`StopGroup` cannot fail, and the guard of `not_cut_off` is missing.** So it cannot see finding 1. The README leaves out processes that survive SIGKILL, but does not say that the shutdown can hang.
- **`SettleTask`, line 560:** a kept stop always prevents a retry. In `left.rs:232`, an agent that had failed by itself before the *daemon* stopped is retried, and a test there says so. With that corrected, the rules still held (1 task, 2 runs, 2 crashes).
- **`Settle` always passes `FALSE` for `stillRuns`.** In the code, a group that is there but cannot be proven is settled at the start, with "may still run".
- **`RecordLeft` gives up teardowns.** The code goes on looking and stops them, see finding 3.
- **`RemoveWorktree` ends everything of the task.** `stop_left` ends only what is recorded and proven.
- **`Look` stops groups in one step.** A second crash between SIGTERM and SIGKILL of the recovery is not there.

### 6. ci.sh does not name all of the modelled code

`formal/tla/ci.sh:8`. **Ran it.** Changes of `run/git_step.rs`, `run/task_run/move_branch.rs`, `records/task_left/remove.rs`, and `scheduler/clean.rs`, `follow.rs`, `check_again.rs` start nothing, so nobody is told to compare. Add them.

## Checked and found right

- Without the corrections, the three new tests fail. With them, they pass.
- `check.sh` finds all four faults again (5, 9, 12, and 40 states), and the state counts are those of HANDOVER.md. It took 4:40 on 4 cores, beside a build.
- A stop by a person or the time limit at the same moment as a shutdown: no deadlock outside of finding 1 (read). The terminal is still read during the new wait. A blocked teardown does not hold up the exit, because the runtime is shut down in the background.
- `update_unasked` runs where it may block, and holds no lock while it asks. Automatic retries and resumes ask `ensure_over` already.
- The job: push to main, pull requests, and the merge queue. It is not required: GitHub names only "Check (ubuntu-latest)", "Lean", and "Mutants". The download is checked before use, and my download has the same SHA-256. An unknown base commit runs the check. "Lean" skips changes in `formal/tla` only.

## Not looked at

- macOS, except by reading.
- The job on GitHub.
- The SHA-256 against one that TLA+ publishes: I had no access.
- Whether the complete test suites pass: they were still running at this version.
