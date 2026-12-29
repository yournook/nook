# Change the keys

You can change the keys of the board in `~/.nook/ui.toml`, the file with [the settings of the screen](settings.md). A few lines are enough: what the file leaves out keeps its default.

```toml
[keys.board]
approve = "w"                          # one key
next_project = ["ctrl+n", "ctrl+down"] # or several
usage = []                             # or none
```

A change applies at once, also while a dialog or the list of keys is open, and the terminal UI says what it took. Every place that names a key has the one in use: the row of keys, the list after `space`, the help, `then`, and messages such as "Press q again to leave nook." With several keys, they name the first. `nook ui` prints every action with its keys and where they come from.

## Where they count

The names are those of the board. Where the same action is also possible somewhere else, such as `approve` in the details of a task or `help` in the list of projects, it has the same key there.

These keys cannot be changed yet:

- **What a window has for itself**, such as `j`, `k`, and `q` in the details of a task, everything in a dialog, the actions of the list of projects, and the keys of a conversation. `ctrl+g` stops the typing there.
- **The numbers.** `0` to `9` choose a task or a project by its number, also with `ctrl` in the list.
- **What you press after `talk`:** `t`, `p`, and `g`.

Two keys always stay: `ctrl+c` twice leaves Nook, and `esc` goes back or closes. So no file can shut you in. While you type to an agent, all keys but `ctrl+g` are its own.

## How a key is written

- A character as it is, such as `"a"`, `"A"`, or `"?"`. A capital letter is the one with shift.
- One of `space`, `enter`, `tab`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, and `f1` to `f12`.
- With `ctrl+` before a small letter, `space`, or an arrow, with `alt+` before a small letter or a digit, and `shift+tab`. On macOS, many terminals write a special character with the option key until a setting of theirs makes it `alt`, and then a key with `alt+` does nothing.

## What cannot be used

Such a line is left out, the action has its default, and the rest of the file counts. The terminal UI names the first line and why, when it starts and when the file changes. `nook ui --check` names all of them.

- A name that is unknown, or a key that is none.
- A key that a terminal does not send apart from another one: `ctrl+i` is `tab`, `ctrl+m` is `enter`, and `ctrl+[` is `esc`. The same is true for combinations that only some terminals send, such as `ctrl+enter`.
- `ctrl` with an arrow alone, because macOS keeps `ctrl+up`, `ctrl+down`, `ctrl+left`, and `ctrl+right` for itself. Beside another key, they are fine.
- `esc` and `ctrl+c`.
- A key that a window has for itself, if the action is possible there. The message says where.
- Two keys one after the other, such as `"x a"`. They are not possible yet.

## One key for two actions

- **If two lines have the same key,** the first one counts, and the second is left out. Only `new` and `next_match` can share a key: during a search it goes to the next match.
- **If a line has the default of another action,** the line wins. The other action keeps the rest of its keys. If it has none left, or only one that macOS keeps, the terminal UI and `nook ui --check` say so. You can still choose it in the list after `space`, or click it. Give it another key, or `[]` if you want none.
- **Two actions can change places:** give each the key of the other.

## For only one of the two

A key in `[tui.keys.board]` is only for the terminal UI and wins there over one in `[keys.board]`. `[gui.keys.board]` is for a graphical UI, which does not exist yet: `nook ui --check` looks only at how its keys are written. There, `cmd+` is possible too.

## Every name

| Name | Default | What it does |
|---|---|---|
| `menu` | `space` | the list of keys |
| `help` | `?` | the help |
| `leave` | `q` | leave nook, pressed twice |
| `open` | `enter` | open the task |
| `down` | `j`, `down` | the next card |
| `up` | `k`, `up` | the previous card |
| `left` | `h`, `left` | the column at the left, or the projects |
| `right` | `l`, `right` | the column at the right |
| `first` | `g`, `home` | the first card |
| `last` | `G`, `end` | the last card |
| `half_down` | `ctrl+d` | 3 cards down |
| `half_up` | `ctrl+u` | 3 cards up |
| `next_needing` | `tab` | the next task that needs you |
| `previous_needing` | `shift+tab` | the one before |
| `projects` | `ctrl+p` | go to the list of projects, or back |
| `next_project` | `ctrl+j`, `ctrl+down` | the next project |
| `previous_project` | `ctrl+k`, `ctrl+up` | the previous project |
| `switch_list` | `b` | hide or show the list of projects |
| `closed` | `v` | the closed tasks |
| `usage` | `u` | the usage of your plan |
| `waiting_issues` | `A` | the issues that wait for you |
| `read_issues` | `S` | read the issues now |
| `find` | `/` | find |
| `next_match` | `n` | the next match, during a search |
| `previous_match` | `N` | the previous match, during a search |
| `new` | `n` | a new task |
| `command` | `:` | type a command |
| `talk` | `i` | talk to an agent or a lead |
| `asked` | `o` | what the task was asked |
| `page` | `O` | open the pull request or the issue on GitHub |
| `number` | `P` | show the pull request or the issue |
| `issue_from_note` | `I` | open an issue from the note |
| `behind` | `B` | plan what is stuck behind the task |
| `approve` | `a` | approve |
| `reject` | `r` | reject |
| `stop` | `s` | stop the run, or a planned resume |
| `change` | `C` | change the priority and the earlier tasks |
| `fix` | `f` | let the agent fix it |
| `resume` | `t` | resume the conversation |
| `retry` | `T` | retry in a new conversation |
| `prompt` | `E` | change what the task is asked |
| `update` | `U` | bring in what the earlier tasks have now |
| `recheck` | `c` | run the gates or the checks on GitHub again |
| `pull_request` | `p` | open a pull request, or push to it |
| `merge` | `m` | merge the pull request |
| `close_pull_request` | `X` | close the pull request |
| `drop` | `D` | drop the task |

`stop` and `recheck` each have one key for two things that are never offered at once, as the help says.
