# Review of claude/nook-task-scheduler-teardown-8ufm8i (31a2f24b)

## Verdict

**After corrections.** The three additions do what they say in the cases that the author describes, and each has a test that fails without it. But a worktree can get stuck during the new second look (finding 1), and the new commit can store ignored files, such as secrets, for good (finding 2).

## Findings

### 1. The second look can leave a task that nobody can close

`run/worktree/late.rs:120`, `run/worktree/away.rs:39`. **Ran it.**

Before, nook moved the worktree away and made Git forget it at once. Now `git status`, and sometimes a whole `git add`, run in between. With 30,000 files, the path was free for 0.3 s, and for 1 s if the teardown had changed one file. A slow filter makes it longer.

1. In that time, a program makes the directory again, as a build tool, a watcher, or a container with a mount does, and writes one file.
2. `git worktree remove --force` refuses, because there is no `.git`.
3. The files cannot be moved back: "Directory not empty".
4. Every later clean fails with "not a git repository", and a merged task fails to close again and again. Only the first error names `~/.nook/tmp/app/1/.nook-left-1`, where the files are.

docs/task-model.md says "Every other program finds no worktree anymore", which is not so for a program that makes directories.

Proposal: look before the move, or let Git forget the worktree before the long look. If the move back fails, put what is in the way aside, so that the next try finds the worktree.

### 2. Ignored files get into the kept commit if the teardown changes what Git ignores

`run/worktree/late.rs:81`. **Ran it.**

1. The branch of a task adds `own.env` to `.gitignore`, and the worktree has an `own.env` with a secret.
2. The teardown runs `git checkout --detach main`, or deletes `.gitignore`.
3. The file is not ignored anymore, so `refs/nook/kept/1/…` has it.

Before this change, nook refused. Now the secret is in the objects of the repository for good, where every worktree and `git log --all` see it, and `git push --mirror` sends it. The same happens to gigabytes of build output. docs/security-model.md says that ignored files "are not committed and are deleted with the worktree", and names only a copied file as the exception.

Proposal: note before the teardown which files are ignored, and leave those out, or refuse if the rules changed. At least say it in both documents.

### 3. A group that is not nook's can hold a queued task for ever

`run/recovery.rs:295`, `records/store.rs:126`. **Ran it.**

If nook could not read when the leader started (`leader_started` is empty, which the code allows for a slow system), nothing shows that its number belongs to another program by now. I recorded such a teardown with the number of a foreign `sleep`. The task stayed Queued with "its last teardown may still run, in process group 15745". With a start time, it started at once.

HANDOVER.md says that the reason names the group "so that a person can end it". Here that ends somebody else's program. docs/terminal-ui/left-running.md warns of this, but the reason does not.

Proposal: say "(may be another program)" in the reason if nothing proves the group, and how to go on without ending it.

### 4. The teardown of a run does not hold the task back

`records/store.rs:320` with `run/worktree/drop_task.rs:82`. **Ran it with recorded events**, not with a killed daemon.

A dropped conversation that was resumed without a change is dropped again by its own run, and the teardown starts while the task is still active. `note_teardown` skips active tasks. If the daemon dies then and the next one gets no answer, a queued retry starts beside that teardown. That is fault B again.

Proposal: record which step a group belongs to, or note also the last group of a run.

### 5. `NothingIsLost` cannot fail in the model

`formal/tla/Restart.tla:543`. Only read.

`lost` becomes true only if `~KeepsChanges`. So with the correction, the rule holds whatever the model does, and "No rule is broken" says nothing about the new commit. The README says that look, commit, and removal are one step, but not this. The move, the second look, the move back, and a crash between them are what is new, and are missing. Finding 1 is there.

Proposal: a variable for what is kept, and steps for move, look, and removal.

### 6. A commit without a change

`run/worktree/late.rs:84`. **Ran it.** If the teardown runs `git rm --cached` or deletes the index, nook keeps a commit with the same tree as its parent, and tells the person that something changed. Proposal: compare the tree with that of `HEAD`, as with `earlier`.

### 7. A change that the index hides is lost without a word

`run/worktree/late.rs:69`. **Ran it.** With `git update-index --skip-worktree` or `--assume-unchanged` on a tracked file, a change during the teardown is not seen, and the worktree goes. The look before the teardown had this gap already, but the list of what can be lost does not name it. Proposal: compare with a fresh index (`read`), or name it.
