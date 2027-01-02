# Review: bring the base branch in when a pull request has to be up to date (#734)

Branch `origin/claude/nook-repository-work-yv6xyz`. "Ran": I saw it in a small test with the author's fixture. "Read": only read.

## Verdict

**It can go in after corrections, not as it is.** The normal way works, but findings 1 to 4 have to be corrected first.

## Findings, worst first

`bring_in_base.rs` is in `crates/nook-core/src/service/scheduler/follow/`, `up_to_date.rs` in `crates/nook-protocol/src/pull_request/`.

**1. An agent can get a commit into a pull request that a person approved.** `bring_in_base.rs:181`. Ran.
nook believes whatever the clone reaches as `origin`, and agents can write those settings. Steps: task 1 is approved and behind. `core.sshCommand` of the clone is changed, as the agent of task 2 could do, so that fetches reach another repository. The next round merged a commit that GitHub never had. Task 1 was Passed, "a person approved the same changes before", and was pushed. No signal shows the commit, because it counts as the base. nook would not merge this by itself (`Wait::OtherChanges`, read), but a person would.
*Proposal:* merge only the commit that the API names, as in `PullRequestStatus::base_commit`.

**2. A broken base branch fails all waiting tasks, one after another, and `U` cannot repair them.** `up_to_date.rs:128`, `docs/task-model.md:152-154`. Ran.
Two tasks are Passed and behind, and somebody merges what breaks a gate. Round 1: task 1 Failed. Round 2: task 2 Failed. After `main` is repaired, nothing happens. `nook task update 1` is refused, because it needs Passed, and a recheck fails on the same merge. Only an agent or a commit by hand helps. The document promises `U` "if it failed before".
*Proposal:* allow the update after such a failure. After a failed gate, wait with the other tasks until the base branch moves.

**3. The failed gate starts an agent.** `docs/task-model.md:145`, `:152`. Ran up to the planned retry.
With `[retry]`, which `nook init` writes with `max = 1`, the task gets `next_start = AutoRetry` and does not need the person. So an agent changes work that had passed, perhaps because of a fault in `main`, and what passes is pushed (read). The document says "No agent runs".
*Proposal:* no automatic retry after a run that only brought the base branch in.

**4. Nothing limits the repetitions.** `bring_in_base.rs:129`. Ran.
If the base branch moves during each run of the gates, nook begins again before each push: 7 merges, no push. With a gate that has `on_fail = "review"`, a person approved three times, and each time nook merged and asked again instead of pushing. After a push, GitHub's checks and their minutes repeat in the same way (read).
*Proposal:* push what a person just approved, push after one repetition, and ask the person after some rounds.

**5. A stop of the daemon is recorded as a failure.** `bring_in_base.rs:68`, `:257`. Ran.
If the daemon stops while GitHub is asked for the rule, the task gets `base_failed`: "the daemon is stopping and accepts no new processes". An uncommitted edit in the worktree does the same, and the failure stays after the edit is gone.
*Proposal:* treat both as passing.

**6. One pull request can hold up the others for ever, and nobody is told.** `up_to_date.rs:92`, `:157`.
Task 1 got the base branch, and one of its checks never ends. Task 1 needs nobody, and task 2 stays "after task 1" (ran). A merge by nook that fails again and again (`Wait::NotDone`) also keeps the others waiting (read).
*Proposal:* give up the turn after some hours, or tell the person.

**7. The pause after a refusal of GitHub is ignored.** `follow.rs:225`. Ran.
With "API rate limit exceeded", 5 rounds asked for the rule 5 times. A task without a free slot also asks GitHub each minute and writes a new merge commit each time (read).
*Proposal:* skip the step during a pause, and look for a slot first.

**8. It cannot be turned off.** `docs/task-model.md:190`. Ran.
With `take_in_base = false`, "nook then merges nothing in". The fixture has this setting, and nook merges.
*Proposal:* obey it, or correct the text.

**9. HANDOVER.md is wrong.** A moved line does not ask again (`are_known` ignores lines, as the document says), and "What I ran" is only the word `RESULTS`.

**10. A missing test.** Without `has_base_as_commit()` in `run/check.rs:233`, no unit test of `nook-core` fails for it. So no test protects that an approval stays only for this kind of update.

## Contradictions with `start-from-the-newest-base` (read)

- **Whom nook asks:** there, nobody is asked if the settings of `origin` changed while an agent works, and the project stops. Here, `origin` is always asked (finding 1).
- **No connection:** here, a lost `ls-remote` is `NoAnswer`. There, it moved to `repository/remote.rs` and is an ordinary error. With that version, each lost connection becomes `base_failed`.
- **`take_in_base = false`:** there, the base branch is not asked for before a start. Here it is asked for and merged.
- **Git conflicts:** `pulled.rs`, `subscription.rs`, and four language files.

## Checked and found right

- Only `ways.jsonl` conflicts with `main`. The merge builds, and the tests of this feature and of the causes pass once that file is written again.
- The author's tests of this feature and those of `nook-protocol` pass. In `follow`, one in `away.rs` fails, probably because I am root here.
- Without `has_base_to_push` in `push.rs`, or without the check for a new queue, a test fails.
- The gates saw what is pushed, also if the newest commit cannot be brought in.
- New signals and gates that did not pass ask again. A conflict, a queue, and a killed daemon are handled as described.

## Not looked at

The real GitHub, a fork as `origin`, renamed branches, `gui/`, translations, Lean, clippy, and the tests of the command line. Most integration tests of `nook-core` did not run.
