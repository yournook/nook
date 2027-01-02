# The terminal UI

`nook` without a command opens the board of a project: its tasks, as they change. Beside it is the list of all your [projects](terminal-ui/projects.md). This page explains how the board, the projects, the details of a task, the dialogs, and the text fields work, and what depends on your terminal. It speaks the language of your terminal if nook has it, or [the one that you choose](terminal-ui/settings.md#the-language).

[terminal-ui-design.md](terminal-ui-design.md) describes how the terminal UI is meant to look. Not all of that is built yet. This page describes what is.

## Starting and leaving

- `nook` opens in any directory without asking anything. The directory only decides which board you see first:

  | Where `nook` starts | What it shows first |
  |---|---|
  | In a registered repository, or in one of its worktrees | The board of that project |
  | In a repository that is not registered | The board that was open last, and which keys add the repository |
  | Anywhere else, also in a directory that was deleted | The board that was open last |
  | Anywhere, while no project is registered | The empty board and the list of projects, where `n` adds one |

- The board that was open last can be that of a [group](terminal-ui/groups.md). If the group is gone, you see the project that was chosen there. If that is gone too, you see the first project of the list. If you use several terminal UIs at the same time, the last one in which you opened another board counts.
- When the input or the output is not a terminal, `nook` prints the help instead.
- To leave, press `q` twice, press `ctrl+c` twice, or type `:q`. The tasks keep running.
- `?` [explains](#help) the words and marks on the current screen.
- When the connection to the daemon is lost, a line below the first row tells you, and the tasks may be out of date. The terminal UI reconnects when the daemon is back, but doesn't start one. It also [says when there is a new version](install.md#update-in-the-terminal-ui) of nook, and updates it. If you updated `nook` with a command instead, click `nook 0.2.0 is installed` in the first row, then `Start again`. If the daemon of the new version doesn't understand the terminal UI anymore, it tells you to open it again, and doesn't disturb that daemon. To go back to an older version of `nook`, run `nook daemon stop` first.

## Pages

Each feature has its own page:

- [The board](terminal-ui/board.md): the groups, the marks on a card, whose turn it is, the keys, and the messages
- [The usage of your agents](terminal-ui/usage.md): how much of your plan is used, and [how to continue after a limit](terminal-ui/usage.md#when-a-limit-is-reached): wait until the time in the last row of the board, then press `t` on the task
- [Several accounts](terminal-ui/accounts.md): add an account of Claude Code, Codex, or OpenCode, and choose which one new agents use
- [Resume or retry](terminal-ui/resume.md): let the agent of a stopped task continue, in the same conversation or in a new one
- [Projects](terminal-ui/projects.md): the list of your projects, and how to add and remove one
- [Groups of projects](terminal-ui/groups.md): the tasks of several projects on one board
- [The details of a task](terminal-ui/details.md): everything you can look at, and what was asked
- [Every stop and start of a task](terminal-ui/history.md): when and why it stopped and continued
- [The tokens of a task](terminal-ui/tokens.md): how many each run used, and what it was started for
- [What the agent tells you](terminal-ui/notes.md): its last message, its notes, and an issue from a note
- [The closed tasks](terminal-ui/closed-tasks.md): the ones that were merged, cleaned, or dropped
- [What you can do with a task](terminal-ui/actions.md): the keys and the dialogs, from starting a task to dropping it
- [Add to what a task is asked](terminal-ui/prompt.md): change the text of a task before it starts, or tell its agent more before nook starts it again by itself
- [Fix what is wrong](terminal-ui/fix.md): what the agent gets when a gate or a pull request needs a fix
- [Correct a task yourself](terminal-ui/by-hand.md): commit in the worktree of a stopped task, and run the gates on your commits
- [Tasks from an issue](terminal-ui/issues.md): start a task from an issue on GitHub
- [Talking with the agent](terminal-ui/talking.md): conversations, their keys, and the changes beside them
- [Talking with the lead](terminal-ui/lead.md): an agent in a project or a group that belongs to no task, and its keys
- [A terminal of your own](terminal-ui/terminal.md): your shell in the worktree of a task or in the clone of a project, and its keys
- [Pull requests](terminal-ui/pull-requests.md): how they are opened, followed, merged, and closed
- [Gates](terminal-ui/gates.md): the commands that judge a change
- [What a step leaves running](terminal-ui/left-running.md): processes that keep running after the setup, the agent, or a gate has ended
- [What the setup made](terminal-ui/made-by-setup.md): files that are left out of the change, and what to add to the `.gitignore`
- [What nook took out of a worktree and keeps](terminal-ui/kept-output.md): build output that nook didn't delete, because you may need it
- [Agents](terminal-ui/agents.md): the programs that write the code
- [Notifications](terminal-ui/notifications.md): how you hear that a task needs you
- [Copying text](terminal-ui/copying.md): how to select text with the mouse
- [The settings of the screen](terminal-ui/settings.md): the language, the notifications, the copying, the motion, and the row of keys, on a screen or in `~/.nook/ui.toml`
- [Change the keys](terminal-ui/keys.md): how the file names a key, the name of every action, and what nook tells you about a wrong line
- [The daemon on another machine](terminal-ui/another-machine.md): what comes from the daemon, what stays on your machine, and what isn't available

## Help

`?` explains the columns, the marks, the gates, and everything else on the screen that has a name, in thirteen topics. It opens at the topic that fits the current screen. Clicking `? Help` in the first row, or `?` in the top line of a task, does the same.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, `tab`, `shift+tab`, the wheel | Goes to the next or the previous topic |
| `enter`, or a click on the link | Opens the documentation of the topic in the browser |
| `?`, `q`, `esc` | Closes the help |

Clicking `✕` or outside the help closes it too. The screen behind it hasn't changed. In a text field, and while you type to the agent, `?` is a character like any other.

## Commands

`:` takes the name of an action and opens the same dialog as its key: `new`, `approve`, `reject`, `stop`, `change`, `prompt`, `fix`, `resume`, `no-resume`, `retry`, `recheck`, `update`, `pr`, `merge`, `hold-merge`, `release-merge`, `close-pr`, or `drop`. `:talk` talks to the agent of the chosen task, like `i` `t` on the board. `:issue` does the same as `I`, `:closed` the same as `v`, and `:help` the same as `?`. An action always applies to the chosen task.

- Text after `new`, `approve`, `prompt`, `resume`, `retry`, and `drop` goes into the dialog: `:new Fix the login`.
- `:reject <reason>` rejects the task at once, and `:close-pr <reason>` closes its pull request at once. If another task was chosen while you typed, nothing happens.
- `:q` or `:quit` leaves.

## Keys in a text field

The fields for finding and for a command have one line. So do the note of an approval or of a dropped task, the reason for closing a pull request, the branch, and the scope. The prompt and the reason of a rejection have several.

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

- A long line is shown on several rows, broken between words. Chinese and Japanese have no spaces, so they are broken at any wide character. Korean and Hindi words stay whole, and Thai is broken at its spaces. A word that is wider than a row is cut. None of these breaks are in the text that is sent.
- A character is what a person would call one. A Thai letter with its vowel signs, a letter with its accent, a flag, and a family emoji are each one step.
- Words follow the Unicode rules, which use no dictionary. In Chinese, in Thai, and in the kanji and hiragana of Japanese, a step can be a single character.
- Pasting never sends the text, as long as the terminal marks it as pasted (bracketed paste), as current terminals do. Line breaks and tabs in pasted text reach the agent unchanged. Escape sequences and other control characters are removed. A field of one line turns line breaks and tabs into spaces.
- A character that changes the direction of text, such as U+202E, stays in the text and is shown by its number.

## Finding

`/`, or `ctrl+f`, finds something on the board, in the details, and in the closed tasks. It ignores the difference between upper and lower case, between full and half width (`ガ` and `ｶﾞ`), and between an accent that is part of the letter and one that is a code point of its own.

## Keys outside a text field

`space` lists the keys of the current screen. You can also find them in the tables about [the board](terminal-ui/board.md#the-keys-of-the-board), [the projects](terminal-ui/projects.md), [the details](terminal-ui/details.md), [the closed tasks](terminal-ui/closed-tasks.md), [the actions](terminal-ui/actions.md), [the conversation](terminal-ui/talking.md#the-keys), [the conversation with a lead](terminal-ui/lead.md#the-conversation), and [a terminal](terminal-ui/terminal.md#the-window). All pages name the default keys, and [you can change them](terminal-ui/keys.md).

The keys are English letters. Full-width letters and the full-width space work too, so you don't have to turn off an input method that types them. If you type a letter of another script, a message asks you to switch.

## What depends on the terminal

- **Colors.** nook asks the terminal for its background and picks colors for a dark or a light one. If the terminal doesn't answer, nook uses the colors for a dark one. With `COLORTERM` set to `truecolor` or `24bit`, it uses the exact colors, and otherwise the nearest ones of a terminal with 256 colors. It paints the background too, so a transparent terminal doesn't show through. With `NO_COLOR` set, or with `TERM=dumb`, it uses no color. Color is never the only sign of anything.
- **`shift+enter`.** A terminal without the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) sends the same thing for `shift+enter` as for `enter`, so `shift+enter` sends the text there. The field names the key that begins a line in your terminal: `shift+enter` with the protocol, and `ctrl+j` without it. `alt+enter` needs a terminal that sends `alt` (on macOS, often a setting for the option key).
- **`ctrl` with a digit.** In a terminal with that protocol, `ctrl+1` to `ctrl+9` go to [a project by its number](terminal-ui/projects.md). Without the protocol, a terminal sends another key for them, and nook does what that key does. Often that is the digit alone, which chooses a task, or `esc` for `ctrl+3`. So `ctrl` with a digit never goes to a project there, and the help and the list of `space` don't name it. `ctrl+p` and then the number works in every terminal, and in `tmux` too.
- **`ctrl+backspace`.** Without that protocol, many terminals send the same thing for it as for `backspace` or `ctrl+h`, and it deletes one character. `ctrl+w` works everywhere.
- **Shortcuts on other layouts.** With that protocol, a terminal can report `ctrl+c` on a Russian layout, for example, as `ctrl` with the Cyrillic letter. Switch to English letters for shortcuts. `esc` closes a field on every layout.
- **Input methods.** The terminal shows the text that an input method is converting, at the cursor, and gives nook only the result.
- **Right-to-left text.** The terminal decides in which order Arabic and Hebrew appear. nook stores the text in the order in which you typed it, and the arrow keys follow that order.
- **Width.** Terminals disagree about how wide some characters are: emoji of several parts, some Devanagari letters, and characters that Unicode calls ambiguous, such as `…` and the lines of the borders. If yours has a setting for ambiguous characters, choose narrow. Otherwise a row can look shifted.

## Sections that have moved

These were sections of this page. Each name keeps old links working and leads to where the section is now. A new page doesn't need a name here.

### [The board]

#### [The marks on a card]

#### [Quiet, or waiting for you]

##### [Whose turn it is]

#### [The mark that turns]

#### [The keys of the board]

#### [Messages]

#### [The usage of your agents]

### [Projects]

### [The details of a task]

#### [What was asked]

#### [What the agent tells you]

#### [An issue from a note]

### [The closed tasks]

### [What you can do with a task]

### [Fix what is wrong]

### [Tasks from an issue]

### [Talking with the agent]

#### [A conversation about a task that has stopped]

#### [The keys]

#### [The changes]

### [Pull requests]

#### [What the pull request says]

#### [After the pull request is open]

#### [Merge or close it]

### [Gates]

#### [Gates that did not finish]

#### [Gates that have not run]

#### [Exclusive gates]

### [Agents]

### [Notifications]

### [Copying text]

[The board]: terminal-ui/board.md
[The marks on a card]: terminal-ui/board.md#the-marks-on-a-card
[Quiet, or waiting for you]: terminal-ui/board.md#quiet-or-waiting-for-you
[Whose turn it is]: terminal-ui/board.md#whose-turn-it-is
[The mark that turns]: terminal-ui/board.md#the-mark-that-turns
[The keys of the board]: terminal-ui/board.md#the-keys-of-the-board
[Messages]: terminal-ui/board.md#messages
[The usage of your agents]: terminal-ui/usage.md
[Projects]: terminal-ui/projects.md
[The details of a task]: terminal-ui/details.md
[What was asked]: terminal-ui/details.md#what-was-asked
[What the agent tells you]: terminal-ui/notes.md
[An issue from a note]: terminal-ui/notes.md#an-issue-from-a-note
[The closed tasks]: terminal-ui/closed-tasks.md
[What you can do with a task]: terminal-ui/actions.md
[Fix what is wrong]: terminal-ui/fix.md
[Tasks from an issue]: terminal-ui/issues.md
[Talking with the agent]: terminal-ui/talking.md
[A conversation about a task that has stopped]: terminal-ui/talking.md#a-conversation-about-a-task-that-has-stopped
[The keys]: terminal-ui/talking.md#the-keys
[The changes]: terminal-ui/talking.md#the-changes
[Pull requests]: terminal-ui/pull-requests.md
[What the pull request says]: terminal-ui/pull-requests.md#what-the-pull-request-says
[After the pull request is open]: terminal-ui/pull-requests.md#after-the-pull-request-is-open
[Merge or close it]: terminal-ui/pull-requests.md#merge-or-close-it
[Gates]: terminal-ui/gates.md
[Gates that did not finish]: terminal-ui/gates.md#gates-that-did-not-finish
[Gates that have not run]: terminal-ui/gates.md#gates-that-have-not-run
[Exclusive gates]: terminal-ui/gates.md#exclusive-gates
[Agents]: terminal-ui/agents.md
[Notifications]: terminal-ui/notifications.md
[Copying text]: terminal-ui/copying.md
