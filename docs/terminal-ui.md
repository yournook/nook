# The terminal UI

`nook` without a command opens the board. This page says how the details of a task and the text fields work and what depends on your terminal. The text of the UI is English.

## The details of a task

`enter` on the board opens the details of the chosen task. The list has everything there is to look at, and the text beside or below it shows what is chosen.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Moves in the list, or scrolls the text if it has the keys |
| `l`, `right`, `enter` | Gives the keys to the text |
| `h`, `left` | Gives the keys back to the list |
| `g`, `G`, `home`, `end` | Goes to the first or the last item or line |
| `ctrl+d`, `ctrl+u` | Scrolls the text by half of its height, also from the list |
| `e` | Shows the standard error of a log instead of its standard output, and back |
| `tab`, `shift+tab` | Opens the next or the previous task that needs you |
| `q`, `esc` | Goes one step back: from the text to the list, and from the list to the board |

- A signal with `●` is one that you have not looked at, and `○` marks one that you have. Nook remembers it until you leave `nook`. The signals of a new commit, of a recheck, or of a retry have to be looked at again.
- After a recheck or a retry, the gates of the last run are shown first, and those of the earlier runs at the end. What was asked is that of the last run.
- The log of a step that runs is followed while its end is in view. Scroll up to stay at a place, and press `G` to follow it again.
- Of a patch over 64 MiB, only the beginning is shown.

## Keys in a text field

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

The keys are English letters. Full-width letters and the full-width space work too, so you do not have to turn off an input method that types them. For a letter of another script, the bottom line asks you to switch.

## What depends on the terminal

- **`shift+enter`.** A terminal without the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) sends the same for `shift+enter` as for `enter`, so it sends the text. The field names the key that begins a line in your terminal: `shift+enter` with the protocol, and `ctrl+j` without it. `alt+enter` needs a terminal that sends `alt` (on macOS, often a setting for the option key).
- **`ctrl+backspace`.** Without that protocol, many terminals send the same for it as for `backspace` or `ctrl+h`, and it deletes one character. `ctrl+w` works everywhere.
- **Shortcuts on other layouts.** With that protocol, a terminal can report `ctrl+c` on a Russian layout, for example, as `ctrl` with the Cyrillic letter. Switch to English letters for shortcuts. `esc` closes a field on every layout.
- **Input methods.** The terminal shows the text that an input method converts, at the cursor, and gives Nook only the result.
- **Right-to-left text.** The order in which Arabic and Hebrew appear is up to the terminal. Nook stores the text in the order in which it was typed, and the arrow keys follow that order.
- **Width.** Terminals disagree about how wide some characters are: emoji of several parts, some Devanagari letters, and characters that Unicode calls ambiguous, such as `…` and the lines of the borders. If yours has a setting for ambiguous characters, choose narrow. Otherwise a row can look shifted.
