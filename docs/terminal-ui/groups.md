# Groups of projects

Several repositories often make one product. Put their projects into a group, and one board shows the tasks of all of them.

A project is in one group at most, and a group holds no other groups. A group never changes a task, a worktree, or a repository.

The board of the group `shop`, with the projects `app` and `api` under it in the list:

```text
 nook shop group of 2  ? help                                               8 need you  5/8 running  1 queued  3 closed
                     │
  Projects           │ Queued         1   Working         5   Needs you               8   Ready                      3
                     │ ────────────────   ─────────────────   ━━━━━━━━━━━━━━━━━━━━━━━━━   ────────────────────────────
▌ 1  shop ▾          │╭─ · 23 ──── 1m ─╮ ╭─ ⠋ 22 ───── 0s ─╮ ┏━ ? 18 · app ━ #52 ━━━━━━┓ ╭─ ✓ 11 · app ────────── 5h ─╮
▌    ?8  ▸5  ·1  ✓3  ││ Update the ch… │ │ Show unread me… │ ┃ Add rate limiting to t… ┃ │ Use the new logger in the… │
▌                    ││ waits for a s… │ │ setup           │ ┃ every check passed, bu… ┃ │ every check passed         │
▌   11 app           │╰────────────────╯ ╰─────────────────╯ ┗ ✓agent ✗gates ?you ·PR ━┛ ╰ ✓agent ✓gates -you ·PR ────╯
▌      ?6 ▸4 ·1 ✓2   │
▌                    │                   ╭─ ⠋ 21 ──── 21m ─╮ ╭─ ? 16 · app ────── 50m ─╮ ╭─ ✓ 10 · app ────────── 1d ─╮
▌   12 api           │                   │ Rework the set… │ │ Regenerate the API cli… │ │ Remove the unused feature… │
▌      ?2  ▸1  ✓1    │                   │ the agent works │ │ every check passed, bu… │ │ every check passed         │
                     │                   ╰─────────────────╯ ╰ ✓agent ✗gates ?you ·PR ─╯ ╰ ✓agent ✓gates -you ·PR ────╯
  2  website         │
     ✓1              │                   ╭─ ⠋ 20 ───── 8m ─╮ ╭─ ? 14 · app ─ #55 ──────╮ ╭─ ✓ 4 · api ─────────── 1h ─╮
                     │                   │ Sort the searc… │ │ Fix the crash when the… │ │ Task number 4              │
  3  docs            │                   │ the agent works │ │ the task changed nothi… │ │ all checks passed          │
     no open tasks   │                   ╰─────────────────╯ ╰ ✓agent ✓gates ?you ·PR ─╯ ╰ ✓agent ✓gates -you ·PR ────╯
```

## In the list

A group is a heading with its projects indented under it. The row of the group has the numbers of all its projects together. The list has the order in which you added the projects, and a group stands where its first project would.

The numbers go from the top. A group, or a project in no group, has one digit. A project in a group has two: `11` and `12` are the first two projects of group `1`, and the next entry is `2`. Beyond nine entries, or nine projects in a group, there is no number.

`ctrl+p` goes to the list, or `h` from the first column. Then:

