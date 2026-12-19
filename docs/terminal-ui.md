# The terminal UI

`nook` without a command opens the board: the tasks of the project of the current directory, as they change. This page says how the board, the details of a task, and the text fields work, and what depends on your terminal. The text of the UI is English.

[terminal-ui-design.md](terminal-ui-design.md) describes how the terminal UI is meant to look. Not all of it is built yet. This page describes what is.

## Starting and leaving

- In a repository that is not registered, `nook` asks whether to add it. Yes does the same as `nook init`.
- When the input or the output is not a terminal, `nook` prints the help instead.
- Leave with `q` pressed twice, `ctrl+c` pressed twice, or `:q`. The tasks keep running.
- When the connection to the daemon is lost, a line below the first row says so and the tasks may be out of date. The terminal UI connects again when the daemon is back, but does not start one. After an update of `nook`, leave it and open it again.

## The board

The tasks are in four groups.

| Group | Its tasks | Order |
|---|---|---|
| Queued | Wait for a free slot (`max_parallel`) | The next one to start first |
| Working | The setup, the agent, or the gates run | The newest first |
| Needs you | Nothing moves until you decide: Needs review, Failed, or Error | Needs review, then Failed, then Error, each with the newest first |
| Ready | Passed | The newest first |

From 100 columns on, the groups are columns. If there are enough rows, a box below them shows the signals of the chosen task, its gates, how many commits and files it has, and its prompt. In a narrower terminal they are one list, with the tasks that need you at the top. A task that was cleaned is not on the board. The first row counts it as closed.

A card shows the mark and the number of the task, how long it has been in its state, the first line of its prompt, what it is doing or why it stopped, and how far it is.

| Mark | Of a task | Of a step in `✓agent ✓gates ?you ·PR` |
|---|---|---|
| `·` | Queued | Not yet |
| `▸` | Working | Runs now |
| `?` | Needs review | Waits for you |
| `✓` | Passed | Done |
| `✗` | Failed | Did not pass, or you rejected it |
| `!` | Error | Stopped with an error |
| `-` | | Not needed: no one had to decide |

Nook does not open pull requests yet, so `PR` is always `·`.

| Key | What it does |
|---|---|
| `h`, `j`, `k`, `l`, the arrows | Moves between the cards. In the list, only up and down |
| `gg`, `G`, `home`, `end` | Goes to the first or the last card of the column, or of the list |
| `ctrl+d`, `ctrl+u` | Moves down or up by three cards |
| `tab`, `shift+tab` | Goes to the next or the previous task that needs you |
| `enter` | Opens the details of the chosen task |
| `/` | Finds a task by its number, its prompt, its reason, or its branch |
| `n`, `N` | Goes to the next or the previous task that was found |
| `:` | Takes a command: `q` or `quit` |

A click chooses a card, and a click on the chosen card opens its details. The wheel moves through the column under the pointer. The buttons in the last row, also those of the details, do the same as their keys when you click them.

## The details of a task

The details open over the board. The list has everything there is to look at, and the text beside or below it shows what is chosen. The most important thing is chosen first: the first signal, the gate that failed, the reason of an error, or the log that is being written.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Moves in the list, or scrolls the text if it has the keys |
| `l`, `right`, `enter` | Gives the keys to the text |
| `h`, `left` | Gives the keys back to the list |
| `g`, `G`, `home`, `end` | Goes to the first or the last item or line |
| `ctrl+d`, `ctrl+u` | Scrolls the text by half of its height, also from the list |
| `/` | Finds something in the text, also from the list |
| `n`, `N` | Goes to the next or the previous line that has it |
| `e` | Shows the standard error of a log instead of its standard output, and back |
| `tab`, `shift+tab` | Opens the next or the previous task that needs you |
| `:` | Takes a command, as on the board |
| `q`, `esc` | Goes one step back: from the text to the list, and from the list to the board |

A click on an item chooses it, a click on the text gives it the keys, and a click on `✕` or outside closes the details. The wheel moves what is under the pointer.

