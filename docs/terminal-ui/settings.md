# The settings of the screen

What you choose for your own screen is in one file, `~/.nook/ui.toml`. The terminal UI reads it on the machine where it runs, also when the daemon is [on another machine](another-machine.md). The daemon never reads it.

## The file

The file is [TOML](https://toml.io), and you write it yourself. Without it, or for a setting that it leaves out, the default counts. This is the whole file with the defaults:

```toml
[notify]
desktop = true # a notification when a task needs you
sound = true   # the bell

[clipboard]
copy = true    # copy the text that you select with the mouse

[screen]
motion = true  # the mark of what runs turns
hints = true   # the last row lists keys
```

| Setting | With `false` |
|---|---|
| `notify.desktop` | [No notification](notifications.md) is sent to your terminal |
| `notify.sound` | The bell does not ring |
| `clipboard.copy` | The mouse [selects nothing](copying.md), and Nook never writes the clipboard, also not for an agent |
| `screen.motion` | [The mark](board.md#the-mark-that-turns) of what runs stands still |
| `screen.hints` | [The last row lists no keys](#without-the-row-of-keys) |

- **A change applies at once**, about a second after you save it. The terminal UI says what it took, such as `~/.nook/ui.toml has changed: notify.sound = false.` If another message is there, or a dialog or a field is open, it says so after that.
- **A line that is wrong is left out**, and the rest of the file counts. The terminal UI names the first such line and why, when it starts or when the file changes. At the start, the setting is as if the line was not there. In an open terminal UI, a setting that you have made keeps its value if its line is wrong or missing now, until the whole file is right again: a wrong name looks like a line that is missing.
- **If the file is gone, empty, or no TOML** while the terminal UI is open, the settings in use stay, and it says so once. When it starts with a file that is no TOML, nothing in the file counts.
- **It belongs to you**, so a repository cannot have these settings in its `nook.toml`, and cannot name another file. [An agent is kept from changing it](../security-model.md#what-an-agent-is-refused) as it is from changing `~/.nook/nook.toml`.

The same file has the keys, in `[keys.board]` and a table for each window. [Change the keys](keys.md) has their format and every name. A key whose line is wrong or missing now is the default at once, also in an open terminal UI.

## For only one of the two

These tables are for the terminal UI and for a graphical one, which does not exist yet. A value that only one of them uses goes in a table of the same name with `tui.` or `gui.` before it, and wins there:

```toml
[notify]
sound = false # for both

[tui.notify]
sound = true  # but the terminal UI rings the bell
```

This works for every table on this page and for [the keys](keys.md#for-only-one-of-the-two). `nook ui` shows what the terminal UI uses, and names the line. A value for only the terminal UI also wins over [the old place](#the-old-place), and `nook ui --move` leaves it as it is. Of the tables with `gui.`, `nook ui --check` checks only the names and the values.

## Without the row of keys

With `hints = false` under `[screen]`, the last row of the board and of each window lists no keys, and the text above gets one row more. What Nook says about your last action, and the fields of `/` and `:`, are then in the last row. While it says nothing, the board has [the usage of your agents](usage.md) there. The keys work as before: `space` lists them, and `?` opens the help. A dialog still names its own keys.

While you type to an agent in [a conversation](talking.md#the-keys), these two go to the agent like every other key. `ctrl+g` stops the typing, which only the hidden row would tell you.

## Look at the settings

```sh
nook ui          # the settings and the keys in use, and where each comes from
nook ui --check  # what is wrong in ~/.nook/ui.toml
nook ui --move   # move the settings from the old place
```

`nook ui` says for each setting and each key whether it is the default, or from which line of `ui.toml` or from the old place it comes. What is wrong goes to the standard error. It reads both files anew, as a terminal UI that you open now would. One that is open already can differ: it keeps the values from before a mistake in `ui.toml` or from before that file was gone, and it does not notice [a change in the old place](#the-old-place) at once.

`nook ui --check` exits with 1 if something in the file is wrong, and with 0 otherwise, also if there is no file.

All three work on the machine where you run them, also with `--host`, and need no daemon.

## The old place

These settings were in `~/.nook/nook.toml` before, except for `hints`. There they still count, but a value in `ui.toml` wins. The terminal UI says when it starts that they are there. A change there applies when you open `nook` again, or with the next change of `ui.toml`.

`nook ui --move` moves them and says what it did. The comments right above a table, and those in it up to its last setting, move too. All others stay where they are.

- **If a setting has another value in each file**, nothing is moved, and the message names both lines. Take out the one that you do not want.
- **If it is stopped in between**, nothing is lost: `ui.toml` is complete before the settings leave `nook.toml`. Run it again.
- **A link stays a link.** The file that it leads to changes.
- **Nothing is moved** if one of the files is read only, has a second name on the disk (a hard link), would get another owner or group, for example with `sudo`, is not valid, or changes meanwhile, or if a setting is not below a line such as `[notify]`. The message says which it is. An access control list (ACL) of the files is not kept.