| Key | What it does |
|---|---|
| `1` | Shows the board of the group at once. A second digit within 2 seconds goes on to the project: `1` `2` is project `12` |
| `j`, `k`, `down`, `up` | Shows the next or the previous group or project |
| `enter` | Goes to the board that is shown |
| `i` | Talks with [the lead](lead.md) of the group or the project |
| `z` | Hides the projects of the group, or lists them again. A click on `▾` or `▸` does the same |
| `e` | On a project, its name and its group. On a group, the name of the group |
| `D` | On a group, removes only the group. Its projects stay in Nook, with their tasks |
| `s` | [Stops](projects.md#stopping) one project. Choose it first, because a group cannot be stopped |
| `r` | Allows [the automatic retries](stopped-retries.md) of one project again. Choose it first too |

A group that is folded has the marks of its projects: `●`, `!`, `■`, and `□`. While the board of one of its projects is shown, the projects are listed.

**From the board, hold `ctrl` while you type the number**, and you do not have to go to the list first. `ctrl+1` shows the board of group `1` at once, and `ctrl+2` within 2 seconds goes on to project `12`. Hold `ctrl` for both digits: without it, a digit on the board begins the number of a task. [Not every terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal). `ctrl+p` and then the number, such as `1` `2`, works in all of them.

`ctrl+j` and `ctrl+k` go to the next and the previous group or project, from the list and from the board. `ctrl+down` and `ctrl+up` do the same.

**On macOS, `ctrl+up` and `ctrl+down` do not reach the terminal**, because Mission Control and App Exposé take them. `ctrl+j` and `ctrl+k` always work. To free the arrows, turn the two shortcuts off in System Settings, Keyboard, Keyboard Shortcuts, Mission Control.

## Changing a group

`e` on a project opens its dialog, and `tab` goes to the row of the group. A list of the groups opens under it, with a check on the current one.

Here `sh` was typed for the project `docs`, which is in no group:

```text
╭─ Project docs ─────────────────────────────────────────── ✕ ─╮
│ name     docs                                                │
│ folder   /code/docs                                          │
│                                                              │
│ group    sh                                                  │
│            shop                                              │
│            new group “sh”                                    │
│          ✓ no group                                          │
│ A project is in one group at most. Its board shows the tasks │
│ of its projects together.                                    │
│                                                              │
│  enter save   esc cancel   ↑ ↓  choose    tab  name          │
╰──────────────────────────────────────────────────────────────╯
```

- Typing filters the list. `up` and `down` choose, and so does a click.
- If no group has the name that you typed, `new group “name”` makes one.
- `no group` takes the project out.
- `enter` saves the name of the project and its group together.

The dialog of a project and that of a group also say [what the lead may do without being asked](projects.md). Those rows are not shown while the list of the groups is open.

A group whose last project leaves is removed, and a message says so. Two groups cannot have names that look the same, such as `shop`, `Shop`, and `ＳＨＯＰ`.

A change on the command line, or in another terminal UI, shows at once. If the group whose board you look at is removed, you see the board of the project of the chosen card.

## The board of a group

The board has the tasks of all projects of the group, and each card names its project: `18 · app`. A narrow card leaves the name out. The first row says how many projects there are: `shop group of 2`.

- **A task is known by its project and its number.** Two projects can both have a task 3. If you type `3`, the next one from the chosen card is chosen, and a message says of which project it is. `/3` finds the others.
- **What you do to a card goes to its project.** The title of each dialog names it.
- **A new task needs a project.** The dialog has a row for it, which begins with the project of the chosen card. `tab` goes to the row, and `←` and `→` choose another project. The agents, the issues, and the tasks to wait for are those of the project. If the project does not have the agent that you marked, the dialog says which one is taken instead before anything starts. If you marked issues of two projects, the tasks of the chosen one start first, and the dialog opens again for the other. After that, you see the task that you started, or your conversation with it.
- `tab`, the search, the closed tasks, and the numbers in the first row are about all projects of the group.
- If a project of the group is stopped, or not followed, the second row names it. A project whose [automatic retries are stopped](stopped-retries.md) is named there too, or in the row below if there is something to say about both.

## On the command line

| Command | What it does |
|---|---|
| `nook group add <NAME> [PROJECT]…` | Makes a group of these projects, or of the project of the current directory |
| `nook group rename <GROUP> <NAME>` | Changes the name of a group |
| `nook group remove <GROUP>` | Removes a group. Its projects and their tasks stay |
| `nook group list` | Lists the groups and their projects |
| `nook project join <GROUP> [PROJECT]` | Moves a project into a group that exists |
| `nook project leave [PROJECT]` | Takes a project out of its group |
| `nook lead --group <GROUP>` | Talks with [the lead of the group](../lead.md#the-lead-of-a-group), which reads all its projects and makes tasks in them |

If a project leaves the group, or the group is removed, the conversation with the lead of the group ends, also in the middle of an answer. It can [still be read](../lead.md#the-lead-of-a-group).

`nook project join` never makes a group. For a name that no group has, it says which groups there are and how to make one.

The groups are in `~/.nook/projects.toml`, beside the projects.
