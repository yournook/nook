# Review of claude/nook-independent-work-snz3ex (4e875090)

## Verdict

**After corrections.** Both faults are real, and both corrections work. But the first can now keep a daemon from ever stopping (finding 1), and the rule of the second is missing in another place where nook starts something by itself (finding 2).

## Findings

### 1. A daemon that stops can wait for ever (new)

`run/step.rs:244` with `run/task_run/move_branch.rs:97`. **Ran it.**

`move_branch` holds `not_cut_off()` while Git writes a merge with the base branch. The shutdown waits for that guard without a limit before it signals anything.

1. A process of that step cannot be killed, because it hangs on a dead network disk or belongs to another user.
2. The daemon gets SIGTERM.
3. Git ends, or its 10 minutes are over. `Supervisor::stop` fails after 10 seconds.
4. Before, the step returned `GoesOn` and the guard went. Now the step waits in `left_to_shutdown`, which never completes here, and the shutdown waits for the step.

No other agent or gate gets a signal, and the daemon keeps its lock. From reading, the same happens if the processes cannot be listed, such as when `ps` hangs on macOS.

My test ran a step under the guard with a process that nook may not signal. The shutdown had not ended after 45 seconds. Without the correction, it ended after 21.5. The 5 seconds after which the daemon gives up (HANDOVER.md) begin only after the shutdown.

Proposal: let `stop` say whether it left the group to the shutdown, and wait only then. While the guard is held, `stop` always ends the group itself.

### 2. nook still starts a teardown by itself beside an old one

`service/scheduler/follow.rs:266` (`close_merged`). **Ran it.** Older than this change, but the same fault.

1. A person cleans a passed task with a pull request, and the daemon is killed during the teardown.
2. The next daemon gets no answer in time, and records that the teardown may still run.
3. The pull request is merged. nook closes the task and runs the teardown again beside the first.

My test recorded a live group, as the author's does, and merged. The new teardown ran while the old one was alive. `wait_until_over` knows only the runs of this daemon.

Proposal: ask `ensure_over` if nobody asked for the close, and try again later.

### 3. An update refused for a moment is refused for good

`service/scheduler/push.rs:210`. **Ran it.**

The daemon goes on looking at such a teardown for up to 5 minutes, and stops it if it can. But `leave_to_user` records the refusal at once, with `tries_again: false`. In my test, the old group ended right after that, and five more rounds did not update the task. The documents say that a person has to act, but the cause is often gone in seconds.

Proposal: record nothing while the group may run, and look again in the next round.

### 4. The daemon test never reaches the next daemon's part

`nook-cli/tests/recovery.rs:389`. **Ran it.**

It waits for the Error before it kills the daemon. With the correction, the Error comes only once the group is gone, so the second daemon has nothing to end. It does fail without the correction, but its name and comment are wrong.

I killed the daemon one second after SIGTERM instead. The task was still Running, and the next daemon ended the group and recorded "the daemon was stopped". So the code is right. Use that order.

### 5. Where Restart.tla is not the code

From reading, except where noted.

- **nook closing a task by itself** is missing, and `Beside` ignores teardowns. So the README's "nook starts nothing by itself beside it" is too much. I added the step and a rule: TLC breaks it after 42 states.
- **`StopGroup`** cannot fail, and `not_cut_off` is missing, so finding 1 is invisible.
- **`SettleTask` (line 560):** a stop of the daemon prevents every retry. `left.rs` retries an agent that had failed before it. With that corrected, the rules still held (1 task, 2 runs, 2 crashes).
- **`Settle`** never has a group that may still run but cannot be proven. The code does.
- **`RecordLeft`** gives up teardowns that the code goes on looking at.
- **`RemoveWorktree`** ends everything of the task. `stop_left` ends only what is recorded and proven.
- **`Look`** stops groups in one step, so no crash comes between its SIGTERM and SIGKILL.

### 6. ci.sh does not name all modelled code

`formal/tla/ci.sh:8`. **Ran it.** Changes of `run/git_step.rs`, `run/task_run/move_branch.rs`, `records/task_left/remove.rs`, and `clean.rs`, `follow.rs`, `check_again.rs` in `scheduler/` start nothing. Add them.

## Checked and found right

- The three new tests pass, and fail without the corrections.
- `check.sh` finds all four faults, with the state counts of HANDOVER.md, in 4:40 on 4 cores beside a build.
- A stop by a person or the time limit during a shutdown: no other deadlock (read).
- `update_unasked` may block and holds no lock. Automatic retries ask `ensure_over` already.
- The job runs for main, pull requests, and the merge queue, and is not required on GitHub. Its download is checked before use, and mine has the same SHA-256.
- The tests of nook-core and nook-cli pass on Linux, except the 21 that need `ssh`, which was missing here.

## Not looked at

- macOS, except by reading, and the job on GitHub.
- A SHA-256 published by TLA+: no access.
