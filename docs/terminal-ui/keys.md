# Change the keys

You can change the keys of the board and of every window in `~/.nook/ui.toml`, the file with [the settings of the screen](settings.md). A few lines are enough: what the file leaves out keeps its default.

```toml
[keys.board]                           # for the board and all windows
approve = "w"                          # one key
next_project = ["ctrl+n", "ctrl+down"] # or several
usage = []                             # or none

[keys.projects]                        # only for the list of projects
add_project = "+"
```

A change applies at once, also while a dialog or the list of keys is open, and the terminal UI says what it took. Every place that names a key has the one in use: the row of keys, the list after `space`, the help, `then`, and messages such as "Press q again to leave nook." With several keys, they name the first. `nook ui` prints every action with its keys and where they come from.

## Where they count

| Table | Where its keys count |
|---|---|
| `[keys.board]` | On the board, and in every window whose own table has no line about the action |
| `[keys.details]` | In [the details of a task](details.md) |
| `[keys.closed]` | In the list of [the closed tasks](closed-tasks.md), and in a conversation that you read there |
| `[keys.talk]` | In [the conversation with an agent](talking.md), after `ctrl+g` |
| `[keys.lead]` | In [the conversation with a lead](lead.md), after `ctrl+g` |
| `[keys.projects]` | In [the list of projects](projects.md), while it has the keys |

An action has the same name everywhere. So one line in `[keys.board]` changes `down` or `help` for the whole terminal UI, and a line in the table of a window changes it only there. An action that only one window has, such as `clear`, can be in the table of that window or in `[keys.board]`.

```toml
[keys.board]
down = "ctrl+n" # everywhere
up = "ctrl+y"

[keys.talk]
down = "e"      # but not in a conversation with an agent
decided = "x"
```

These keys cannot be changed:

- **`ctrl+c` twice** leaves Nook, and **`esc`** goes back or closes. So no file can shut you in.
- **`ctrl+g`** stops the typing in a conversation. While you type to an agent or a lead, all other keys are its own.
- **The numbers.** `0` to `9` choose a task or a project by its number, also with `ctrl` in the list.
- **The keys of a dialog, of the help, and of the list of keys.** Most of them have a field in which each letter is text, and the others name their few keys on their buttons.

## Two keys one after the other

With a space between them, an action has two keys. The first one does nothing alone, so one key can begin several:

```toml
[keys.board]
approve = "x a"
reject = "x r"
retry = ["T", "x t"]
```

