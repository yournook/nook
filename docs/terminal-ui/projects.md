# Projects

The list of projects shows every project that is registered on this computer, or on [the machine that you named with `--host`](another-machine.md), in the order in which you added them. For each project, it shows how many of its tasks need you (`?`), work (`▸`), wait for a slot or for other tasks (`·`), and are ready (`✓`). nook follows all of them, whichever board you look at.

The number of tasks that need you has a background unless it is zero. The marks beside a project mean:

- `●` in front of a project: a task there began to need you since you last had its board open. Opening the board removes the mark. Moving past the project in the list doesn't, and neither does the board of its [group](groups.md) while you type the second digit of a number with `ctrl`. Tasks that were already waiting when you started `nook` don't get it.
- `■` after the name: the project is [stopped](#stopping). The line under its name says since when: `Stopped 09:12`, or `Stopped Dec 27` if that wasn't today, or only the year if it was in another one. If a stopped project is stopped again with another reason, that is a new stop with its own time.
- `>` after the name: [a terminal of yours](terminal.md) is open in the clone.

From 118 columns on, the list is beside the board, and `b` hides it. In a narrower terminal, `ctrl+p` opens it over the board. While the list is hidden, the first row says how many tasks need you in the other projects, for example `●+2 elsewhere`.

Either the board or the list has the keys. The other one is toned down: the board fades, or the edge of the list is gray. While the list has the keys, they only manage projects and never do anything to a task. `ctrl+p` goes from the board to the list, and back. On the board, `h` in the first column goes to the list too.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Shows the board of the next or the previous project |
| `gg`, `G`, `home`, `end` | Shows the board of the first or the last project |
| `enter`, `l`, `right` | Goes to the board that is shown |
| `1` to `9` | Shows the board of the project with that number. `enter` goes to it. A project in a [group](groups.md) has two digits |
| `ctrl+1` to `ctrl+9` | The same, and it works from the board too, [if your terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal) |
| `ctrl+j`, `ctrl+k` | The same as `j` and `k`, and they work from the board too |
| `esc`, `ctrl+p`, `h`, `left` | Goes back to the project from before |
| `i` | Talks with [the lead](lead.md) of the project or the group on the screen |
| `!` | [Opens a terminal](terminal.md) in the clone of the project on the screen |
| `n` | Adds a project |
| `e` | Changes the name and the [group](groups.md) of the project on the screen |
| `z` | Hides the projects of a group, or lists them again |
| `B` | [Updates the base branch](../task-model.md#updating-the-base-branch-here) in your clone to what GitHub has |
| `s` | [Stops](#stopping) the project on the screen, or starts it again |
| `D` | Removes the project from nook |
| `b` | Hides the list |
| `u` | Shows [how much of your plan is used](usage.md) |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](../terminal-ui.md#help) |

Click a project to open its board. Click the name of the project in the first row, or the number of tasks elsewhere, to open the list. Each project keeps its chosen task.

**Adding.** The dialog lists the Git repositories that nook finds, and you can type to narrow the list. If you started `nook` in a repository that isn't registered, it is the first one. Nothing is registered until you confirm.

nook looks beside the repositories of your projects, and in your home directory down to four levels. It skips hidden folders, `node_modules`, `target`, and the folders `Library`, `Applications`, `Desktop`, `Documents`, `Downloads`, `Movies`, `Music`, `Pictures`, and `Public` of your home directory. If a repository isn't listed, type its path, beginning with `/` or `~`. nook adds a repository at once if it has a `nook.toml`, or if it needs none because yours has an agent and a gate.

**The `nook.toml` of a new project.** For any other repository, the dialog then shows which kinds of project nook recognized from the files in the top directory, and the file that it would write. `←` and `→` go to a kind, and `space` or a click marks it or removes the mark. The file changes accordingly. You can mark several kinds, or none. `enter` adds the project and writes the file as it is shown. `n` adds the project without a file. `esc` adds nothing.

nook reads `nook.toml` only from the default branch and doesn't commit it, because you have to review it first. The dialog ends with the command that commits it.

**Removing.** nook no longer shows the project and runs no tasks in it. The repository, its branches, its worktrees, and the tasks stay, and when you add the repository again, its tasks are back. The conversation with [its lead](../lead.md) ends, and a later one is new. nook doesn't remove a project with a task that waits, is queued, runs, or is being pushed, and the dialog says which task it is. It doesn't remove one whose lead is working or asking you something either. The same holds for the lead of its group, if the project is the last one there, and for [a terminal](terminal.md#when-nook-waits-for-it) that is in use.

**A database that can't be read.** nook refuses a `nook.db` that is damaged, from another program, from a newer version of nook, or from before nook 0.1.0, and never changes or deletes it. Other projects are not affected.

- The error names the directory of the project in `~/.nook/projects`. Run `nook daemon stop`, and then move the directory away or delete it. It also holds the logs of the tasks.
- nook then starts again with task 1. It knows none of the old tasks and doesn't follow their pull requests, but their branches, worktrees, and pull requests stay.
- A new task ends in an error while an old branch such as `nook/1` has its name. Rename or delete the old branches, or name another one with `nook run --branch`.

**A database of an older version.** After an update, the daemon converts the database of a project when it opens it for the first time. Every task stays, with its history.

- **A copy stays beside it.** `nook-before-update.db` is the whole database from before the conversion. nook keeps it until an update converts the database again. You need it only [to go back](../install.md#go-back), and you can delete it.
- **If the conversion fails,** for example because the disk is full or the daemon was killed, the database stays as it was. nook refuses what you ask for in the project, says why, and tries again each time. With a full disk, it also says how much space it needs. If the daemon started meanwhile, a task that was active before stays active, until you run `nook daemon stop` and the next command starts the daemon again.

**A database on a disk that isn't connected.** You can move the directory of a project in `~/.nook/projects` to another disk and leave a link in its place. Run `nook daemon stop` first, and no other command of nook until the link is there. Otherwise nook can make a new database at the old place, and the link ends up inside it.

- While that disk isn't connected, nook can't tell which tasks the project has. It then does nothing in the project by itself, refuses what you ask for there, and names the link. This applies only to a link in the place of the directory of one project, or of its `nook.db`, and not to one further up, such as `~/.nook/projects` itself.
- When the disk is back, the project continues within about a minute, and its queued tasks start. If the daemon started while the disk was missing, a task that was active before that stays active, until you run `nook daemon stop` and the next command starts the daemon again.
- If the disk is gone for good, delete the link. The project then has no tasks, and you can remove it or start again with task 1.

If you add, rename, relocate, or remove a project on the command line or in another terminal UI, the list changes at once. You can put projects that belong together into [a group](groups.md), and see their tasks on one board.

## Stopping

In a stopped project, no agent and no gate starts until you start the project again. Other projects are not affected, and the stop also survives a restart of the daemon. The second row of the board and the top of `nook status` say why the project is stopped, and how to start it.

| To | In the list of projects | On the command line |
|---|---|---|
| Stop the project | `s`, with a reason if you want | `nook project stop`, with `--reason` if you want |
| Stop it and interrupt what runs | | `nook project stop --now` |
| Start it again | `s` | `nook project start` |

- **What is already running continues to the end of its step.** Then the task waits before its agent or its next gate, and stays Preparing or Verifying.
  - A conversation stays Running if nook was still getting its agent ready, and so does a task whose agent starts in a new conversation because the last one is gone.
  - What you change in the repository while the project is stopped doesn't count as a change by the agent.
  - If you stop the daemon while a task waits, the task ends in an Error like every other task that runs. If the daemon stops unexpectedly, a task whose gates wait [keeps waiting](../resume.md#after-the-daemon-stopped-unexpectedly).
  - With `--now`, each task that runs ends in an Error at once, as with `nook task stop`, and [stays so](../resume.md#after-the-daemon-stopped-unexpectedly) if the daemon is killed in the meantime.
- **The queue stays as it is.** A new task, a retry, and a fix are queued. After the start, everything continues in [the usual order](../task-model.md#which-task-is-next). A recheck, an update, and a conversation never wait in the queue, so nook refuses them.
- **The last reason counts.** If you stop a project again with another reason, the new reason and its time replace the old ones. With the same reason, nothing changes. After the start, nook doesn't keep the reason for the stop.
- **You can still decide.** You can read, approve, reject, drop, and change tasks as before.
- **Only a person can stop or start a project.** nook refuses both to the agent of a task. [The lead](../lead.md) can do both for you, but it can't start a project that nook stopped.

**nook stops a project by itself in two cases.** If [the Git settings, a hook, or the default branch](../security-model.md#what-nook-protects) change while a task runs, the task ends in an Error. Every later task would run with the change, so nook also stops the project, and the reason names what changed. Look at the change, undo it if you didn't want it, and start the project. Until then, the reason stays, even if you stop the project yourself. A setting of only the worktree of the task doesn't stop the project.

The other case is a `nook.toml` that [changed in your clone](../security-model.md#what-nook-protects) while an agent or a lead worked there, and that GitHub doesn't have. No task starts with it before you have looked at it and started the project.

If you change such a setting yourself while a task waits before a gate, nook can't tell that from a change by the gate before it. The task ends in an Error.

`nook task stop` is for one task, and the next one starts. `nook daemon stop` ends the running tasks in every project. The next command that needs the daemon starts it and the queue again.
