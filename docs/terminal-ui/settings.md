# The settings of the screen

The settings for your own screen are in one file, `~/.nook/ui.toml`. The terminal UI reads it on the machine where it runs, even when the daemon is [on another machine](another-machine.md). The daemon never reads it.

## The file

The file is [TOML](https://toml.io), and you write it yourself. If there is no file, or if it leaves out a setting, the default applies. This is the whole file with the defaults:

```toml
[notify]
desktop = true # a notification when a task needs you
sound = true   # the bell

[clipboard]
copy = true    # copy the text that you select with the mouse

[screen]
motion = true  # the mark of what runs turns
hints = true   # the last row lists keys
language = "system" # or "en", "ja", "es", "fr", "de"
```

| Setting | With `false` |
|---|---|
| `notify.desktop` | [No notification](notifications.md) is sent to your terminal |
| `notify.sound` | The bell doesn't ring |
| `clipboard.copy` | The mouse [selects nothing](copying.md), and nook never writes the clipboard, not even for an agent |
| `screen.motion` | [The mark](board.md#the-mark-that-turns) of what runs stands still |
| `screen.hints` | [The last row lists no keys](#without-the-row-of-keys) |

`screen.language` is [the language of the screen](#the-language).

- **A change applies at once**, about a second after you save it. The terminal UI tells you what it changed, such as `~/.nook/ui.toml has changed: notify.sound = false.` If another message is there, or a dialog or a field is open, it tells you after that.
- **A wrong line is left out**, and the rest of the file counts. The terminal UI names the first such line and why, when it starts or when the file changes.
  - When the terminal UI starts, the setting is as if the line weren't there.
  - In an open terminal UI, a setting that you have made keeps its value if its line is now wrong or missing, until the whole file is right again. The reason is that a wrong name looks like a missing line.
- **If the file is gone, empty, or not TOML** while the terminal UI is open, the current settings stay, and it says so once. If the terminal UI starts with a file that isn't TOML, nothing in the file counts.
- **It is your personal file**, so a repository can't have these settings in its `nook.toml`, and can't name another file. [nook keeps agents from changing it](../security-model.md#what-an-agent-is-refused), just like `~/.nook/nook.toml`.

The same file has the keys, in `[keys.board]` and a table for each window. [Change the keys](keys.md) has their format and every name. If the line of a key is now wrong or missing, the key goes back to its default at once, even in an open terminal UI.

## The language

The terminal UI speaks English, Japanese, Spanish, French, and German. With `language = "system"`, it takes the language of your terminal: that of `LC_ALL`, or else `LC_MESSAGES`, or else `LANG`. If nook doesn't have that language, it speaks English. To choose one yourself:

```toml
[screen]
language = "ja"
```

What you and your agents write stays as it is, and so do the names of projects, files, and keys. The commands, such as `nook status`, always answer in English.

## For only one of the two

These tables are for the terminal UI and for a graphical one, which doesn't exist yet. If a value is for only one of them, put it in a table of the same name with `tui.` or `gui.` before it. It wins there:

```toml
[notify]
sound = false # for both

[tui.notify]
sound = true  # but the terminal UI rings the bell
```

This works for every table on this page and for [the keys](keys.md#for-only-one-of-the-two). `nook ui` shows what the terminal UI uses, and names the line. In the tables with `gui.`, `nook ui --check` checks only the names and the values.

## Without the row of keys

With `hints = false` under `[screen]`, the last row of the board and of each window lists no keys, and the text above gets one more row. The last row then shows what nook says about your last action, and the fields of `/` and `:`. While there is nothing to say, the board has [the usage of your agents](usage.md) there. The keys work as before: `space` lists them, and `?` opens the help. A dialog still names its own keys.

While you type to an agent in [a conversation](talking.md#the-keys), `space` and `?` go to the agent like every other key. `ctrl+g` stops the typing, which only the hidden row would tell you.

## Look at the settings

```sh
nook ui          # the settings and the keys in use, and where each comes from
nook ui --check  # what is wrong in ~/.nook/ui.toml
```

For each setting and each key, `nook ui` says whether it is the default, or from which line of `ui.toml` it comes. What is wrong goes to the standard error. The command reads the file anew, as a terminal UI that you open now would. One that is already open can differ: it keeps the values from before a mistake in `ui.toml` or from before that file was gone.

`nook ui --check` exits with 1 if something in the file is wrong, and with 0 otherwise, even if there is no file.

Both work on the machine where you run them, even with `--host`, and need no daemon.
