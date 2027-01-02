# Change the keys

You can change the keys of the board and of every window [on a screen](settings.md#change-them-on-a-screen): press `,`, and go to `Keys`. They hold for the terminal UI and for [the app](#in-the-app). They are in `~/.nook/ui.toml`, the file with [the settings of the screen](settings.md), which you can also write yourself. A few lines are enough: what the file leaves out keeps its default.

```toml
[keys.board]                           # for the board and all windows
approve = "w"                          # one key
next_project = ["ctrl+n", "ctrl+down"] # or several
usage = []                             # or none

[keys.projects]                        # only for the list of projects
add_project = "+"
```

A change applies at once, even while a dialog or the list of keys is open, and the terminal UI tells you what it changed. Every place that names a key shows the current one: the row of keys, the list after `space`, the help, `then`, and messages such as "Press q again to leave nook." If an action has several keys, they name the first. `nook ui` prints every action with its keys and where they come from.

## Where they count

| Table | Where its keys count |
|---|---|
| `[keys.board]` | On the board, and in every window whose own table has no line about the action |
| `[keys.details]` | In [the details of a task](details.md) |
| `[keys.closed]` | In the list of [the closed tasks](closed-tasks.md) |
| `[keys.talk]` | In [the conversation with an agent](talking.md), after `ctrl+g` |
| `[keys.lead]` | In [the conversation with a lead](lead.md), after `ctrl+g` |
| `[keys.terminal]` | In [a terminal of your own](terminal.md), after `ctrl+g` |
| `[keys.projects]` | In [the list of projects](projects.md), while it has the keys |

An action has the same name everywhere. So one line in `[keys.board]` changes `down` or `help` for the whole terminal UI, and a line in the table of a window changes it only there. If only one window has an action, such as `clear`, the action can be in the table of that window or in `[keys.board]`.

```toml
[keys.board]
down = "ctrl+n" # everywhere
up = "ctrl+y"

[keys.talk]
down = "e"      # but not in a conversation with an agent
decided = "x"
```

You can't change these keys:

- **`ctrl+c` twice** leaves nook, and **`esc`** goes back or closes. So no file can lock you in.
- **`ctrl+g`** stops the typing in a conversation or a terminal. While you type there, all other keys go to it.
- **The numbers.** `0` to `9` choose a task or a project by its number, and in the list also with `ctrl`.
- **The keys of a dialog, of the help, and of the list of keys.** Most of them have a field in which each letter is text, and the others name their few keys on their buttons.

## Two keys one after the other

If you put a space between two keys, an action needs both. The first one does nothing alone, so one key can begin several:

```toml
[keys.board]
approve = "x a"
reject = "x r"
retry = ["T", "x t"]
```

After the first key, the last row names what can follow it, even with [`hints = false`](settings.md#without-the-row-of-keys). A click on a name there does the same as its key. nook waits as long as you want.

- **Any other key cancels this and does nothing else,** such as `esc` or a number. A click elsewhere and pasted text do the same.
- **If you press the first key again, nook keeps waiting,** so you can hold it. But holding `x` also presses `"x x"`, because a terminal sends the same for both.
- **If what you pressed the first key for is gone by then,** because the window has closed or another task is chosen, the second key does nothing. In the terminal UI, only those that follow `talk` and `terminal` stay with what the row names, even if you choose another task.
- **If `menu` or `help` has two keys, `esc` closes the list or the help.** The same two keys don't.
- **In the same window, a key can't be both an action and the beginning of two keys.** The rules are those for [one key for two actions](#one-key-for-two-actions). For example, `fix` has `f`, so `retry = "f x"` leaves `fix` without a key, and a message says so.

## Who to talk to, and where to open a terminal

On the board, `talk` and `terminal` are always followed by one more key, which chooses whom you talk to, or where the terminal opens. The names that follow them begin with the same key:

| Name | Default | With `talk = "w"` and `terminal = "x"` |
|---|---|---|
| `talk_to_task` | `i t` | `w t` |
| `talk_to_project` | `i p` | `w p` |
| `talk_to_group` | `i g` | `w g` |
| `terminal_of_task` | `! t` | `x t` |
| `terminal_of_project` | `! p` | `x p` |

Each can have another key, after `talk` or `terminal`, or without them:

```toml
[keys.board]
talk_to_project = "L" # the lead of the project at once
```

Other actions that only the board has can follow too, such as `waiting_issues = "i w"`. In `[keys.board]`, `talk` and `terminal` themselves need a single key. With `talk = []`, the three that follow it have no key either until each gets a line, and you choose them in the list after `space`. The same is true for `terminal`.

## How a key is written

- A character as it is, such as `"a"`, `"A"`, or `"?"`. A capital letter means the letter with shift.
- One of `space`, `enter`, `tab`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, and `f1` to `f12`.
- With `ctrl+` before a small letter, `space`, or an arrow, with `alt+` before a small letter or a digit, and `shift+tab`. On macOS, many terminals write a special character with the option key until you change a setting that makes it `alt`. Until then, a key with `alt+` does nothing.

## What cannot be used

If a line can't be used, nook leaves it out, the action has its default, and the rest of the file counts. The terminal UI names the first such line and why, when it starts and when the file changes. `nook ui --check` names all of them. You can't use:

- An unknown name, a name that does nothing in the window of its table, or a key that doesn't exist.
- A key that a terminal can't tell apart from another one: `ctrl+i` is `tab`, `ctrl+m` is `enter`, and `ctrl+[` is `esc`. The same is true for combinations that only some terminals send, such as `ctrl+enter`.
- `ctrl` with an arrow alone, because macOS keeps `ctrl+up`, `ctrl+down`, `ctrl+left`, and `ctrl+right` for itself. Together with another key for the same action, they are fine.
- `esc` and `ctrl+c`.
- A number or `ctrl+g` for an action that is possible where these keys are fixed. The message says where.
- More than two keys one after the other.

## One key for two actions

One key does one thing in each window, but it can do different things in two windows. So two actions that are never possible in the same window, such as `approve` and `fold`, can always have the same key.

For actions that are possible in the same window:

- **If two lines of one table have the same key,** the first one counts, and the second is left out. `new` and `next_match` can share a key: during a search it goes to the next match.
- **If a line of `[keys.board]` and one of a window have the same key** for two actions, the line of the window counts there. The other one still counts everywhere else, and the message says where it doesn't.
- **If a line uses the default key of another action,** the line wins. The other action keeps the rest of its keys. If it has none left, or only one that macOS keeps, the terminal UI and `nook ui --check` say so, and in which window if it isn't so in all. You can still choose the action in the list after `space`, or click it. Give it another key, or `[]` if you want none.
- **Two actions can swap keys:** give each the key of the other.

If a line of `[keys.board]` uses the default key of another action, it takes the key away from that action in all windows, even in those where its own action does nothing. With `usage = "a"`, `a` no longer approves on the board, nor in the details of a task. A line in the table of a window takes the key only there.

## For only one of the two

Each table can also exist for only the terminal UI, such as `[tui.keys.board]` or `[tui.keys.talk]`. It then wins over all tables without `tui`, so a line in `[tui.keys.board]` also wins over one in `[keys.talk]`. `[gui.keys.board]` and the others are for the app. There, `cmd+` is possible too, except for [the keys that the app keeps for itself](#in-the-app), such as `cmd+c` and `cmd+q`. They can't be the second of two keys either.

## In the app

A name does the same in the app as in the terminal UI, with these differences:

- **Only in the terminal UI** are `command`, `issue_from_note`, `other_output`, `other_part`, `edit_project`, and `remove_project`. In the app, `find` finds a task on the board, and in the details of a task `next_match` and `previous_match` go to the next reason and to the one before.
- **These do nothing in some windows of the app:** `menu` works on the board and in the sidebar, `left` and `right` don't work in the details of a task, and `find`, `next_match`, and `previous_match` don't work in the list of closed tasks.
- **After the first of two keys,** choose the second one with the keyboard. A click cancels, also on a name in the last row, and so does another task that becomes the chosen one.
- **These keys are only in the app, and you can't change them:**

| Key | What it does |
|---|---|
| `cmd+n`, `cmd+f` | a new task, and find |
| `cmd+enter` | confirms a dialog |
| `cmd+0`, `cmd+1` to `cmd+9`, and the same with `ctrl` | goes to what needs you in any project, or to the project or group with the number |
| `esc` | goes back, or closes what is in front |
| `cmd+,` | the settings |
| `cmd+w`, `cmd+m`, `ctrl+cmd+f` | closes the window, minimizes it, or makes it full screen |
| `cmd+h`, `alt+cmd+h`, `cmd+q` | hides nook, hides the other apps, or quits nook |
| `cmd+z`, `cmd+Z`, `cmd+x`, `cmd+c`, `cmd+v`, `cmd+a`, `ctrl+cmd+space` | undo, redo, cut, copy, paste, select all, and emoji |

- **These are free for you**, because a line of yours wins over them, also one with two keys that begins with them: `pageup` and `pagedown` scroll, and in the details of a task `w` changes between the review and all details, and `W` between lines and side by side.
- **In a dialog, `tab` and the arrows go through its parts, and `enter` confirms it.** In a list, `j`, `k`, `g`, `G`, and the arrows move.

## Every name

The last column says in which tables a name can be, in addition to `[keys.board]`, which can have all of them.

| Name | Default | What it does | Where |
|---|---|---|---|
| `menu` | `space` | the list of keys | all |
| `help` | `?` | the help | all |
| `leave` | `q` | leave nook, pressed twice | board, projects |
| `open` | `enter` | open what is chosen, or go on with it | all |
| `back` | `q` | one step back | details, closed, talk, lead, terminal |
| `down` | `j`, `down` | one down | all |
| `up` | `k`, `up` | one up | all |
| `left` | `h`, `left` | to the left, or back from the projects | board, details, projects |
| `right` | `l`, `right` | to the right | board, details, projects |
| `first` | `g`, `home` | to the first, or to the start | all |
| `last` | `G`, `end` | to the last, or to the end | all |
| `half_down` | `ctrl+d` | 3 tasks or half of the height down | board, details, closed, talk, lead, terminal |
| `half_up` | `ctrl+u` | 3 tasks or half of the height up | board, details, closed, talk, lead, terminal |
| `next_needing` | `tab` | the next task that needs you | board, details |
| `previous_needing` | `shift+tab` | the one before | board, details |
| `projects` | `ctrl+p` | go to the list of projects, or back | board, projects |
| `next_project` | `ctrl+j`, `ctrl+down` | the next project | board, projects |
| `previous_project` | `ctrl+k`, `ctrl+up` | the previous project | board, projects |
| `switch_list` | `b` | hide or show the list of projects | board, projects |
| `closed` | `v` | the closed tasks | board, closed |
| `usage` | `u` | the usage of your plan | board, projects |
| `update_nook` | `V` | update nook, or look for a new version | board, projects |
| `update_base` | `B` | update the base branch here from GitHub | board, projects |
| `settings` | `,` | the settings and the keys | board, projects |
| `waiting_issues` | `A` | the issues that wait for you | board |
| `read_issues` | `S` | read the issues now | board |
| `find` | `/`, `ctrl+f` | find | board, details, closed |
| `next_match` | `n` | the next match, during a search | board, details, closed |
| `previous_match` | `N` | the previous match, during a search | board, details, closed |
| `new` | `n` | a new task | board, details, closed, talk |
| `command` | `:` | type a command | board, details, closed, talk |
| `talk` | `i` | talk to an agent or a lead | board, details, closed, talk, lead, projects |
| `talk_to_task` | `i t` | talk to the agent of the task | board |
| `talk_to_project` | `i p` | talk to the lead of the project | board |
| `talk_to_group` | `i g` | talk to the lead of the group | board |
| `terminal` | `!` | open a terminal | board, details, talk, terminal, projects |
| `terminal_of_task` | `! t` | open a terminal in the worktree of the task | board |
| `terminal_of_project` | `! p` | open a terminal in the clone of the project | board |
| `asked` | `o` | what the task was asked | board, details, closed, talk |
| `page` | `O` | open the pull request or the issue on GitHub | board, details, closed, talk |
| `issue_from_note` | `I` | open an issue from the note | board, details, closed, talk |
| `approve` | `a` | approve | board, details, closed, talk |
| `reject` | `r` | reject | board, details, closed, talk |
| `stop` | `s` | stop the run, or a planned resume | board, details, closed, talk |
| `change` | `C` | change the priority and the earlier tasks | board, details, closed, talk |
| `fix` | `f` | let the agent fix it | board, details, closed, talk |
| `resume` | `t` | resume the conversation | board, details, closed, talk |
| `retry` | `T` | retry in a new conversation | board, details, closed, talk |
| `prompt` | `E` | change what the task is asked | board, details, closed, talk |
| `update` | `U` | bring in what the earlier tasks have now | board, details, closed, talk |
| `recheck` | `c` | run the gates again | board, details, closed, talk |
| `pull_request` | `p` | open a pull request, or push to it | board, details, closed, talk |
| `merge` | `m` | merge the pull request | board, details, closed, talk |
| `hold_merge` | `M` | keep nook from merging by itself, or let it | board, details, closed, talk |
| `close_pull_request` | `X` | close the pull request | board, details, closed, talk |
| `drop` | `D` | drop the task | board, details, closed, talk |
| `other_output` | `e` | the other output of a log | details |
| `other_part` | `d` | the changes, or the terminal again | talk |
| `decided` | `a` | mark the task as decided, or not | talk |
| `finish` | `f` | end the conversation | talk |
| `clear` | `c` | clear the conversation | lead |
| `close_terminal` | `f` | close the terminal | terminal |
| `add_project` | `n` | add a project | projects |
| `edit_project` | `e` | change the name and the group | projects |
| `stop_project` | `s` | stop the project, or start it again | projects |
| `fold` | `z` | fold or unfold the group | projects |
| `remove_project` | `D` | remove the project or the group | projects |

`stop` and `recheck` each have one key for two things that are never available at the same time, as the help says. In a conversation with an agent, `decided` and `finish` count while it is open, and `approve` and `fix` after it has ended, so they can share their keys.
