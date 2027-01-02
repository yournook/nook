# Review of keep-what-a-teardown-and-a-dying-daemon-leave (811c0202)

## Verdict

**After corrections.** The last 9 commits do what they say, and I found no ordinary file that is lost beyond what the documents name. But a secret that Git ignored still gets into a commit, now on the branch of the task, if the first try to close it did not finish (1). Finding 2 needs at least a sentence. The rest can wait.

## Findings

### 1. The second drop commits what Git ignored, to the branch

`run/worktree/teardown.rs:94`, `run/worktree/drop_task.rs:292`. **Ran it** with a real daemon.

nook notes what Git ignores only in memory, anew at each try. So that is gone if a try ends after the teardown has removed the rule.

1. The branch has a `.gitignore` with `own.env`, and the worktree has that file with a secret.
2. The teardown runs `rm -f .gitignore` and makes a new repository `own`.
3. `nook task drop 1` refuses because of `own`.
4. Delete `own`, and drop again. Now `git show nook/1:own.env` prints the secret.

On main, step 3 closes the task and the secret goes, so this is new. Each reason in `late.rs` to keep the worktree leads here. I also ran it with a file that is only staged.

The same happens if the daemon is killed during the teardown (`rm -f .gitignore; sleep 20`). The next drop succeeds, with the secret on the branch. Main does that too, but this change is about that case, and docs/security-model.md says that ignored files "are not committed".

This is worse than a commit at `refs/nook/kept`: a retry can push the branch. nook tries again by itself to close a merged task, so there it needs no person (only read).

Proposal: record the ignored paths before the teardown starts, and leave them out of each later commit until the worktree is gone. Or refuse the drop if it would add one of them. Test it with two tries, and with a killed daemon: all tests of this rule close the task in one try.

### 2. Some teardowns still keep their task open, and nothing says how to get out

`run/worktree/late.rs:84` and `:93`. **Ran it on both.**

With the teardown `echo stopped > library/stop.log`, where `library` is a submodule, main closes the task. Here three cleans in a row failed, although I deleted the file each time, because the teardown makes it again. For a merged task, nook repeats this at least once an hour, with the teardown (read).

docs/task-model.md now says that the task stays. Neither it nor the error says what helps: change the teardown, or delete the directory of the worktree. I ran the second one, and the task closed.

Proposal: say so in both, or let a person insist.

### 3. Closing can take minutes if many single files were ignored

`repository/task_git.rs:344`. **Ran it.**

With a rule for files, such as `*.o`, each file becomes a pathspec, and Git compares every file with every pathspec. With 20,000 such files and the teardown `rm .gitignore`, a clean took 24 s. That grows with the square, so 100,000 files would take about 10 minutes. Meanwhile the project lock is held, and this Git has no time limit and is in no step.

Proposal: add the new files by name, without the ignored ones, instead of excluding by pathspec.

### 4. Smaller ones, only read

- `formal/tla/ci.sh`: the list lacks `repository/task_git/ignored.rs`, `repository/task_git/uncommitted.rs`, and `run/worktree.rs`, on which the last look and the removal depend.
- `service/scheduler/push.rs:205`: if nobody can tell whose the process group is, the update after a merge waits until the computer restarts or that group ends. For the queue, the reason and docs/task-model.md name a way out. For this, they do not.
- HANDOVER.md is older than the corrections. It says that the second look comes after the move, and is left out with submodules. Neither is so anymore.

## Checked and found right

- **The corrections have tests.** I took out 11 rules in one build: both places for ignored files, the marks in the index, the equal commit, the branch that moved, forgetting a replaced worktree (drop and clean), the step of a teardown, and the looks before the update, the close, and the build output. Tests for all of these areas failed.
- **Tests:** the library of nook-core passes. What failed as root passes without root's rights over files. These pass too: `clean`, `worktree`, `commit`, and `sparse_checkout` of its `--test all`, `drop` and `recovery` of nook-cli, and the model of the app.
- **Odd teardowns:** no `HEAD`, no `.git`, another repository in its place, an unreadable directory, a name that is not UTF-8, an open merge, and a `.gitattributes` that Git cannot use. Each change was kept, or the worktree stayed.
- **What runs during that commit:** no hook file ran. A filter runs if the configuration has it, as in a drop. fsmonitor is off (read).
- **Kills** between the commit and its record, after the move, and after Git forgot the worktree lose nothing (read).
- **A reused process group** holds back only its own task, and a drop and a retry go on.
- **Time:** with 40,000 tracked files, a clean takes 1.2 to 1.6 s, and 0.6 to 0.7 s on main.
- **The merge of main:** `push.rs`, `store.rs`, and `dialog.rs` have both sides. The app sends the run that was seen.
- I found nothing that gives an agent more than a person allowed.

## Not looked at

- macOS, `nook-app`, the translations, and the other tests of nook-cli.
- TLC: I read only the README of the model, and did not run `check.sh`.
- A real daemon killed anywhere but in the teardown.
