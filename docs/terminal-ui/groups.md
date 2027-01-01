# Groups of projects

One product often consists of several repositories. Put their projects into a group, and one board shows the tasks of all of them.

A project is in one group at most, and a group can't contain other groups. A group never changes a task, a worktree, or a repository.

This is the board of the group `shop`, with the projects `app` and `api` under it in the list:

```text
 shop group of 2  ? Help                                                                     8 need you  5 of 8 running
                     │
  Projects           │ Queued         1   Working         5   Needs you               8   Ready                      3
                     │ ────────────────   ─────────────────   ━━━━━━━━━━━━━━━━━━━━━━━━━   ────────────────────────────
▌ 1  shop ▾          │╭─ · 23 ──── 1m ─╮ ╭─ ⠋ 22 ───── 0s ─╮ ┏━ ? 18 · app ━ #52 ━━━━━━┓ ╭─ ✓ 11 · app ────────── 5h ─╮
▌    ?8  ▸5  ·1  ✓3  ││ Update the ch… │ │ Show unread me… │ ┃ Add rate limiting to t… ┃ │ Use the new logger in the… │
▌                    ││ Waits for a s… │ │ Setup           │ ┃ Specs are approved … +4 ┃ │ Every check passed         │
▌   11 app           │╰────────────────╯ ╰─────────────────╯ ┗ ✓Agent ✗Gates ?You ·PR ━┛ ╰ ✓Agent ✓Gates -You ·PR ────╯
▌      ?6 ▸4 ·1 ✓2   │
▌                    │                   ╭─ ⠋ 21 ──── 21m ─╮ ╭─ ? 16 · app ────── 50m ─╮ ╭─ ✓ 10 · app ────────── 1d ─╮
▌   12 api           │                   │ Rework the set… │ │ Regenerate the API cli… │ │ Remove the unused feature… │
▌      ?2  ▸1  ✓1    │                   │ The agent works │ │ lint: passed before, e… │ │ Every check passed         │
                     │                   ╰─────────────────╯ ╰ ✓Agent ✗Gates ?You ·PR ─╯ ╰ ✓Agent ✓Gates -You ·PR ────╯
  2  website         │
     ✓1              │                   ╭─ ⠋ 20 ───── 8m ─╮ ╭─ ? 14 · app ─ #55 ──────╮ ╭─ ✓ 4 · api ─────────── 1h ─╮
                     │                   │ Sort the searc… │ │ Fix the crash when the… │ │ Task number 4              │
  3  docs            │                   │ The agent works │ │ The task changed nothi… │ │ All checks passed          │
     No open tasks   │                   ╰─────────────────╯ ╰ ✓Agent ✓Gates ?You ·PR ─╯ ╰ ✓Agent ✓Gates -You ·PR ────╯
```

## In the list

A group is a heading with its projects indented under it. The row of the group has the combined numbers of all its projects. The list is in the order in which you added the projects, and a group stands where its first project would.

The entries are numbered from the top. A group, or a project in no group, has one digit. A project in a group has two: `11` and `12` are the first two projects of group `1`, and the next entry is `2`. Beyond nine entries, or nine projects in a group, there is no number.

To go to the list, press `ctrl+p`, or `h` from the first column. Then:

