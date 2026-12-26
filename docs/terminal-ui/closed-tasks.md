# The closed tasks

`v` lists the tasks that were merged, cleaned, or dropped, with the last one first: how each ended, and why. Of a dropped task, the reason is your note. Their worktrees are gone, but everything that Nook recorded is still there. The details show the whole reason. It also says if Nook [kept everything of a worktree](../security-model.md#what-nook-protects) because of a commit in a submodule, and where.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, `g`, `G`, `ctrl+d`, `ctrl+u` | Moves in the list |
| `enter` | Opens the details with the results and the logs. `q` comes back to the list |
| `t`, `T` | [Resumes or retries](resume.md) a dropped task |
| `B` | Plans [the tasks that wait for a dropped or cleaned task](stuck-tasks.md) again |
| `/` | Finds a closed task, as on the board |
| `q`, `v`, `esc` | Goes back to the board |

A click on the chosen task opens it, and one outside closes the list. A merged or cleaned task cannot run again.
