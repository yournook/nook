# Review of the corrections of #740 (`claude/nook-solo-work-gwcnlc`)

Reviewed at 8c06b511.

**Verdict: it can go in after corrections.** First 1 and 2: nook still merges what a person wrote without a hold, and it now merges a green task that lacks a file of the agent. Then 3 and 4. The corrections between the agent, the commit, the gates, and an update hold up.

"Ran" means a test that I wrote and did not push.

## Findings

**1. What somebody writes while nook waits around a setup is merged without a hold.** `run/task_run.rs:651`, `run/worktree/prepare.rs:108`. Ran both.
nook compares, waits, runs the setup, and then records whatever is there as the work of the setup.
- *A recheck:* `look_before` waits for the project lock after the comparison. Steps: a gate fails, and the setup has to run again because nook removed build output. Recheck while something else has the lock, write `new`, release the lock. The gate refuses, and nothing is held. Retry: Passed, `new` is in the commit, no hold.
- *A retry with two setups:* if the recorded setup fails, nook waits for the start of a stopped project before it tries the current one. Steps: stop the project during the first setup, edit the tracked `code`, write `new`, start the project. Passed, both are in the commit, no hold. This can last hours.

`docs/task-model.md` ("before the setup and the agent, also if the run waited") says otherwise.
Proposal: compare directly before each setup, after every wait, and record after each. With a second comparison after `look_before`, the recheck was held, and the tests in `between_steps.rs` passed.

**2. A file of the agent named `._*` or `.DS_Store` is missing from the commit, and the gates pass with it.** `repository/prepared/made.rs:210`, `repository/task_git.rs:333`. Ran.
Steps: the agent writes `._needed`, and a gate reads it. The task is Passed without a hold, and the commit lacks the file, so nook merges something that the gates did not check. After `git mv code ._code`, the commit has only the deletion. By reading: no signal says so, and a drop deletes the file without a word. Before this change, it was committed.
Proposal: leave out only what macOS can have written, by the first bytes of the file (AppleDouble begins with `00 05 16 07`). At least add a signal.

**3. What somebody writes while a gate runs is not held once the next agent touches the file.** `run/by_hand/files.rs:187`. Ran.
Steps: write `new` while a gate runs, then retry. If the agent leaves it alone, the task is held. After `echo line >> new`, `chmod +x new`, or `mv new d/new` by the agent, it is not, and the text of the person is merged. The same edit between two steps always holds the task. The documents say "just as it was then", but not that the rest is merged.
Proposal: hold the task when an agent is about to start and `by_gates` is not empty.

**4. A release covers files that nobody was shown.** `files.rs:69`, `service/scheduler/hold_merge.rs`. Ran.
Steps: write `new`, retry (held for `new`), write `newer`, retry (Passed, both are in the commit). Release with `shown: [new]`: nothing holds the task, and nobody was told about `newer`. This is finding 5 of the last review again, through the correction of finding 9.
Proposal: go on comparing while the task is held, unless the reason is that nook could not look. Or add a reason "not compared since".

**5. An old `shown` releases a new edit of the same file.** `by_nook.rs`, `change_merge_holds`. Ran.
Steps: two clients show `Files [new]`, one releases it, somebody edits `new` again, and the task is held for an equal reason. The other client releases that too.
Proposal: release by the number of the event of each hold.

**6. `shown: None` is an unsafe default.** `protocol.rs:402` and `:668`. Read.
It also releases what came a moment ago, and no released client needs it. A lead can send it too, and the command that the person agrees to (`nook task hold-merge 1 --release`) names no reasons.
Proposal: require the field, and name the reasons in the question.

**7. No test fails without the comparison before the setup of a recheck.** `task_run.rs:651`. Ran.
The test named for it has no setup in its settings, and the comparison before the gate finds the edit instead.

**8. "Nothing can get between the two" is not quite so.** `run/commit.rs`, `commit`; HANDOVER.md. Ran on the functions.
An edit that is staged and then taken back before the comparison is in the commit, and not reported. The window is short.
Proposal: compare the staged tree.

## Checked and found right

- **Tests that bite:** I took out the comparisons before a gate and for a commit, and the records after a gate, a commit, and an update. Tests failed each time. Without the comparison before an update none did, but the one after it finds the same.
- **No false hold** for a sparse checkout, `eol=crlf`, a clean filter, links, renames, or a released commit that later runs find again.
- **Directories** named `._dir` or `.DS_Store` are committed.
- **Cost:** 20,000 files, debug build: 0.8 s at first, 0.3 s to compare, 0.55 s after a commit, 4 MB kept. This fits the author's table.
- **A look that takes over a minute** holds the task and hangs nothing (read only).
- 134 related tests of `nook-core` and all 265 unit tests of `nook-protocol` pass.

## Not looked at

The real GitHub, macOS, network disks, the Lean proofs, the apps, clippy, the whole test suite, and, beyond the existing tests, submodules and a daemon killed between two steps.