| Key | What it does |
|---|---|
| `1` | Shows the board of the group at once. A second digit within 2 seconds goes on to the project: `1` `2` is project `12` |
| `j`, `k`, `down`, `up` | Shows the next or the previous group or project |
| `enter` | Goes to the board that is shown |
| `i` | Talks with [the lead](lead.md) of the group or the project |
| `z` | Hides the projects of the group, or lists them again. A click on `▾` or `▸` does the same |
| `e` | On a project, its name and its group. On a group, the name of the group |
| `D` | On a group, removes only the group. Its projects stay in nook, with their tasks. The conversation with its lead ends, and nook refuses this while that lead is working |
| `s` | [Stops](projects.md#stopping) one project. Choose it first, because you can't stop a group |

A folded group has the marks of its projects: `●`, `!`, and `■`. While the board of one of its projects is shown, the projects are listed.

**From the board, hold `ctrl` while you type the number**, so that you don't have to go to the list first. `ctrl+1` shows the board of group `1` at once, and `ctrl+2` within 2 seconds goes on to project `12`. Hold `ctrl` for both digits: without it, a digit on the board begins the number of a task. [Not every terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal). `ctrl+p` and then the number, such as `1` `2`, works in all of them.

`ctrl+j` and `ctrl+k` go to the next and the previous group or project, from the list and from the board. `ctrl+down` and `ctrl+up` do the same.

**On macOS, `ctrl+up` and `ctrl+down` don't reach the terminal**, because Mission Control and App Exposé take them. `ctrl+j` and `ctrl+k` always work. To free the arrows, turn the two shortcuts off in System Settings, Keyboard, Keyboard Shortcuts, Mission Control.

## Changing a group

Press `e` on a project to open its dialog, and then `tab` to go to the row of the group. A list of the groups opens under it, with a check on the current one.

In this example, somebody typed `sh` for the project `docs`, which is in no group:

```text
╭─ Project docs ─────────────────────────────────────────── ✕ ─╮
│ Name     docs                                                │
│ Folder   /code/docs                                          │
│                                                              │
│ Group    sh                                                  │
│            shop                                              │
│            New group “sh”                                    │
│          ✓ No group                                          │
│ A project is in one group at most. Its board shows the tasks │
│ of its projects together.                                    │
│                                                              │
│  enter Save   esc Cancel   ↑ ↓  Choose    tab  Name          │
╰──────────────────────────────────────────────────────────────╯
```

- Type to filter the list. Choose with `up` and `down`, or with a click.
- If no group has the name that you typed, `New group “name”` makes one.
- `No group` takes the project out.
- `enter` saves the name of the project and its group together.

When the last project leaves a group, nook removes the group, and a conversation with [its lead](lead.md) ends. The dialog says so before, and a message afterwards. Two groups can't have names that look the same, such as `shop`, `Shop`, and `ＳＨＯＰ`.

If you change a group on the command line, or in another terminal UI, you see the change at once. If the group whose board you are looking at is removed, you see the board of the project of the chosen task.

## The board of a group

The board has the tasks of all projects of the group, and each card names its project: `18 · app`. A narrow card leaves the name out. The first row says how many projects there are: `shop group of 2`.

- **A task is identified by its project and its number.** Two projects can both have a task 3. If you type `3`, you choose task 3 of the project of the chosen task. For a task of another project, go to that project first, for example with `ctrl` and its number, and then type the number of the task. You can also choose one of its cards with the arrows. `/3` finds the tasks 3 of all projects of the group.
- **What you do to a task applies to its project.** The title of each dialog names the project.
- **A new task needs a project.** The dialog has a row for it, which begins with the project of the chosen task. `tab` goes to the row, and `←` and `→` choose another project. The agents, the issues, and the tasks to wait for are those of the project. If the project doesn't have the agent that you marked, the dialog tells you which one it uses instead before anything starts. After that, you see the task that you started, or your conversation with it.
- `tab`, the search, the closed tasks, and the numbers in the first row cover all projects of the group.
- If a project of the group is stopped, or not followed, the second row names it.

## On the command line

| Command | What it does |
|---|---|
| `nook group add <NAME> [PROJECT]…` | Makes a group of these projects, or of the project of the current directory |
| `nook group rename <GROUP> <NAME>` | Changes the name of a group |
| `nook group remove <GROUP>` | Removes a group. Its projects and their tasks stay |
| `nook group list` | Lists the groups and their projects |
| `nook project join <GROUP> [PROJECT]` | Moves a project into an existing group |
| `nook project leave [PROJECT]` | Takes a project out of its group |

`nook project join` never makes a group. If no group has the name, it says which groups there are and how to make one.

The groups are in `~/.nook/projects.toml`, beside the projects.
