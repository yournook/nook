# Review: refuse an action that was decided about an earlier run (#720)

Branch `claude/nook-task-requests-oberkj` at `882921d1`, read against `merge-passed-tasks-by-itself`.

## Verdict

**It can go in after corrections.** The rule in the daemon is sound. Findings 1 to 3 should be corrected first: a stop can be refused while the task never stopped working, and the terminal UI can still act on a run that the person did not see.

"Ran" means that I wrote a small test for it in a throwaway copy.

## Findings

**1. A stop is refused although the task never stopped working.** Ran.
`crates/nook-core/src/service/scheduler/interrupt.rs:35` and `:98`, `crates/nook-protocol/src/task/event.rs:145`
- Steps: the agent works in run 1, and the base branch moves so that it conflicts. Open the stop dialog. The agent ends, and nook asks it to solve the conflict, which counts as run 2. Press `enter`.
- Result: `stop` and `interrupt` both answer `TaskRanAgain`, and the agent goes on. Before this change, the stop worked.
- The handover accepts this, but nobody started that run, and `docs/task-model.md` does not mention it.
- Proposal: for `StopTask` and `Interrupt`, accept the earlier run if only `asks_to_solve` changes lie between the two.

**2. The terminal UI sends the run of the board, not the one that it shows.** Ran.
`crates/nook-tui/src/form.rs:406`, `form/ask.rs:137`
- Steps: open the details of run 3, which needs review. The board hears of run 4, also in review, but its results are not read yet. The screen still shows run 3. Press `r`, type a reason, press `enter`.
- Result: `DecideTask` with `run: Some(4)`, so run 4 is rejected unseen. An approval in the same place is held back ("The reasons are still being read"), and takes its run from the results (`ask.rs:242`). The apps take it from the details too (`gui/crates/model/src/dialog.rs:273`).
- Every other action with `form.run` has the same source. For a rejection this is older than the change, but the documents now promise it for all.
- Proposal: if the details are open, take `details.runs` of the results on the screen.

**3. After the refusal, the next `enter` can act on the new run although nobody could read the refusal.** Ran, both cases.
`crates/nook-tui/src/form/answers.rs:125`, `resume.rs:83`
- *Not drawn yet.* The loop takes in everything that waits before it draws. If the refusal and another `enter` come together, the second one sends `DropTask` or a rejection for run 4, with the text written about run 3.
- *Wiped.* Resume run 3, which is refused. The dialog asks what is possible now. If the conversation is gone, `take_possible` clears the error and the dialog becomes a retry. `enter` then sends `RetryTask` for run 4.
- Proposal: move `form.run` only once the refusal has been drawn, as `Preview::seen` does for plans, and keep this refusal when a new plan arrives.

**4. A pull request can be closed although the task runs again.** Ran.
`crates/nook-core/src/service/scheduler/end.rs:122` to `:137`
- Steps: close with a reason. The check passes, and the comment is written. The task runs again before `github.close`.
- Result: the pull request is closed while run 2 is verifying, and the answer is a success. No lock keeps the task from running again here, although the handover says so.
- Proposal: ask once more right before `github.close`. A small gap stays, so name it.

**5. The dialog takes the new run from the board, not from the refusal.** Ran for a board that is behind, read for one that is ahead.
`crates/nook-tui/src/form/answers.rs:125`
- Behind: the refusal names run 4, but the board still has run 3. The next `enter` sends run 3 again and is refused again, even if the board has caught up by then.
- Ahead: the refusal names run 4, but the dialog takes run 5, which the text does not name.
- Proposal: send `last` with `ErrorCode::TaskRanAgain`, and use that.

**6. What a person allows a lead to do names no run.** Read only.
`crates/nook-cli/src/task.rs` (`decide`, drop), `docs/lead.md`
- Claude Code asks the person about `nook task drop 7` or `approve 7`. If the task runs again before the yes, the command acts on the new run. This is not a regression: the issue leaves the command line as it is.
- Proposal: say it in `docs/lead.md`.

**7. The refusal can say what is not so.** Read only.
`crates/nook-protocol/src/error.rs:22`
- Steps: retry run 1, and the answer gets lost. Press `enter` again, as `docs/task-model.md:93` suggests. The text says "nothing was decided about run 1", although that retry started run 2.
- Proposal: "so nothing was done now".

**8. One check has no test.** Ran.
`crates/nook-core/src/run/worktree/clean.rs:69`
- Without the run in the second `cleanable`, after the wait for the lock, the integration tests for `clean` and the unit tests of `run::worktree` give the same results.

**9. A page is out of date.** Read only.
`docs/terminal-ui/actions.md:29` names only an approval and a rejection, but the rule now covers nearly every action there.

## Checked and found right

- The checks for retry, resume, fix, recheck, update, and conversation are inside `run_again`, and are asked again if something was recorded meanwhile. The others, but for finding 4, ask under a lock or in the transaction.
- I took out the second checks of `close_pull_request` and `update`, and the one in `stop`. Each time, a test of the author failed.
- No request is missing in the list of the handover, and the protocol test fails if a new one is forgotten.
- Requests without a run work as before. No agent gets more rights.
- It is right that a hold is not refused.
- In the code of both apps, the refusal leads to a new question with the person's text.
- Passed: all 1448 unit tests of `nook-tui`, all of `nook-app-model`, `seen` and `decisions` in `nook-core`. Four tests of `run::worktree` fail here with and without my edits. I ran as root, which probably explains them.

## Not looked at

- The apps for the Mac and iOS: only read, not built.
- The whole suites of `nook-core` and `nook-cli`, the end-to-end cases, clippy, and `formal/`.
- The quality of the translations.
