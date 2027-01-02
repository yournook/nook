# Review of the corrections of #740 (`claude/nook-solo-work-gwcnlc`)

Reviewed at 8c06b511. Early version: the work goes on.

**Verdict: it can go in after corrections.** 1 and 2 first.

1. **An edit while nook waits for the project lock before the setup of a recheck is merged without a hold.** `run/task_run.rs:651`. Ran.
2. **A file of the agent named `._*` is missing from the commit, and the gates pass with it.** `repository/prepared/made.rs`. Ran.
3. **What somebody writes while a gate runs is merged without a hold if the next agent touches the file.** `run/by_hand/files.rs`, `look`. Ran.
4. **A release covers files that nobody was shown.** `files.rs`, `FilesAt::files`. Ran.