- A signal with `●` is one that you have not looked at, and `○` marks one that you have. Nook remembers it until you leave `nook`. The signals of a new commit, of a recheck, or of a retry have to be looked at again.
- After a recheck or a retry, the gates of the last run are shown first, and those of the earlier runs at the end. What was asked is that of the last run.
- `▸` in front of a line of the text marks the line that was found, or the one that the chosen signal is about.
- If a log has only a standard error, that is shown.
- The log of a step that runs is followed while its end is in view. Scroll up to stay at a place, and press `G` to follow it again.
- Of a patch over 64 MiB, only the beginning is shown.

## Keys in a text field

The fields for finding and for a command have one line. Fields of several lines come with the dialogs that ask for a prompt or a reason, which are not built yet.

| Key | What it does |
|---|---|
| `enter` | Sends the text |
| `shift+enter`, `alt+enter`, `ctrl+j` | Begins a new line, in a field that has several |
| `esc` | Closes the field |
| `left`, `right` | Moves by one character |
| `alt` or `ctrl` with `left` or `right`, `alt+b`, `alt+f` | Moves by one word |
| `up`, `down` | Moves by one row, in a field that has several lines |
| `home` or `ctrl+a`, `end` or `ctrl+e` | Moves to the start or the end of the line |
| `backspace`, `delete` | Deletes one character |
| `ctrl+w`, `alt+backspace`, `ctrl+backspace` | Deletes the word before the cursor |
| `ctrl+u` | Deletes to the start of the line |

- A character is what a person takes for one. A Thai letter with its vowel signs, a letter with its accent, a flag, and a family emoji are each one step.
- Words follow the Unicode rules, which use no dictionary. In Chinese, in Thai, and in the kanji and hiragana of Japanese, a step can be a single character.
- Pasted text never sends, if the terminal marks it as pasted (bracketed paste), as current terminals do. Escape sequences and other control characters are removed from it. A field of one line turns line breaks and tabs into spaces.
- A character that changes the direction of text, such as U+202E, stays in the text and is shown by its number.

## Finding

`/` takes these for the same: both cases, full and half width (`ガ` and `ｶﾞ`), and an accent that is part of the letter or a code point of its own.

## Keys outside a text field

The keys are English letters. Full-width letters and the full-width space work too, so you do not have to turn off an input method that types them. For a letter of another script, a message asks you to switch.

## What depends on the terminal

- **Colors.** Nook asks the terminal for its background and takes colors for a dark or a light one. A terminal that does not answer gets those for a dark one. With `COLORTERM` set to `truecolor` or `24bit`, it uses the exact colors, and otherwise the nearest ones of a terminal with 256 colors. It paints the background too, so a transparent terminal does not show through. With `NO_COLOR` set, or with `TERM=dumb`, no color is used. Nothing is said by color alone.
- **`shift+enter`.** A terminal without the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) sends the same for `shift+enter` as for `enter`, so it sends the text. The field names the key that begins a line in your terminal: `shift+enter` with the protocol, and `ctrl+j` without it. `alt+enter` needs a terminal that sends `alt` (on macOS, often a setting for the option key).
- **`ctrl+backspace`.** Without that protocol, many terminals send the same for it as for `backspace` or `ctrl+h`, and it deletes one character. `ctrl+w` works everywhere.
- **Shortcuts on other layouts.** With that protocol, a terminal can report `ctrl+c` on a Russian layout, for example, as `ctrl` with the Cyrillic letter. Switch to English letters for shortcuts. `esc` closes a field on every layout.
- **Input methods.** The terminal shows the text that an input method converts, at the cursor, and gives Nook only the result.
- **Right-to-left text.** The order in which Arabic and Hebrew appear is up to the terminal. Nook stores the text in the order in which it was typed, and the arrow keys follow that order.
- **Width.** Terminals disagree about how wide some characters are: emoji of several parts, some Devanagari letters, and characters that Unicode calls ambiguous, such as `…` and the lines of the borders. If yours has a setting for ambiguous characters, choose narrow. Otherwise a row can look shifted.