After the first key, the last row names what can follow it, also with [`hints = false`](settings.md#without-the-row-of-keys). A click on a name there does the same as its key. It waits as long as you want.

- **Any other key ends it and does nothing else,** such as `esc` or a number. So do a click elsewhere and pasted text.
- **The first key again goes on waiting,** so you can hold it. But holding `x` also presses `"x x"`, because a terminal sends the same for both.
- **If what you pressed the first key for is gone meanwhile,** because the window has closed or another task is chosen, the second key does nothing. Only `talk_to_task`, `talk_to_project`, and `talk_to_group` stay with those that the row names, also if you choose another task.
- **If `menu` or `help` has two keys, `esc` closes the list or the help.** The same two keys do not.
- **A key cannot be an action and the beginning of two keys** in the same window. The rules are those for [one key for two actions](#one-key-for-two-actions). For example, `fix` has `f`, so `retry = "f x"` leaves `fix` without a key, and a message says so.

## Who to talk to

On the board, `talk` is always followed by one more key, which says to whom. `talk_to_task`, `talk_to_project`, and `talk_to_group` are `i t`, `i p`, and `i g`, and they follow the key of `talk`: with `talk = "w"`, they are `w t`, `w p`, and `w g`. Each can have another key, after `talk` or without it:

```toml
[keys.board]
talk_to_project = "L" # the lead of the project at once
talk_to_group = "i r"
```

Other actions of only the board can follow `talk` too, such as `waiting_issues = "i w"`. In `[keys.board]`, `talk` itself needs a single key. With `talk = []`, the three have no key either until each gets a line, and you choose them in the list after `space`.

## How a key is written

- A character as it is, such as `"a"`, `"A"`, or `"?"`. A capital letter is the one with shift.
- One of `space`, `enter`, `tab`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, and `f1` to `f12`.
- With `ctrl+` before a small letter, `space`, or an arrow, with `alt+` before a small letter or a digit, and `shift+tab`. On macOS, many terminals write a special character with the option key until a setting of theirs makes it `alt`, and then a key with `alt+` does nothing.

## What cannot be used

Such a line is left out, the action has its default, and the rest of the file counts. The terminal UI names the first line and why, when it starts and when the file changes. `nook ui --check` names all of them.

- A name that is unknown, a name that does nothing in the window of its table, or a key that is none.
- A key that a terminal does not send apart from another one: `ctrl+i` is `tab`, `ctrl+m` is `enter`, and `ctrl+[` is `esc`. The same is true for combinations that only some terminals send, such as `ctrl+enter`.
- `ctrl` with an arrow alone, because macOS keeps `ctrl+up`, `ctrl+down`, `ctrl+left`, and `ctrl+right` for itself. Beside another key, they are fine.
- `esc` and `ctrl+c`.
- A number or `ctrl+g` for an action that is possible where that is fixed. The message says where.
- More than two keys one after the other.

## One key for two actions

One key does one thing in each window. In two windows, it can do two things. So two actions that are never possible in the same window, such as `approve` and `fold`, can always have the same key.

For actions that are possible in the same window:

- **If two lines of one table have the same key,** the first one counts, and the second is left out. `new` and `next_match` can share a key: during a search it goes to the next match.
- **If a line of `[keys.board]` and one of a window have the same key** for two actions, that of the window counts there. The other one still counts everywhere else, and the message says where it does not.
- **If a line has the default of another action,** the line wins. The other action keeps the rest of its keys. If it has none left, or only one that macOS keeps, the terminal UI and `nook ui --check` say so, and in which window if it is not so in all. You can still choose it in the list after `space`, or click it. Give it another key, or `[]` if you want none.
- **Two actions can change places:** give each the key of the other.

A line of `[keys.board]` takes its key from the default of such an action in all windows, also in those where its own action does nothing. With `usage = "a"`, `a` no longer approves on the board, and also not in the details of a task. A line in the table of a window takes it only there.

## For only one of the two

Each table can also be there for only the terminal UI, such as `[tui.keys.board]` or `[tui.keys.talk]`, and wins over all tables without `tui`. So a line in `[tui.keys.board]` also wins over one in `[keys.talk]`. `[gui.keys.board]` and the others are for a graphical UI, which does not exist yet: `nook ui --check` looks only at how their keys are written. There, `cmd+` is possible too.

## Every name

The last column says in which tables a name can be besides `[keys.board]`, which can have all of them.

| Name | Default | What it does | Where |
|---|---|---|---|
| `menu` | `space` | the list of keys | all |
| `help` | `?` | the help | all |
| `leave` | `q` | leave nook, pressed twice | board, projects |
| `open` | `enter` | open what is chosen, or go on with it | all |
| `back` | `q` | one step back | details, closed, talk, lead |
| `down` | `j`, `down` | one down | all |
| `up` | `k`, `up` | one up | all |
| `left` | `h`, `left` | to the left, or back from the projects | board, details, projects |
| `right` | `l`, `right` | to the right | board, details, projects |
| `first` | `g`, `home` | to the first, or to the start | all |
| `last` | `G`, `end` | to the last, or to the end | all |
| `half_down` | `ctrl+d` | 3 cards or half of the height down | board, details, closed, talk, lead |
| `half_up` | `ctrl+u` | 3 cards or half of the height up | board, details, closed, talk, lead |
| `next_needing` | `tab` | the next task that needs you | board, details |
| `previous_needing` | `shift+tab` | the one before | board, details |
| `projects` | `ctrl+p` | go to the list of projects, or back | board, projects |
| `next_project` | `ctrl+j`, `ctrl+down` | the next project | board, projects |
| `previous_project` | `ctrl+k`, `ctrl+up` | the previous project | board, projects |
| `switch_list` | `b` | hide or show the list of projects | board, projects |
| `closed` | `v` | the closed tasks | board, closed |
| `usage` | `u` | the usage of your plan | board, projects |
| `waiting_issues` | `A` | the issues that wait for you | board |
| `read_issues` | `S` | read the issues now | board |
| `find` | `/` | find | board, details, closed |
| `next_match` | `n` | the next match, during a search | board, details, closed |
| `previous_match` | `N` | the previous match, during a search | board, details, closed |
| `new` | `n` | a new task | board, details, closed, talk |
| `command` | `:` | type a command | board, details, closed, talk |
| `talk` | `i` | talk to an agent or a lead | all |
| `talk_to_task` | `i t` | talk to the agent of the task | board |
| `talk_to_project` | `i p` | talk to the lead of the project | board |
| `talk_to_group` | `i g` | talk to the lead of the group | board |
| `asked` | `o` | what the task was asked | board, details, closed, talk |
| `page` | `O` | open the pull request or the issue on GitHub | board, details, closed, talk |
| `number` | `P` | show the pull request or the issue | board, details, closed, talk |
| `issue_from_note` | `I` | open an issue from the note | board, details, closed, talk |
| `behind` | `B` | plan what is stuck behind the task | board, details, closed, talk |
| `approve` | `a` | approve | board, details, closed, talk |
| `reject` | `r` | reject | board, details, closed, talk |
| `stop` | `s` | stop the run, or a planned resume | board, details, closed, talk |
| `change` | `C` | change the priority and the earlier tasks | board, details, closed, talk |
| `fix` | `f` | let the agent fix it | board, details, closed, talk |
| `resume` | `t` | resume the conversation | board, details, closed, talk |
| `retry` | `T` | retry in a new conversation | board, details, closed, talk |
| `prompt` | `E` | change what the task is asked | board, details, closed, talk |
| `update` | `U` | bring in what the earlier tasks have now | board, details, closed, talk |
| `recheck` | `c` | run the gates or the checks on GitHub again | board, details, closed, talk |
| `pull_request` | `p` | open a pull request, or push to it | board, details, closed, talk |
| `merge` | `m` | merge the pull request | board, details, closed, talk |
| `close_pull_request` | `X` | close the pull request | board, details, closed, talk |
| `drop` | `D` | drop the task | board, details, closed, talk |
| `other_output` | `e` | the other output of a log | details |
| `other_part` | `d` | the changes or the notes, or the terminal again | talk, lead |
| `decided` | `a` | mark the task as decided, or not | talk |
| `finish` | `f` | end the conversation | talk |
| `clear` | `c` | clear the conversation | lead |
| `add_project` | `n` | add a project | projects |
| `edit_project` | `e` | change the name and the group | projects |
| `stop_project` | `s` | stop the project, or start it again | projects |
| `allow_retries` | `r` | allow the retries of the project again | projects |
| `fold` | `z` | fold or unfold the group | projects |
| `remove_project` | `D` | remove the project or the group | projects |

`stop` and `recheck` each have one key for two things that are never offered at once, as the help says. In a conversation with an agent, `decided` and `finish` count while it is open, and `approve` and `fix` after it has ended, so they can share their keys.
