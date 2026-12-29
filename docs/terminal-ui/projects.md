# Projects

The list of projects shows every project that is registered on this computer, or on [the machine that you named with `--host`](another-machine.md), in the order in which you added them, and how many of its tasks need you (`?`), work (`▸`), wait for a slot or for other tasks (`·`), and are ready (`✓`). Nook follows all of them, whichever board you look at.

The number of tasks that need you has a background while it is not zero. `●` is in front of a project in which a task began to need you since you last had its board open. Opening the board removes it. Moving past the project in the list does not, and neither does the board of its [group](groups.md) while you type the second digit of a number with `ctrl`. Tasks that already waited when you started `nook` do not get it. `■` after the name says that the project is [stopped](#stopping), and the line under its name says since when: `stopped 09:12`, or `stopped Dec 27` if that was not today, or only the year if it was in another one. If a stopped project is stopped again with another reason, that is a new stop with its own time, and [the history of the project](../project-history.md) has both. `□` after the name says that only [its automatic retries](stopped-retries.md) are.

From 118 columns on, the list is beside the board, and `b` hides it. In a narrower terminal `ctrl+p` opens it over the board. While the list is hidden, the first row says how many tasks need you in the other projects, for example `●+2 elsewhere`.

Either the board or the list has the keys. The other one steps back: the board fades, or the edge of the list is gray. While the list has the keys, they only manage projects and never do anything to a task. `ctrl+p` goes from the board to the list, and back. On the board, `h` in the first column goes to the list too.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Shows the board of the next or the previous project |
| `gg`, `G`, `home`, `end` | Shows the board of the first or the last project |
| `enter`, `l`, `right` | Goes to the board that is shown |
| `1` to `9` | Shows the board of the project with that number. `enter` goes to it. A project in a [group](groups.md) has two digits |
| `ctrl+1` to `ctrl+9` | The same, also from the board, [if your terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal) |
| `ctrl+j`, `ctrl+k` | The same as `j` and `k`, also from the board |
| `esc`, `ctrl+p`, `h`, `left` | Goes back to the project from before |
| `i` | Talks with [the lead](lead.md) of the project or the group on the screen. The mark at the end of its name, `◇`, `●`, or `▸`, says [what the lead does](lead.md#the-marks-in-the-list) |
| `n` | Adds a project |
| `e` | Changes the name and the [group](groups.md) of the project on the screen, and says what its worktrees take [on the disk](disk.md) |
| `z` | Hides the projects of a group, or lists them again |
| `s` | [Stops](#stopping) the project on the screen, or starts it again |
| `r` | Allows [the automatic retries](stopped-retries.md) of the project on the screen again, after Nook stopped them |
| `D` | Removes the project from Nook |
| `b` | Hides the list |
| `u` | Shows [how much of your plan is used](usage.md) |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](../terminal-ui.md#help) |

A click on a project opens its board. A click on the name of the project in the first row, or on the number of tasks elsewhere, opens the list. Each project keeps its chosen card.

**Adding.** The dialog lists the Git repositories that Nook finds, and what you type narrows the list. If you started `nook` in a repository that is not registered, it is the first one. Nothing is registered until you confirm. Nook looks beside the repositories of your projects, and in your home directory down to four levels. It skips hidden folders, `node_modules`, `target`, and the folders `Library`, `Applications`, `Desktop`, `Documents`, `Downloads`, `Movies`, `Music`, `Pictures`, and `Public` of your home directory. For a repository that is not listed, type its path, beginning with `/` or `~`. A repository that has a `nook.toml`, or needs none because yours has an agent and a gate, is added at once.

**The `nook.toml` of a new project.** For any other repository, the dialog then shows which kinds of project Nook recognized from the files in the top directory, and the file that it would write. `←` and `→` go to a kind and `space` marks it or takes the mark away, as a click does, and the file changes with it. You can mark several kinds, or none. `enter` adds the project and writes the file as it is shown. `n` adds the project without a file. `esc` adds nothing.

**Trying the gates.** After the file was written, the dialog offers to run the setup, every gate, and the teardown once on the present commit. These are commands of the project, so only `y` starts them. The dialog shows how each one ends, and the end of the output of one that did not pass. `esc` stops the trial at any time, and it also ends if you leave Nook. `nook init --try` in the repository tries the gates again later.

Nook reads `nook.toml` only from the default branch and does not commit it, because you have to review it first. The dialog ends with the command that commits it.

**What the lead may do.** The dialog of a project and that of a group end with what [the lead](../lead.md#what-it-may-do-without-being-asked) may do without being asked:

```text
the lead may, without being asked
issues        ‹ off ›  suggest tasks   add tasks
needs you     ‹ off ›  deal with small things
              never merges, approves, or drops
```

`tab` goes to each of the two rows, and `←` and `→` choose there, as a click does. `enter` saves them together with the name and the group. A row that you do not change stays as it is saved, also if somebody has changed it elsewhere meanwhile. Until the daemon has said what is saved, or if it cannot say it, nothing can be chosen. [Small things](../lead.md#small-things) says what `needs you` stands for.

**Removing.** Nook no longer shows the project and runs no tasks in it. The repository, its branches, its worktrees, and the tasks stay, and when you add the repository again, its tasks are back. The conversation with [its lead](../lead.md) ends, and a later one is new. Nook keeps [what was said and changed in it](../lead.md#earlier-conversations), and deletes only the copy that the lead read. A project with a task that waits, is queued, runs, or is being pushed is not removed, and the dialog says which task it is. Neither is one whose lead works or asks you something. The lead of its group does not keep it: [that conversation ends](../lead.md#the-lead-of-a-group).

**A database that cannot be read.** Nook refuses a `nook.db` that is damaged, from another program, or from an older version of Nook, and never changes or deletes it. It cannot convert one from an older version. The error names the directory of the project in `~/.nook/projects` to move away or delete, after `nook daemon stop`. The directory also holds the logs of the tasks. Nook then starts again with task 1: it knows none of the old tasks and does not follow their pull requests, but their branches, worktrees, and pull requests stay. A new task ends in an error while an old branch such as `nook/1` has its name, so rename or delete the old ones, or name another one with `nook run --branch`. Other projects are not affected.

**A database on a disk that is away.** You can move the directory of a project in `~/.nook/projects` to another disk and leave a link in its place. Run `nook daemon stop` first, and no other command of Nook until the link is there. Otherwise Nook can make a new database at the old place, and the link ends up inside of it. While that disk is away, Nook cannot tell which tasks the project has. It then does nothing in the project by itself, refuses what you ask for there, and names the link. This holds only for a link in the place of the directory of one project, or of its `nook.db`, and not for one further up, such as `~/.nook/projects` itself. When the disk is back, the project goes on within about a minute, and its queued tasks start. If the daemon started while the disk was away, a task that was active before that stays active, until you run `nook daemon stop` and the next command starts the daemon again. If the disk is gone for good, delete the link: the project then has no tasks, and you can remove it or go on with task 1.

If you add, rename, relocate, or remove a project on the command line or in another terminal UI, the list changes at once. You can put projects that belong together into [a group](groups.md), and see their tasks on one board.

## Stopping

In a stopped project, no agent and no gate starts until you start it again. Other projects are not affected, and the stop also holds after a restart of the daemon. The second row of the board and the top of `nook status` say why the project is stopped, and how to start it. `nook project history` lists [when and why it was stopped before](../project-history.md).

| To | In the list of projects | On the command line |
|---|---|---|
| Stop the project | `s`, with a reason if you want | `nook project stop`, with `--reason` if you want |
| Stop it and interrupt what runs | | `nook project stop --now` |
| Start it again | `s` | `nook project start` |

- **What runs goes on to the end of its step.** Then the task waits before its agent or its next gate, and stays Preparing or Verifying. A conversation stays Running if Nook was still getting its agent ready, such as with a look at [the other projects that it reads](reach.md), and so does a task whose agent starts in a new conversation because the last one is gone. What you change in the repository while the project is stopped does not count as a change by the agent. If you stop the daemon while it waits, it ends in an Error like every other task that runs. If the daemon stops unexpectedly, a task whose gates wait [goes on waiting](../resume.md#after-the-daemon-stopped-unexpectedly). With `--now`, each task that runs ends in an Error at once, as with `nook task stop`, and [stays so](../resume.md#after-the-daemon-stopped-unexpectedly) if the daemon is killed meanwhile.
- **The queue stays as it is.** A new task, a retry, and a fix are queued. After the start, everything goes on in [the usual order](../task-model.md#which-task-is-next). A recheck, an update, and a conversation never wait in the queue, so they are refused.
- **The gates are not tried either.** `nook init --try` is refused. A trial that runs already goes on to its end, unless you stop it.
- **You can still decide.** You can read, approve, reject, drop, and change tasks as before.
- **Only a person can stop or start a project.** Nook refuses both to an agent.

**Nook stops a project by itself in one case.** If [the Git settings, a hook, or the default branch](../security-model.md#what-nook-protects) change while a task runs, the task ends in an Error. Every later task would run with the change, so Nook also stops the project, and the reason names what changed. Look at it, undo it if you did not want it, and start the project. Until then, the reason stays, also if you stop the project yourself. A setting of only the worktree of the task does not stop the project.

If you change such a setting yourself while a task waits before a gate, Nook cannot tell that from a change by the gate before it. The task ends in an Error.

`nook task stop` is for one task, and the next one starts. `nook daemon stop` ends the tasks that run in every project, and the next command that needs the daemon starts it and the queue again.
