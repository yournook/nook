# Review of claude/nook-task-scheduler-teardown-8ufm8i (31a2f24b)

## Verdict

**After corrections.** The three additions do what the author says in the usual cases. But the new second look can leave a task that nobody can close (1), the new commit can store secrets that Git ignored (2), and some teardowns now keep their task open for good (3).

## Findings

### 1. The second look can leave a task that nobody can close

`run/worktree/late.rs:120`, `run/worktree/away.rs:39`. **Ran it**, with a filter that made the directory at that moment.

On main, Git forgets the worktree right after the move. Now `git status`, and sometimes a whole `git add`, run in between. With 30,000 files, the path was free for 0.3 s, and for 1 s if the teardown had changed a file.

1. Meanwhile a program makes the directory again and writes a file, as a watcher or a build tool can.
2. `git worktree remove --force` refuses, because `.git` is missing.
3. Moving the files back fails: "Directory not empty".
4. Every later clean fails with "not a git repository". Only the first error says that the files are in `.nook-left-1`.

docs/task-model.md says "Every other program finds no worktree anymore".

Proposal: if the move back fails, put what is in the way aside. Keep Git's removal right after the move, and look after it.

### 2. Ignored files get into the kept commit

`run/worktree/late.rs:81`. **Ran it.**

1. The branch adds `own.env` to `.gitignore`, and the worktree has that file with a secret.
2. The teardown runs `git checkout --detach main`, or deletes `.gitignore`.
3. `refs/nook/kept/1/…` has the secret.

Main deletes the file. Now it stays in the repository for good: each worktree and `git log --all` see it, and `git push --mirror` sends it. Gigabytes of build output would stay too. docs/security-model.md says that ignored files "are not committed", and names only copied files as new.

Proposal: list the ignored files before the teardown and leave them out.

### 3. Some teardowns now keep their task open for good

`run/worktree/late.rs:73`. **Ran it on main and here.**

With the teardown `git init -q cache; echo x > cache/f`, main closes the task. Here it stays. If a person deletes `cache` and tries again, the teardown makes it again. From reading, a teardown that changes a file in a submodule does the same. The documents say that the worktree stays, but not that only another teardown helps.

Proposal: let a person close it all the same, for example with an option, and say so in the error.

### 4. Another program can hold a queued task for ever

`run/recovery.rs:295`, `records/store.rs:126`. **Ran it.**

If nook could not read when the leader started, which the code allows for, nothing shows that another program has the number by now. I recorded such a teardown with the number of a foreign `sleep`: the task stayed Queued, with "its last teardown may still run, in process group 15745". With a start time, it started.

HANDOVER.md wants a person to end that group, which is somebody else's here. left-running.md warns of it, but the reason does not.

Proposal: add "(may be another program)" if nothing proves the group.

### 5. One kind of teardown does not hold the task back

`records/store.rs:320`, `run/worktree/drop_task.rs:82`. **Ran it with recorded events**, without killing a daemon.

If a dropped conversation is resumed and nothing is written, its run drops it again. That teardown starts while the task is active, and `note_teardown` skips it. If the daemon dies then, and the next one gets no answer, a queued retry starts beside the teardown.

Proposal: record the step with the group.

### 6. `NothingIsLost` cannot fail in the model

`formal/tla/Restart.tla:543`. Only read.

`lost` becomes true only with `~KeepsChanges`. So with the correction, the rule holds whatever the model does. The README says that look, commit, and removal are one step, but not this. The move, the move back, and a crash between them are missing, and finding 1 is there.

Proposal: a variable for what is kept, and a step for each of these.

### 7. Smaller ones

**Ran both.**

- `late.rs:84`: after `git rm --cached`, or if the index is deleted, nook keeps a commit with the same tree as its parent, and says that something changed. Compare with `HEAD^{tree}`.
- `late.rs:69`: with `--skip-worktree` or `--assume-unchanged`, a change of a tracked file is lost without a word. The look before the teardown misses it too, but the list of what can be lost does not name it.

## Where #740 touches it

I merged main on trial. Five files conflict: `store.rs`, `subscription/protocol.rs` and its `tests.rs`, `subscribe.rs`, and `ways.jsonl`, which has to be written again. All need both sides. Git does not report one more: `all_of` in `service/connection/tests.rs` needs 8 messages instead of 7. After that, 588 tests of nook-core about following, merging, the queue, and subscriptions pass. One fails as root, because it needs `chmod` to have an effect.

A task that nook merged itself is closed in `Round::close` too, so it also waits for an old teardown. The merge itself does not wait, and touches no worktree.

## Checked and found right

- Without the hold, the second look, the look of the close, and that of the build output, 5 tests fail.
- `check.sh` passes, with the numbers of states in HANDOVER.md.
- A broken index, a failing required filter, a sparse checkout, and a branch without a commit: the worktree stays.
- Filters run as in a drop. Hooks and fsmonitor are off (read). A new ref below `refs/nook` is no signal for other tasks (read).
- With a start time, a reused number holds nothing. Looking for 8 teardowns took 25 ms. `running` is not locked meanwhile (read).
- A kill between commit and record leaves the ref and the files (read).
- I found nothing that gives an agent more than a person allowed.

## Not looked at

- macOS, the job on GitHub, `gui/`, and the translations.
- A real daemon that is killed between the new steps.
- The whole test suite: its run had not ended.
