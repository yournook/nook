# The settings of the screen

You change the language, the notifications, the keys, and the rest of your own screen [on a screen of nook](#change-them-on-a-screen) or in one file, `~/.nook/ui.toml`. Both are the same: the screen writes that file. It holds for the terminal UI and for the app.

They read it on the machine where they run, even when the daemon is [on another machine](another-machine.md). The daemon never reads it.

## Change them on a screen

Press `,` on the board, or choose `Settings` in the list after `space`. The window has four parts: `General`, `Notifications`, `Copying`, and `Keys`. A change holds at once.

| Key | What it does |
|---|---|
| `tab`, `h`, `l` | goes to the next part, or to the one before |
| `enter`, `space` | turns a setting on or off, opens its choices, or sets a key |
| `o` | [only for the terminal, or for both again](#for-only-one-of-the-two) |
| `/` | finds an action among the keys |
| `+` | gives an action one more key |
| `d` | gives an action its default keys back, if it has others |
| `esc`, `q` | goes back, or closes the window |

- **The languages have their own names there**, such as `日本語` and `Deutsch`, so you find yours on a screen that you can't read.
- **To set a key**, press `enter` and then the key. If something else has it, the window says what, and takes it from there only if you press `enter` again. `esc` gives up. For [two keys one after the other](keys.md#two-keys-one-after-the-other), press both.
- **The colors** are those of your terminal. `Appearance` is for the app.

At the end of `Keys`, `All keys back to the default` takes away all your lines for keys, except those for only the app. It shows first what changes, also in the app.

Two settings in `General` aren't about the screen, and always about the machine in front of you:

- **`Start the daemon at login`** does the same as [`nook daemon install`](../install.md#start-it-when-you-log-in). If another nook starts at login, the window says so, and turning it on starts this one instead.
- **`Merge by itself`** [lets nook merge](pull-requests.md#let-nook-merge) what passed everything, and it changes `auto_merge` in `~/.nook/nook.toml` instead of `ui.toml`. The `nook.toml` of each project has to ask for it too, and nook doesn't write that one.

At the end of `General`, `Take over from the app` gives the terminal UI all settings and keys of the app. It shows each old and new value first. After that, both have the same.

### In the app

Press `cmd+,`, or choose `Settings` in the menu of the app or under `More`. The window has the same four parts and the same keys, and a click does what `enter` does.

- **`…` on a row** makes it [only for the app](#for-only-one-of-the-two). For a key, it also adds one more or goes back to the default.
- **`Take over from the terminal`** is at the end of `General`.
- **If the key that you press already does something in the app,** such as [`w` in the details of a task](keys.md#in-the-app), the window says so and asks first.
- **If a line of the file is wrong,** the window says which one and why above the settings. `Open the file` opens it in your editor.

The app has no row of keys, so `screen.hints` is missing there. `screen.appearance` and `menu_bar.keep` are only there.

### What is written

nook changes only the line in question. If that action takes its key from another one, it changes the line of that one too. A change for only one of the two never touches the other. Your comments, the order, and everything else in the file stay. It doesn't write a file that isn't TOML or that it can't read, and the window says what to correct.

## The file

The file is [TOML](https://toml.io), and you can write it yourself too. If there is no file, or if it leaves out a setting, the default applies. This is the whole file with the defaults:

```toml
[notify]
desktop = true # a notification when a task needs you
sound = true   # the bell, or the alert sound of macOS

[clipboard]
copy = true    # copy the text that you select with the mouse

[screen]
motion = true  # the mark of what runs turns
hints = true   # the last row lists keys
language = "system"   # or "en", "ja", "es", "fr", "de"
appearance = "system" # or "light", "dark": the colors of the app

[menu_bar]
keep = true    # the app goes on there when its window is closed
```

| Setting | With `false` |
|---|---|
| `notify.desktop` | [No notification](notifications.md) comes |
| `notify.sound` | The bell doesn't ring, and the app makes no sound |
| `clipboard.copy` | The mouse [selects nothing](copying.md) in the terminal UI, and nook never writes the clipboard for an agent |
| `screen.motion` | [The mark](board.md#the-mark-that-turns) of what runs stands still |
| `screen.hints` | [The last row lists no keys](#without-the-row-of-keys) |
| `menu_bar.keep` | The app quits when you close its window |

`screen.language` is [the language of the screen](#the-language). `screen.appearance` and `menu_bar.keep` are only for the app, and `screen.hints` is only for the terminal UI.

- **A change applies at once**, about a second after you save it. The terminal UI tells you what it changed, such as `~/.nook/ui.toml has changed: notify.sound = false.` If another message is there, or a dialog or a field is open, it tells you after that.
- **A wrong line is left out**, and the rest of the file counts. The terminal UI names the first such line and why, when it starts or when the file changes.
  - When the terminal UI starts, the setting is as if the line weren't there.
  - In an open terminal UI, a setting that you have made keeps its value if its line is now wrong or missing, until the whole file is right again. The reason is that a wrong name looks like a missing line.
- **If the file is gone, empty, or not TOML** while the terminal UI is open, the current settings stay, and it says so once. The same is true for the app, and the window for the settings shows them and says why. If you change something there while the file is gone or empty, nook writes a new one with your current settings. If the terminal UI starts with a file that isn't TOML, nothing in the file counts.
- **It is your personal file**, so a repository can't have these settings in its `nook.toml`, and can't name another file. [nook keeps agents from changing it](../security-model.md#what-an-agent-is-refused), just like `~/.nook/nook.toml`.

The same file has the keys, in `[keys.board]` and a table for each window. [Change the keys](keys.md) has their format and every name. If the line of a key is now wrong or missing, the key goes back to its default at once, even in an open terminal UI.

## The language

nook speaks English, Japanese, Spanish, French, and German. With `language = "system"`, the app takes the language of macOS, and the terminal UI that of your terminal: that of `LC_ALL`, or else `LC_MESSAGES`, or else `LANG`. If nook doesn't have that language, it speaks English. To choose one yourself:

```toml
[screen]
language = "ja"
```

What you and your agents write stays as it is, and so do the names of projects, files, and keys. The commands, such as `nook status`, always answer in English.

## For only one of the two

These tables are for the terminal UI and for the app. If a value is for only one of them, press `o` on its row [on the screen](#change-them-on-a-screen), or put it in a table of the same name with `tui.` (the terminal UI) or `gui.` (the app) before it. It wins there:

```toml
[notify]
sound = false # for both

[tui.notify]
sound = true  # but the terminal UI rings the bell
```

This works for every table on this page and for [the keys](keys.md#for-only-one-of-the-two). `nook ui` shows what the terminal UI uses, and names the line. `nook ui --check` checks both.

On the screen, a row whose value differs in the app says so below it, such as `App: Off`. If you change a setting there that has a line for only the terminal, the change goes into that line.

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
