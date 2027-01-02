# Review of #740: nook merges a passed task by itself

Reviewed at 745a5071, mainly the corrections b7a102fe and 745a5071.

**Verdict: it can go in after corrections.** Findings 1 and 2 have to be corrected first: nook can merge what somebody wrote by hand, and nobody can press the hold that the documents promise. Finding 3 should be, because it blames a person for what nook did. The merge itself (asking again, lost answers, queue, restart) held up.

"Ran" means a test that I wrote and did not push.

## Findings

**1. What is written between the end of the agent and the commit of nook is merged as the work of the agent.** `run/agent.rs:229`, `run/task_run.rs:382`. Ran.
The files are recorded when the agent ends, but nook commits what is there later, and compares the two only if a gate cannot run. Before the commit, nook reads all changed files (up to 60 s) and waits for the project lock, so the gap can be long.
Steps: the agent ends while another process has the project lock; write `by_hand` into the worktree once `files-1.left` is new; release the lock. The task is Passed, its commit has `by_hand`, and nothing holds it. `docs/security-model.md:290` says that nook notices changes between the steps.
Proposal: compare the tree that is about to be committed with what the agent left, and hold the task if they differ.

**2. No client can hold or release a task.** `protocol.rs:396`, `run/lead.rs:42`, `docs/task-model.md:280`. Ran the CLI, and searched the other clients.
`Request::HoldMerge` exists, but no command, key, or button sends it: `nook task hold-merge 1` is an "unrecognized subcommand", although a lead is told to ask before it. Nor does a client show why a task is held, or `TasksNotMerged`, although line 313 says that they hear why. With both settings on, a person can only stop the project or turn the setting off.
Proposal: add the command and the reason to this change, or refuse the setting until they are there.

**3. An interrupted gate holds a task back for changes that nobody made.** `run/check.rs:173`. Ran.
The comparison is with the files after the *agent*, but nook and the gates have changed them since. Each of these, followed by a stop of the task during the first gate, records "somebody changed the files":
- nook took in the base branch: it names `theirs`, a file from GitHub. This will be the common case.
- The gate itself wrote a file that is not ignored: it names `out.tmp`.
- The agent left a merge that nook then committed: "unfinished merge".
- The worktree had a `.DS_Store`, which nook then committed: it names that.

Without any of them, nothing is held. The hold stays after a recheck that passes. A gate that cannot start takes the same path (read only).
Proposal: record the files again after each commit and move by nook, and after each gate. Compare before a gate starts, not after one was cut off.

**4. Files named `._*` and `.DS_Store` are merged, whoever wrote them.** `repository/task_git/now.rs:36` and `:54`. Ran.
Steps: an agent fails; write any text into `._settings.toml`; retry. The file is in the commit, and nothing holds the task. The documents say that such files hold nothing, but not that they get into the merge.
Proposal: keep untracked ones out of the commit too. Or ignore only `.DS_Store` and a `._name` that has a `name` beside it and begins with the AppleDouble number.

**5. Only the first reason is kept, so a person releases more than they were told.** `by_nook.rs:216` and `:355`. Ran.
Steps: write `new` by hand, and let a lead retry the task. Only "lead" is recorded. After the release, nothing holds the task, and nobody was told about `new`. The same goes for every task from an issue (read only). `docs/task-model.md` says that nook records which reason it was.
Proposal: record each new reason, and show all of them at the release.

**6. A commit by hand in a submodule is not noticed if its files are the same.** `now.rs:50`. Ran.
Steps: `git commit --allow-empty` in the submodule, then retry. The commit of the task points to that commit, and nothing holds it. The same in the main repository does hold it.
Proposal: also record which commit each submodule has checked out.

**7. Stopping the project after a lost answer does not say that the merge can still come.** `by_nook.rs:322`. Ran.
After a 502 and `stop_project`, the task says only "project stopped", although GitHub may have the merge. Only the hold by a person says so, and only for that does nook ask GitHub what became of it. Turning the setting off is the same (read only).
Proposal: let `is_held_too_late` count every hold.

**8. A text that is not so.** `protocol.rs:398` says that a hold is "Refused if Nook is merging it at the moment". It is accepted since 745a5071. Ran.

**9. A repository that takes longer than a minute to read pays that minute after every step.** `by_hand/left.rs`, `files.rs:55`. Read, and measured in part.
After a timeout nothing is kept, so each step reads everything again, and the gates wait for it. This is also so for a task that is held already, where the answer changes nothing.
Proposal: compare nothing while the second hold is there, and record the files anew at the release.

## Checked and found right

- **Hold:** before the question, before the merge is recorded, while GitHub has the request, after a lost answer, and in the queue, what the task says is what happens. I added the test for the request under way; it merges once and says so.
- **Kill during the merge:** the existing tests pass. GitHub gets one merge.
- **Same size and time:** found through the time of the last change of the inode, with two seconds of margin.
- **Tests that bite:** I took out four corrections together (the look after a gate, the two seconds, the hold for a lead, the hold for a run without the setting). Five tests failed, at least one for each.
- **Cost:** 100,000 files of about 2.5 kB, debug build: 4.8 s at first, then 2.4 s to record and 1.8 s to compare. 22 MB are kept for each task.
- **A file that cannot be read** holds the task, with the reason (read only).
- The 72 tests of the branch for this that I ran pass.

## Not looked at

The real GitHub, macOS, the Lean proofs (not built), the apps beyond a search, sparse checkouts, network disks, one very large file (my measurement did not end), and the whole test suite.
