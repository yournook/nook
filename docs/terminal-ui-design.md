# The design of the terminal UI

This page says how the terminal UI of Nook is meant to look, so that every screen is built from the same parts. [terminal-ui.md](terminal-ui.md) says how to use what is built.

> [!NOTE]
> The pictures show Nook with made-up tasks. A test draws them, see [A screen that is not here](#a-screen-that-is-not-here).

Where a picture and the text differ, the text is right. If the text of an issue is newer than this page, change this page with it.

## Principles

- What needs a person is the loudest thing on the screen. It is yellow, or red if something did not pass. Everything else is calm.
- A color has one meaning on every screen.
- Nothing is said by color alone. A mark, a word, bold text, or a thicker line says the same.
- A task opens over the board, and the board stays visible around it.
- Every action that is possible now is on the screen with its key, and can be clicked.

## Colors

Nook paints every cell, also the background, so the theme or the transparency of the terminal does not show through. It asks the terminal for its background and takes the dark or the light set. Without an answer it takes the dark one.

| Name | Dark | Light | Used for |
|---|---|---|---|
| `ground` | `#1e1e2e` | `#eff1f5` | The background of the board and of an open task |
| `panel` | `#181825` | `#e6e9ef` | The first and the last row, the status row, the box under the board, dialogs, a list that lies over the board |
| `surface` | `#313244` | `#ccd0da` | What is chosen or under the pointer, buttons, text fields |
| `hover` | `#45475a` | `#bcc0cc` | A button under the pointer |
| `text` | `#cdd6f4` | `#3c3f58` | Text |
| `dim` | `#8d92ab` | `#6c6f85` | Text that matters less: numbers, ages, hints, what waits |
| `line` | `#585b70` | `#9ca0b0` | Borders and rules of what is not chosen |
| `red` | `#f38ba8` | `#c20c35` | Did not pass, removed lines, an action that ends something |
| `yellow` | `#f9e2af` | `#8f5a00` | Needs you, and every key |
| `green` | `#a6e3a1` | `#2b7a1b` | Passed, added lines, an action that goes on |
| `blue` | `#89b4fa` | `#1e5ce0` | The agent works, headings, a neutral action |
| `cyan` | `#94e2d5` | `#0f7478` | The gates run, the `@@` lines of a diff, labels of an issue |
| `mauve` | `#cba6f7` | `#7a2fd6` | The name `nook`, the conversation, a merged task |
| `ink` | `#11111b` | `#ffffff` | Text on a colored button |
| `added` | `#26382f` | `#d5ecd0` | The background of an added line |
| `removed` | `#402a36` | `#f5d5dc` | The background of a removed line |
| `note` | `#3a3527` | `#f3e5c3` | The background of the reason above a diff or a log |

- With `COLORTERM` set to `truecolor` or `24bit`, the colors are used as they are. Otherwise each becomes the nearest of the 240 fixed colors of a terminal with 256 colors (16 to 255). The first 16 are never used, because a theme can change them.
- With `NO_COLOR` set, or with `TERM=dumb`, there is no color and no background. Filled buttons and chosen tabs are reversed, `dim` and `line` become dim text, and so does what is faded. What is chosen stays visible by its thick border, its `▌` or `▸`, or its bold text.

## States and marks

| State | Mark | Color |
|---|---|---|
| Waiting, Queued | `·` | `dim` |
| Waiting for a task that was dropped or cleaned | `?` | `yellow` |
| Preparing, Running | `⠹`, which turns | `blue` |
| In a conversation with the user | `⠹`, which turns | `mauve` |
| In a conversation, while the agent waits for the user | `?` | `yellow` |
| Verifying | `⠹`, which turns | `cyan` |
| Verifying, while its gate waits for another task | `·` | `cyan` |
| Needs review, or its pull request needs the user | `?` | `yellow` |
| Failed | `✗` | `red` |
| Error | `!` | `red` |
| Passed | `✓` | `green` |
| Merged | `✓` | `mauve` |
| Dropped | `-` | `dim` |

An error has `!` and not `✗`, which tells the two apart without color.

The steps `agent`, `gates`, `you`, and `PR` take the same marks: `✓` green, `✗` and `!` red, `?` yellow, `⠹` blue, `·` and `-` dim. `✗`, `!`, `?`, and `⠹` are bold.

### Tasks that belong together

- What a task waits for is `dim`, also if the other task failed: a person has to act on that one, and its card is yellow or red.
- The tasks before and after the chosen one have the word `before` or `after` in bold `blue` in place of their age. No lines are drawn between them.
- `task 12` is a task and `#12` an issue or a pull request. Only the number of a card or a row itself stands alone, because its place says what it is.
- The marks in `Depends on` and `Needed by` are green for a task that is done, and `dim` for all others.

### The mark that turns

- The mark of what Nook runs goes through `⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏`, 100 ms each, so it goes around once a second. Each is one cell wide. This page writes `⠹` for all of them.
- It follows from the time alone, so all marks on the screen are the same and turn together. Its color does not change, and nothing blinks: that looks like a warning.
- What Nook does not run stands still: `▸` is the mark of a check that GitHub runs. It is also that of the number of working tasks of a project, which is not the mark of a task.
- A gate that waits for the one of another task is `·` in `dim` and has no time, because it does not run yet. If `mutants waits for task 19` does not fit on a card, the name of the gate is cut first: `mut… waits for task 19`. The box below says only `· mutants waits`.
- A gate that has not run yet is `· mutants`, and one that will not run in this run is `- mutants` with `did not run`. Both are `dim`, the mark and the name.
- With the motion turned off, `▸` takes the place of the mark that turns.

## Parts

### First and last row

Both have the background `panel`.

- The first row has `nook` in bold `mauve`, the name of the project in bold, and the button `? help`. At the right are the numbers: `6 need you` in bold on the background `yellow`, or `nothing needs you` in `dim`, and the rest in `dim`. While the list of projects is hidden, `●+2 elsewhere` in bold `yellow` follows: the tasks that need you in the other projects, with `●` if one of them has it in the list.
- The last row has the buttons of what can be done now. In the details, in the closed tasks, and in a conversation, the keys that only move are at the right, in `dim`, and go first if there is no room. On the board, `space` and `?` have those keys, and the usage of the agents is there instead.
- The usage is at the right end of the last row of the board, in `dim`: `claude  5% 3h41m   49% 1d8h`. The 5 hours are first and the week second, without their names. A limit from 80% on has `!` in front and is bold `yellow`. Below 100 columns, only the active limit is there. Without numbers it is `claude  -`, and nothing for Codex. It has no bars. Numbers from before a failure look like any others, and after 30 minutes they go.
- With two kinds of agents, Claude Code is first, three empty cells are between them, and the buttons up to `r reject` keep their place. If there is no room for that, each has one limit, then only the share, and then only one kind is there: one at a limit, one from 80% on, or the first.
- At a limit that stops every agent, words take the place of the numbers, in bold `yellow`: `! limit reached, no agent can work until 16:40`. If that would leave no room for the buttons up to `r reject`, or if another kind is used, it is `! limit until 16:40`, and then `! limit 1d8h`. The card of a task that Nook resumes after its limit says `usage limit · resumes at 16:41`. With less room it is `resumes at 16:41`, `resumes 16:41`, and then the time alone.
- The place of the usage does not depend on the chosen task. Two empty cells are before it. The last buttons that do not fit beside it are left out. The usage goes only where not even `space keys` would fit beside it.
- A message takes the row above the last one: bold `green`, or bold `red` if something went wrong. One that only confirms what was done goes away 4 seconds after it was first drawn. One that says what went wrong, what the user can do next, or something to keep, such as a commit, stays until the next key. What goes away on its own is at the right end of the row. What stays is at the left. A message that is too long for the row ends in `…`.

### Selected text

What a drag with the mouse selects is `ink` on `blue`, in place of the colors of the text. Without color it is reversed and underlined, because the text of an agent can be reversed already. Only the characters of the text are marked, not the empty rest of a row. When the button is released, the marks go away, and a message says for 4 seconds how many lines were sent to the clipboard of the terminal.

### Long lines

Text in the details and in the fields is broken into rows between words. Both use the same rules, `break_between_words` in `text.rs`. Whether a row can end inside a stretch without spaces depends on how the script is written, not on how wide a character is:

| Text | Where a row ends |
|---|---|
| Chinese and Japanese, also in full width | At any wide character, because there are no spaces. No row begins with a mark that closes, such as `。` or `」`. Half-width katakana is narrow, so a row ends only at a letter with a sound mark, such as `ﾀﾞ`. |
| Korean | At a space. The syllables are wide, but the words have spaces between them. |
| Hindi | At a space. A letter with its vowel sign can take two columns, such as `जो`, and is still a part of its word. |
| Thai | At a space. Thai has spaces between phrases, not between words. Only a dictionary tells where a word ends, and Nook has none, so a row is left short rather than ended inside a word. |
| Emoji | Before and after each one. A flag, a family, and an emoji with a skin color are one character and are never cut. |

A word that is wider than a row fills it and goes on in the next one. So does a Thai phrase, which can then be cut inside a word. The cut is always between characters as a person counts them, so no letter loses its vowel sign.

### Buttons

- A button is one row: a space, the key in bold `yellow`, a space, the name in `text`, and a space, on `surface`. One cell separates two buttons. Under the pointer, the background is `hover` and the name is bold.
- The main button of a dialog and the actions of an open task are filled with a color, with key and name in bold `ink`: `green` to approve, push, or open or merge a pull request, `red` to reject, stop, drop, remove, or close a pull request, `mauve` to talk, `blue` for everything else.
- The button to merge stays if a merge is not possible now, because the user looks for it there. Its key and its name are then `dim` on `surface`, it does not change under the pointer, and its name says so in words: `Merge, not yet`, or `Merge, not here` if the branch has commits that Nook did not push, or `no merge` in the last row. Pressing it says why.

### Frames

| | Lines | Color |
|---|---|---|
| A card, a box, a dialog | `╭ ─ ╮ │ ╰ ╯` | `line`, or what the part says |
| The chosen card, an open task, the terminal that gets the keys | `┏ ━ ┓ ┃ ┗ ┛` | The color of the state, or `mauve` for the terminal |

A title is in the top line from the third cell on, in bold, with a space on each side. `↓ 9 more` or `1-4 of 10` is at the right end of the bottom line, in `dim`.

### Chosen rows

A chosen row of a list has the background `surface` over its whole width. In the details of a task, `▸` is in front of it. If the list has no frame of its own, `▌` is. In the list of tasks it has the color of the state, and in the list of projects it is `yellow` while the list has the keys and `dim` otherwise.

### Fading

- Behind an open task, every color goes 65% of the way to `ground`.
- While the list of projects has the keys, the board goes 50% of the way.
- Behind a dialog, nothing fades.

## The board

![The board in dark colors, with four columns, the projects at the left, and the chosen task below](images/terminal-ui/board-dark.png)

![The same board in light colors](images/terminal-ui/board-light.png)

- **Columns.** From 100 columns on, there are four. They take 20%, 26%, 32%, and 22% of the width. If nothing is queued, that column folds to 11 cells, and the others take 29%, 45%, and 26% of the rest.
- **The room of Ready.** The user looks at Ready to see which pull requests can be merged, so it is at least 33 cells wide where the others can give it the room. Its cards then show the steps with a number of three digits, `✓PR #213`. The cells that its share lacks come from Needs you first, which keeps 28 so that its cards still show their steps. Then they come from Working, which keeps 20 so that `the agent works` still fits. In 120 columns with a queue, that leaves 31 cells for Ready, and its cards say `PR #214 ▸ waits for GitHub`. What a rule of GitHub still asks for is then cut, `PR #215 ✓ checks passed, …`, and the step `·PR` in `yellow` says that it cannot be merged yet. That a branch has commits that Nook did not push comes before the checks, so that it is not cut, `PR #217 has other commits…`.
- **Columns do not jump.** The widths depend on the width of the terminal and on whether a task is queued, and on nothing else. An empty Needs you keeps its room, because a task that begins to need the user must not move the other columns.
- **Headings.** Name and number are in bold in the color of the column: Queued `dim`, Working `blue`, Needs you `yellow`, Ready `green`. The rule below has the same color, and is `━` for Needs you and `─` for the others. One empty row is above the headings.
- **Cards.** A card has four rows, and one empty row follows it. Top line: the mark in its color, the number, the issue, `run 2` if it ran more than once, and at the right the age, all in `dim`. The line of the border separates them. Then the title, bold if the task needs you or is chosen. Then the reason: `yellow` or `red` if the task needs you, and `dim` otherwise. Bottom line: the steps, if the card is at least 27 cells wide.
- **Quiet.** After a minute without output or an operation, ` · quiet 4m` follows the reason of a card in Working, in the same `dim`, because it is no warning. If there is no room, the text before it is cut: `the agen… · quiet 4m`.
- **Waits for you.** A conversation in which the agent waits is a card of Needs you: the mark `?`, the step `?agent`, and the reason `waits for you`, all in `yellow`.
- **The issue on a card.** It is `issue #176`, or `#176` where there is no room for the word. If there is still not enough room, the age goes first, and the number of the issue last. `#176` alone is always an issue, because a pull request is always written `PR #191`. The numbers are not separated by `·`, which is the mark of a step that has not run yet:

  ```
  ╭─ ⠹ 4 ─ issue #176 ──── 3m ─╮
  ╭─ ⠹ 4 ─ #176 ──── 3m ─╮
  ```

- **A task from the sync.** The word is `sync` in place of `issue`, and the row of the list has it too if there is room. What is different on GitHub since the task started is after the reason, or in the bottom line, like the priority: `issue: closed, new text`, or only the first of them where there is less room.
- **The sync in the second row.** The background is `ground`. `? 3 issues wait for you` is bold `yellow`, and the rest is `dim`: `all read 40s ago`. If the issues could not be read, it is `red` after `!`, with the reason. The buttons `A look` and `S read now` are at the right end while the board has the keys, and go first if there is no room. A lost connection and a stopped project take the row in its place, and without `sync` the row is not there:

  ```
   ? 3 issues wait for you · all read 40s ago                A look   S read now
   ! issues last read 4m ago: gh: could not resolve host             S read now
  ```

- **The run on a card.** `run 2` follows the issue, or the number of the task if there is no issue. A card of a task that ran once does not say so. If there is not enough room, the word `issue` goes first, then the run, then the age, and the number of the issue last. A card without room for the run is that of a task that ran once, so the word `issue` is there again if it fits. With numbers as short as these, the run needs 30 cells beside an issue and 23 without one. The rows of the list do not have it:

  ```
  ╭─ ⠹ 4 ─ issue #176 ─ run 2 ──── 3m ─╮
  ╭─ ⠹ 4 ─ #176 ─ run 2 ── 3m ─╮
  ╭─ ⠹ 4 ─ issue #176 ── 3m ─╮
  ```

- **The step `PR`.** `✓PR` in `green` if the pull request can be merged now or was merged, `▸PR` in `blue` while a check runs or GitHub has not decided, `?PR` in bold `yellow` if it needs the user, `·PR` in `yellow` if a rule of GitHub or a commit that Nook did not push stops the merge, and `·PR` in `dim` if there is none with the last commit, also while the task works again. Where the mark is the same, the reason says the difference in words: `PR #40 draft`, `PR #40 lacks the last commit`.
- **The number of the pull request.** It follows the step, `✓PR #213`, if the card is at least 27 cells wide plus the width of ` #213`. Then the reason leaves it out: `✓ ready to merge`, `▸ checks run`, `PR conflicts with main`. On a narrower card, the step is `✓PR`, and the reason has the number: `PR #213 ✓ ready to merge`. The number is on a card once:

  ```
  ╭─ ✓ 8 ─ issue #199 ─────── 3m ─╮
  │ Show the issue of a task on … │
  │ ✓ ready to merge              │
  ╰ ✓agent ✓gates ✓you ✓PR #213 ──╯
  ```

- **A number that can be clicked.** The number of a pull request or an issue that Nook writes is underlined, together with the word before it: `PR #213`, `issue #176`. It keeps the color of the text around it, and is bold under the pointer. The underline also shows without color. This is the same on every screen. A number in a text of an agent or a person is not underlined.
- **Border of a card.** `line`, or `red` for Failed and Error. The chosen card has a thick border in the color of its state and the background `surface`.
- **More tasks than fit.** `↓ 3 more` is below the last card and `↑2` in the heading, in `dim`.
- **The box below.** Six rows with the background `panel` and a border in the color of the state. If the task needs the user, the upper line ends with `then` in bold and the keys of what goes on, which are bold `yellow`. The first two rows begin with `look at` in bold `yellow`, before the reasons, each with `●` or `○`, its name in bold, and what it is about in `dim`. Otherwise they say how the task is. Then the gates, with the number of commits and files at the right, and then the issue and the prompt. The gate that runs has the mark that turns and how long it has been running: `✓ format  ✓ lint  ⠹ test 1m 20s  · mutants`. Without room for all gates, those that passed are left out first, then those that have not run, and `+2 more` counts them.
- **No task.** One bold line in the middle says so, with the button `n new task` below it.

Below 100 columns the board is one list, with Needs you first, then Working, Queued, and Ready:

![The board in 80 columns, as one list with a heading for each group](images/terminal-ui/board-80-columns.png)

A row has the mark, the number, the issue, the title, the reason, and the age. The issue is `#176` without the word, with a `─` in `line` before it: `⠹ 4 ─ #176 Fix the crash`. It takes its room from the title of its own row, and is left out if fewer than 8 cells would remain for the title.

### Projects

![The list of projects has the keys, and the board beside it is faded](images/terminal-ui/projects.png)

- The list is 22 cells wide, with a rule at its right edge. From 118 columns on it is always there. Below that it lies over the board:

![The list of projects over the board in 80 columns](images/terminal-ui/projects-80-columns.png)

- Each project has two rows and one empty row after them: its number and name, and then the numbers of its tasks, each in the color of its mark. `?` and its number are bold on the background `yellow`, or reversed without color. A bold `yellow` `●` is in front of the number of a project in which a task began to need you since its board was last open.
- After the name, a bold `yellow` `■` marks a stopped project, and a bold `yellow` `□` one whose automatic retries are stopped. A project can have both.
- The rule is `yellow` while the list has the keys, and `line` otherwise. The chosen card then has a thin border and no background.

![The dialog that adds a project, with a field to find it and the repositories below](images/terminal-ui/add-a-project.png)

### Groups

A group is a heading in the list, and its projects are indented under it by three cells. [Groups of projects](terminal-ui/groups.md) says how they work.

![The board of a group, with its two projects under it in the list and the project on each card](images/terminal-ui/group-board.png)

In 80 columns, with the group folded:

```text
 nook shop group of 2  ? help       8 need you  5/8 running  1 queued  3 closed
                     │
  Projects           │ rate limiting to … every check passed, but Specs ar… 12m
                     │te the API client … every check passed, but lint: pa… 50m
▌ 1  shop ▸          │ the crash when th… the task changed nothing           1h
▌    ?8  ▸5  ·1  ✓3  │ete accounts never… every check passed, but high ris…  2h
                     │ber 1               the task changed nothing          10m
  2  website         │ort the customer l… test: exit code 101               25m
     ✓1              │ber 2               test: exit code 101                5m
```

- `▾` or `▸` in `dim` follows the name of a group. The row below it has the numbers of all its projects. A group that is folded has the marks of its projects, `●`, `!`, `■`, and `□`.
- A chosen group is lit with all its projects. On the board of one project, only its own rows are lit.
- **The project on a card.** On the board of a group, it follows the number of the task: `18 · app`. It has 16 cells at most. It is left out where fewer than 5 cells remain and the whole name does not fit. The age keeps its place, and the rows of the list and of the closed tasks have the project in a column of its own.
- The first row says `group of 2` in `dim` after the name of the group. The title of a dialog names the project after `·`: `Drop task 18 · app?`.
- Without a group, the list looks as it does without this feature.

The dialog of a project says [what its worktrees take on the disk](terminal-ui/disk.md) below the folder. The row and an empty one below it are there before the daemon answers, so that nothing moves. A narrow dialog can need a third row for the age. The list of projects and the board do not say it, because it is no reason to act on a task.

## An open task

![The details of a task in dark colors: the list at the left, a diff at the right, and the actions below](images/terminal-ui/task-details-dark.png)

![The same details in light colors](images/terminal-ui/task-details-light.png)

- **Place.** It leaves four columns and two rows of the board free on each side, or one column and one row below 100 columns. The thick border has the color of the state. The top line has the place among the tasks that need you (`1 of 6`) and the title, and at the right the number, the age, `?`, and `✕`.
- **Steps.** The first row has the steps with ` ─ ` between them, and at the right, in `dim`, what comes next: `approve goes on, talk goes back`.
- **Status.** The second row has the background `panel`. It says in bold where the task stands, in the color of the state, and then why. At the right are the buttons that come next, unless the row of actions below has them.
- **List.** It is 46 cells wide. Its border has the color of the state while it has the keys, and `line` otherwise. Headings are bold `blue`, and bold `yellow` above the signals. A signal has `●` in `yellow` or `○` in `dim`, its kind in bold `yellow`, and why in `dim`, and what it is about in the next row. A gate that did not pass is `red`. How long a gate took is at the right end of its row in `dim`, and for the one that runs, how long it has been running. For one that did not run, `did not run` is there.
- **Text.** The border is `blue` while it has the keys. The title is bold `blue`. The reason is in the first row, in bold `yellow` on `note`, and `▸` points at the line that it is about.
- **Diff.** An added line is `green` on `added`, a removed line `red` on `removed`, and an `@@` line `cyan`. The background goes over the whole width, not only behind the text.
- **What was asked.** The prompts are in `text`. What Nook says about them and what it added to them is `dim`, with words that name it, such as `Nook added before the prompt:`. Each run has a heading in bold `blue` with its number and its agent, the last run first. The issue comes before the runs. The whole text for the agent is an item of the list, and only if it is more than the prompt.
  - **Order.** What Nook added is where the agent got it: above the prompt or below it, with an empty row between. It is in the row of its heading if both fit into 72 cells, and otherwise below the heading.
  - **First row.** It says that there are several runs, and that Nook added a text after the prompt of the last one, which can be out of view. A text before the prompt is right below, so the row says nothing about it, unless an issue is between them. The row has at most 72 cells, such as `2 runs, last one first · Nook added text after the prompt`. An empty row follows it, unless the heading of a run or a text before the prompt comes next.
  - **80x24.** Only five rows of the text are in view, and the start of the last prompt is one of them, unless the task is from an issue. So a text before the prompt of the last run that does not fit into one row is cut: `Nook added before the prompt, see the whole text: You work in the repos…`. The item of the list has the rest. The row `Nook wrote this prompt to fix: conflict with main` is cut there too, and takes the place of the empty row. In an earlier run nothing is cut.
  - **Scrolling.** Nothing is folded, so the keys that scroll and `/` reach every run.
- **Log.** Text in `text`, and lines that report a failure in `red`. What was found with `/` is `ink` on `yellow`.
- **Actions.** From 26 rows inside the frame on, a row of filled buttons is above the last one: `Approve all 6`, `Reject`, `Talk to the agent`, `Open on GitHub`, and in other states `Fix`, `Resume`, `Retry`, `Open a pull request`, `Merge`, or `Stop`. With fewer rows, they are small buttons in the last row.

A failed task looks the same in `red`:

![The details of a failed task, with the buttons to fix it and to talk to the agent](images/terminal-ui/failed-task.png)

A pull request is an item of the list. Names are `mauve`, and a request for changes is `yellow`:

![The details of a task whose pull request needs changes, with the comments of the review](images/terminal-ui/pull-request-details.png)

Below 100 columns, the list is above the text and has nine rows:

![The details of a task in 80 columns, with the list above the diff](images/terminal-ui/task-details-80-columns.png)

## The conversation

![The terminal of the agent at the left with a thick border, and its changes at the right](images/terminal-ui/talk-to-the-agent.png)

- The terminal of the agent takes 52% of the width, and the changes take the rest. Below 100 columns only one of them is shown, and `d` switches.
- **Status.** The row below the steps says where the conversation stands: `⠹ working` in `mauve`, `? undecided` in `yellow`, or `✓ decided` in `green`, and the number of changed files. At its right is the button for the next step: `it is decided`, and then `end talk, run gates`. While the keys go to the agent, its key is `ctrl+g a` or `ctrl+g f`.
- **After the end.** The frame has the color of the state, and the status row says what that of the details says. What the agent printed last stays.
- While the keys go to the agent, its border is thick and `mauve`, and the last row shows only how to stop typing and how to end the conversation: `type /exit end talk, run gates`. At its right is `other keys go to the agent`, or `keys go to the agent` below 100 columns. Otherwise its border is thin and `line`, and that of the changes is `blue`.
- What the agent draws keeps its own colors. The pictures have a simple conversation in its place.

![The terminal of the agent in 80 columns](images/terminal-ui/talk-to-the-agent-80-columns.png)

## Dialogs

A dialog is in the middle of the screen, at most 76 cells wide, with the background `panel`. The border and the title have the color of its main button. `✕` is at the right of the top line. The last row has the main button with `enter`, then `esc cancel`, and then hints in `dim`. The row above them is for an error, in bold `red`. A text field has the background `surface`. While the daemon is asked, the last row says so instead, and an answer that refuses is the error.

Approve. The signals are listed, and the ones that were not looked at are `yellow`:

![The dialog that approves a task and lists its five reasons](images/terminal-ui/approve.png)

Reject:

![The dialog that rejects a task and asks what is wrong](images/terminal-ui/reject.png)

Start a task, written by hand or from an issue on GitHub. The chosen tab and the chosen agent are `ink` on `blue`:

![The dialog for a new task, with its prompt, the agent, and a choice to talk first](images/terminal-ui/new-task.png)

![The open issues of the repository in the dialog for a new task](images/terminal-ui/new-task-from-an-issue.png)

Below the agents are the branch and the scope, each a field of one row with its name before it and a hint in `dim` while it is empty. The row with the keys has its name in bold `yellow`.

Fix what is wrong. Each fault is in bold `text`, with up to three lines about it in `dim`. Below are what the agent gets and what happens then, in `text`, and in `yellow` how many comments were left out. The last row also has the other ways to go on as small buttons:

![The dialog that fixes a pull request, with a conflict and a failed check](images/terminal-ui/fix.png)

`e` takes the lines about the faults away and shows the prompt and the agents, as for a new task. If something else went wrong in the meantime, a row in bold `yellow` says that the text is from before.

Resume or retry a task: like a new task, in `blue`, with a field for what to add. Above the field, it says in `text` that the changes are kept, whether the conversation goes on, and what the agent is told, and in `dim` what an empty field does. A retry has the agents below the field, and a resume the name of the one that has the conversation:

![The dialog that resumes a task: the changes are kept, the conversation goes on, and what the agent is told](images/terminal-ui/resume.png)

The dialog of a resume opens before Nook knows whether it is possible. Its rows are kept free, so that nothing moves once the answer is there, and until then its main button is `dim`. If only a retry is possible, it becomes the dialog of one, with the reason above in bold `yellow`:

![The dialog of a task that cannot be resumed: the reason, and a retry in a new conversation](images/terminal-ui/resume-gone.png)

Change what a task is asked, or add to the next run that Nook starts by itself: like a retry, in `blue`, with only the field. The title and the main button say what it is for. Above the field, it says in `text` what happens with the text, and in `dim` what holds only sometimes: that an empty field is fine for a conversation, or that the text goes with another run that you start first. If the task has gone on meanwhile, that is said there instead, and what was written stays in the field.

![The dialog that adds a text to the next automatic retry](images/terminal-ui/prompt-add.png)

Check it again: `blue`. Stop it, cancel it, remove its worktree, or keep it from resuming after a usage limit: `red`. These four have no field. They say in `text` what happens and in `dim` what is refused.

The usage of the agents, at most 56 cells wide, in `blue`. Each kind that is used has a section with its name in bold, and an empty row is between them. It only shows something, so its last row has `r refresh` and `esc close`. Each limit has its name in `text`, a bar of 14 cells with `▓` in `text` and `░` in `line`, its share, and the time of its reset in `dim`. From 80% on, the bar is `yellow`, and the share is bold `yellow` with `!` in front. A limit whose reset has passed has no bar and no share. `usage unavailable` is bold `red`, with the reason below:

```text
╭─ Usage ────────────────────────────────────────── ✕ ─╮
│ claude                                updated 2m ago │
│   5 hours          ▓░░░░░░░░░░░░░     5%  20:10      │
│   week             ▓▓▓▓▓▓▓░░░░░░░    49%  Tue 00:00  │
│   week (Fable)     ░░░░░░░░░░░░░░     0%  Tue 00:00  │
│   credits          off                               │
│                                                      │
│  r refresh   esc close                               │
╰──────────────────────────────────────────────────────╯
```

If a later try failed, the numbers stay with their own age at the top. After an empty row, `last try failed 1m ago` is below them in bold `red`, with the reason in `text`. While an agent is asked again, `asking…` follows the age.

Open a pull request:

![The dialog that shows what is pushed and what Nook writes into the pull request](images/terminal-ui/pull-request.png)

Merge a pull request: `green`. The title of the pull request is above rows for the branch, the commit, the checks, and the review. The ways of merging are in a row like the agents of a new task, only if the repository allows more than one. Close a pull request: `red`, with a field of one row for the reason.

Show a pull request or an issue, in `blue`. It only shows something, so its last row has `enter open on GitHub` and `esc close`. It is as high as its text, leaves three rows of the screen free, and scrolls if the text is longer. The text of a pull request is that of the details. The address is `blue` and underlined, like a link:

```text
╭─ issue #52 ────────────────────────────────────────────────────────── ✕ ─╮
│ Login has no rate limit                                                  │
│ Nook recorded this text when the task started. It can be old.            │
│                                                                          │
│ An attacker can try passwords as fast as the server answers.             │
│                                                                          │
│ https://github.com/yournook/app/issues/52                                │
│                                                                          │
│  enter open on GitHub   esc close                                        │
╰──────────────────────────────────────────────────────────────────────────╯
```

It can be over another dialog, which stays as it is behind it.

The issues that wait for a person are a list in `blue`, with the numbers in bold `yellow`. Below the list is why the chosen one waits, in `dim`. The text of an issue is in `green`, because its main button agrees. That button has `a`, not `enter`, so that a second `enter` does not agree to a text that nobody read. It is `dim` on `surface` until the end of the text was on the screen. Each line of the text has `│` at its left, so that it cannot look like what Nook says. What changed since an earlier agreement is above it, in the colors of a diff:

```text
╭─ issue #53 ────────────────────────────────────────────────────────── ✕ ─╮
│ mallory wrote it, and is no member of the repository.                    │
│ An agent would do what this text says, on your computer.                 │
│                                                                          │
│ It changed since you agreed to it:                                       │
│ - It should end after a day.                                             │
│ + It should end after 10 minutes.                                        │
│                                                                          │
│ The whole text now:                                                      │
│ │ Let me log in with my phone number                                     │
│ │                                                                        │
│ │ It should end after 10 minutes.                                        │
│                                                                          │
│ https://github.com/yournook/app/issues/53                                │
│                                                                          │
│                                                                          │
│  a agree   O on GitHub   esc leave it out                                │
╰──────────────────────────────────────────────────────────────────────────╯
```

Drop a task:

![The dialog that drops a task, says what is kept, and takes a note](images/terminal-ui/drop.png)

## What you can do here

`space` opens a list of everything that can be done on the screen, at the bottom left, with a `yellow` border on `panel`. The headings are bold `blue`, the keys bold `yellow`, and what only moves is `dim`. The entry that `enter` takes has the background of a chosen row. Below 100 columns there are two columns.

![The list of the keys of the board, in three columns](images/terminal-ui/keys.png)

## Help

`?` opens the help, at most 100 cells wide and 22 rows tall, in `blue`. It opens at the topic that fits the screen. The topics are at the left, and the chosen one is explained at the right. A word or a key is bold `yellow`, unless it has a color of its own on the other screens. Below is the link to [terminal-ui.md](terminal-ui.md), underlined in `blue`, until the website has pages for the topics.

Every mark and every key of the list above has a place in a topic, and all of a topic fits into 80 columns and 24 rows.

![The help, with the topic about the line on a card](images/terminal-ui/help.png)

## Closed tasks

`v` opens the list of merged and dropped tasks in a frame like that of an open task, in `blue`.

![The list of closed tasks](images/terminal-ui/closed-tasks.png)

## A screen that is not here

Build it from the parts above, and add it to this page with a picture. The pictures come from `crates/nook-tui/src/picture.rs`. After a change of a screen, make them again:

```sh
cargo test -p nook-tui write_pictures -- --ignored
rsvg-convert -w 2232 target/pictures/board-120-dark.svg -o docs/images/terminal-ui/board-dark.png
```

A picture of 80 columns is 1512 pixels wide.
