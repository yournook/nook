# The design of the terminal UI

This page defines how nook's terminal UI is meant to look, so that every screen is built from the same parts. [terminal-ui.md](terminal-ui.md) explains how to use what is built.

If the text of an issue is newer than this page, update this page to match it.

## Principles

- What needs a person is the loudest thing on the screen. It is yellow, or red if something did not pass. Everything else is calm.
- A color has one meaning on every screen.
- Color alone never carries information. A mark, a word, bold text, or a thicker line says the same.
- A task opens over the board, and the board stays visible around it.
- Every action that is possible now is on the screen with its key, and can be clicked.

## Colors

nook paints every cell, including the background, so the theme or the transparency of the terminal does not show through. It asks the terminal for its background and uses the dark or the light set. Without an answer, it uses the dark one.

| Name | Dark | Light | Used for |
|---|---|---|---|
| `ground` | `#1e1e2e` | `#eff1f5` | The background of the board and of an open task |
| `panel` | `#181825` | `#e6e9ef` | The first and the last row, the status row, dialogs, a list that covers part of the board |
| `surface` | `#313244` | `#ccd0da` | What is chosen or under the pointer, buttons, text fields |
| `hover` | `#45475a` | `#bcc0cc` | A button under the pointer |
| `text` | `#cdd6f4` | `#3c3f58` | Text |
| `dim` | `#8d92ab` | `#6c6f85` | Text that matters less: numbers, ages, hints, what waits |
| `line` | `#585b70` | `#9ca0b0` | Borders and rules of what is not chosen |
| `red` | `#f38ba8` | `#c20c35` | Did not pass, removed lines, an action that ends something |
| `yellow` | `#f9e2af` | `#8f5a00` | Needs you, and every key |
| `green` | `#a6e3a1` | `#2b7a1b` | Passed, added lines, an action that moves the task forward |
| `blue` | `#89b4fa` | `#1e5ce0` | The agent is working, headings, a neutral action |
| `cyan` | `#94e2d5` | `#0f7478` | The gates are running, the `@@` lines of a diff, labels of an issue |
| `mauve` | `#cba6f7` | `#7a2fd6` | The name `nook`, the conversation, a merged task |
| `ink` | `#11111b` | `#ffffff` | Text on a colored button |
| `added` | `#26382f` | `#d5ecd0` | The background of an added line |
| `removed` | `#402a36` | `#f5d5dc` | The background of a removed line |
| `note` | `#3a3527` | `#f3e5c3` | The background of the reason above a diff or a log |

- With `COLORTERM` set to `truecolor` or `24bit`, the colors are used as they are. Otherwise each becomes the nearest of the 240 fixed colors of a terminal with 256 colors (16 to 255). The first 16 are never used, because a theme can change them.
- With `NO_COLOR` set, or with `TERM=dumb`, there is no color and no background. Filled buttons and chosen tabs are reversed. `dim`, `line`, and everything that is faded become dim text. What is chosen is still recognizable by its thick border, its `▌` or `▸`, or its bold text.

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

An error has `!` instead of `✗`, so that an error and a failure can be told apart without color.

The steps `Agent`, `Gates`, `You`, and `PR` take the same marks: `✓` green, `✗` and `!` red, `?` yellow, `⠹` blue, `·` and `-` dim. `✗`, `!`, `?`, and `⠹` are bold.

### Tasks that belong together

- What a task waits for is `dim`, even if the other task failed: a person has to act on that one, and its card is yellow or red.
- The tasks before and after the chosen one show the word `Before` or `After` in bold `blue` instead of their age. No lines are drawn between them.
- `Task 12` is a task, and `#12` is an issue or a pull request. A number stands alone only if it is that of the card or row itself, because its place shows what it is.
- The marks in `Depends on` and `Needed by` are green for a task that is done, and `dim` for all others.

### The mark that turns

- The mark of anything that nook runs cycles through `⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏`, 100 ms each, so one turn takes a second. Each is one cell wide. This page writes `⠹` for all of them.
- The mark depends only on the time, so all marks on the screen are the same and turn together. Its color does not change, and nothing blinks, because blinking looks like a warning.
- The mark of anything that nook does not run stands still: `▸` is the mark of a check that GitHub runs. `▸` also stands before the number of working tasks of a project, which is not the mark of a task.
- A gate that waits for another task's gate has `·` in `dim` and no time, because it is not running yet. If `mutants waits for task 19` does not fit on a card, the name of the gate is cut first: `mut… waits for task 19`.
- A gate that has not run yet is `· mutants`, and one that will not run in this run is `- mutants` with `Did not run`. In both cases, the mark and the name are `dim`.
- With motion turned off, `▸` replaces the mark that turns.

## Parts

### First and last row

Both have the background `panel`.

- The first row has the name of the project in bold, preceded by `on` and the machine if that is another one, and then the button `? Help`. At the right are `6 need you` in bold on the background `yellow`, or `Nothing needs you` in `dim`, and `4 of 4 running` in `dim`. While the list of projects is hidden, `●+2 elsewhere` in bold `yellow` follows. This counts the tasks that need you in the other projects, and has `●` if one of those projects has it in the list.
- The last row has the buttons for what can be done now. On the board, they are `space More`, `enter Open`, the actions for the chosen task, such as `a Approve   r Reject   i Talk…`, and `n New`. Less common actions, such as `D Drop`, are only in the menu. In the details, in the closed tasks, and in a conversation, the keys that only move are at the right, in `dim`, and disappear first if there is no room. On the board, those keys are under `space` and `?`, and the usage of the agents takes their place. It is not faded while something is open over the board.
- The usage is at the right end of the last row of the board, in `dim`: `claude  5% 3h41m   49% 1d8h`. The 5 hours come first and the week second, without their names. A limit from 80% on has `!` in front and is bold `yellow`. Below 100 columns, only the active limit is shown. Without numbers, it is `claude  -`, and nothing for Codex. There are no bars. Numbers from before a failure look like any others, and disappear after 30 minutes.
- With two kinds of agents, Claude Code is first, three empty cells separate them, and the buttons up to `r Reject` keep their place. If there is no room for that, each kind has one limit, then only the share. After that, only one kind is shown: one at a limit, one from 80% on, or the first.
- At a limit that stops every agent, words replace the numbers, in bold `yellow`: `! limit reached, no agent can work until 16:40`. If that would leave no room for the buttons up to `r Reject`, or if another kind is used, it is `! limit until 16:40`, and then `! limit 1d8h`. The card of a task that nook resumes after its limit says `Usage limit · resumes at 16:41`. With less room, it is `Resumes at 16:41`, `Resumes 16:41`, and then the time alone.
- The place of the usage does not depend on the chosen task. Two empty cells come before it. The last buttons that do not fit beside it are left out. The usage itself is left out only if not even `space More` would fit beside it.
- A message takes the row above the last one: bold `green`, or bold `red` if something went wrong. A message that only confirms what was done disappears 4 seconds after it was first drawn. A message that says what went wrong, what the user can do next, or something to keep, such as a commit, stays until the next key. Messages that disappear on their own are at the right end of the row, and those that stay are at the left. A message that is too long for the row ends in `…`.

### Selected text

Text selected by dragging with the mouse is `ink` on `blue`, instead of its own colors. Without color, it is reversed and underlined, because the text of an agent can already be reversed. Only the characters of the text are highlighted, not the empty rest of a row. When the button is released, the highlight disappears, and a message says for 4 seconds how many lines were sent to the clipboard of the terminal.

### The review of a task that waits

- The window has the place of the details. The list is 26 columns wide at most and has no frame. Each entry has its reasons in one line, and what they are about in `dim` below it. `●` in `yellow` marks one that was not looked at, `○` in `dim` one that was, and `▌` the chosen one. Below 100 columns there is no list.
- Beside it, the title of each reason is in bold `yellow`, with the line that it is about in `blue` if the lines differ. Below it is what is special about the reason, without the title and the path. The path or the name of the gate comes once, in bold, and right below it what shows it.
- One button in the last row is filled: that of `enter`. It is `yellow` while something is left to look at.

### Long lines

Text in the details and in the fields is broken into rows between words. Both use the same rules, `break_between_words` in `text.rs`. Whether a row can end inside a stretch without spaces depends on how the script is written, not on how wide a character is:

| Text | Where a row ends |
|---|---|
| Chinese and Japanese, also in full width | At any wide character, because there are no spaces. No row begins with a mark that closes, such as `。` or `」`. Half-width katakana is narrow, so a row ends only at a letter with a sound mark, such as `ﾀﾞ`. |
| Korean | At a space. The syllables are wide, but the words have spaces between them. |
| Hindi | At a space. A letter with its vowel sign can take two columns, such as `जो`, and is still part of its word. |
| Thai | At a space. Thai has spaces between phrases, not between words. Finding the end of a word takes a dictionary, which nook does not have, so a row is left short rather than ended inside a word. |
| Emoji | Before and after each one. A flag, a family, and an emoji with a skin color are one character and are never cut. |

A word that is wider than a row fills it and continues in the next one. So does a Thai phrase, which can then be cut inside a word. The cut is always between characters as a person counts them, so no letter loses its vowel sign.

### Buttons

- A button is one row: a space, the key in bold `yellow`, a space, the name in `text`, and a space, on `surface`. One cell separates two buttons. Under the pointer, the background is `hover` and the name is bold.
- The main button of a dialog and the actions of an open task are filled with a color, with key and name in bold `ink`: `green` to approve, push, or open or merge a pull request; `red` to reject, stop, drop, remove, or close a pull request; `mauve` to talk; `blue` for everything else.
- The button to merge stays even if a merge is not possible now, because the user looks for it there. In that case, its key and its name are `dim` on `surface`, it does not change under the pointer, and its name says so in words: `Merge, not yet`, or `Merge, not here` if the branch has commits that nook did not push, or `No merge` in the last row. Pressing it shows why.

### Frames

| | Lines | Color |
|---|---|---|
| A card, a box, a dialog | `╭ ─ ╮ │ ╰ ╯` | `line`, or what the section on that part says |
| The chosen card, an open task, the terminal that gets the keys | `┏ ━ ┓ ┃ ┗ ┛` | The color of the state, or `mauve` for the terminal |

A title is in the top line, starting at the third cell, in bold, with a space on each side. `↓ 9 more` or `1-4 of 10` is at the right end of the bottom line, in `dim`.

### Chosen rows

A chosen row of a list has the background `surface` over its whole width. In the details of a task, it has `▸` in front. If the list has no frame of its own, it has `▌` instead. In the list of tasks, that mark has the color of the state. In the list of projects, it is `yellow` while the list has the keys and `dim` otherwise.

### Fading

- Behind an open task, every color fades 65% of the way to `ground`.
- While the list of projects has the keys, the board fades 50% of the way.
- Behind a dialog, nothing fades.

## The board

- **Columns.** From 100 columns on, there are four. They take 20%, 26%, 32%, and 22% of the width. If nothing is queued, that column folds to 11 cells, and the others take 29%, 45%, and 26% of the rest.
- **The room of Ready.** The user looks at Ready to see which pull requests can be merged, so it is at least 33 cells wide where the others can spare the room. At that width, its cards show the steps with a three-digit number, `✓PR #213`. The cells that its share lacks come from Needs you first, which keeps 28 so that its cards still show their steps. Then they come from Working, which keeps 20 so that `The agent works` still fits. In 120 columns with a queue, that leaves 31 cells for Ready, and its cards say `PR #214 ▸ waits for GitHub`. At this width, what a rule of GitHub still requires is cut, `PR #215 ✓ checks passed, …`, and the step `·PR` in `yellow` shows that the pull request cannot be merged yet. If a branch has commits that nook did not push, that comes before the checks, so that it is not cut, `PR #217 has other commits…`.
- **Columns do not jump.** The widths depend only on the width of the terminal and on whether a task is queued. An empty Needs you keeps its room, because a task that begins to need the user must not move the other columns.
- **Headings.** Name and number are in bold in the color of the column: Queued `dim`, Working `blue`, Needs you `yellow`, Ready `green`. The rule below has the same color, and is `━` for Needs you and `─` for the others. There is one empty row above the headings.
- **Cards.** A card has four rows, followed by one empty row.
  - Top line: the mark in its color, the number, the issue, `run 2` if the task ran more than once, and at the right the age, all in `dim`. The line of the border separates them.
  - Title: bold if the task needs you or is chosen.
  - Reason: `yellow` or `red` if the task needs you, and `dim` otherwise.
  - Bottom line: the steps, if the card is at least 27 cells wide.
- **Quiet.** After a minute without output or an operation, ` · quiet 4m` follows the reason of a card in Working, in the same `dim`, because it is not a warning. If there is no room, the text before it is cut: `The agen… · quiet 4m`.
- **Waits for you.** A conversation in which the agent is waiting is a card in Needs you: the mark `?`, the step `?Agent`, and the reason `Waits for you`, all in `yellow`.
- **The issue on a card.** It is `Issue #176`, or `#176` where there is no room for the word. If there is still not enough room, the age is dropped first, and the number of the issue last. `#176` alone is always an issue, because a pull request is always written `PR #191`. The numbers are not separated by `·`, which is the mark of a step that has not run yet:

  ```
  ╭─ ⠹ 4 ─ Issue #176 ──── 3m ─╮
  ╭─ ⠹ 4 ─ #176 ──── 3m ─╮
  ```

- **A task from the sync.** The word is `Sync` instead of `Issue`, and the row of the list has it too if there is room. What has changed on GitHub since the task started comes after the reason, or in the bottom line, like the priority: `Issue: closed, new text`, or only the first of them where there is less room.
- **The issues in the second row.** The row is there only while an issue waits for you or something is wrong. The background is `ground`. `? 3 issues wait for you` is bold `yellow`. If the issues could not be read, or none gets a task, that is `red` after `!`, with the reason. While the board has the keys, there is one button at the right end, `A Look`, or `S Read now` if no issue is waiting. The button is dropped first if there is no room. A lost connection or a stopped project takes this row instead:

  ```
   ? 3 issues wait for you                                               A Look
   ! Issues last read 4m ago: gh: could not resolve host             S Read now
  ```

- **The run on a card.** `run 2` follows the issue, or the number of the task if there is no issue. The card of a task that ran only once does not show a run. If there is not enough room, the word `Issue` is dropped first, then the run, then the age, and the number of the issue last. A card without room for the run looks like that of a task that ran only once, so it has the word `Issue` again if it fits. With numbers as short as these, the run needs 30 cells beside an issue and 23 without one. The rows of the list do not show the run:

  ```
  ╭─ ⠹ 4 ─ Issue #176 ─ run 2 ──── 3m ─╮
  ╭─ ⠹ 4 ─ #176 ─ run 2 ── 3m ─╮
  ╭─ ⠹ 4 ─ Issue #176 ── 3m ─╮
  ```

- **The step `PR`.** If the mark is the same, the reason gives the difference in words: `PR #40 draft`, `PR #40 lacks the last commit`.
  - `✓PR` in `green`: the pull request can be merged now or was merged.
  - `▸PR` in `blue`: a check is running or GitHub has not decided.
  - `?PR` in bold `yellow`: it needs the user.
  - `·PR` in `yellow`: a rule of GitHub or a commit that nook did not push prevents the merge.
  - `·PR` in `dim`: there is no pull request with the last commit, which includes the time while the task is working again.
- **The number of the pull request.** It follows the step, `✓PR #213`, if the card is at least 27 cells wide plus the width of ` #213`. In that case, the reason leaves it out: `✓ Ready to merge`, `▸ Checks run`, `PR conflicts with main`. On a narrower card, the step is `✓PR`, and the reason has the number: `PR #213 ✓ ready to merge`. The number is on a card only once:

  ```
  ╭─ ✓ 8 ─ Issue #199 ─────── 3m ─╮
  │ Show the issue of a task on … │
  │ ✓ Ready to merge              │
  ╰ ✓Agent ✓Gates ✓You ✓PR #213 ──╯
  ```

- **Border of a card.** `line`, or `red` for Failed and Error. The chosen card has a thick border in the color of its state and the background `surface`.
- **More tasks than fit.** `↓ 3 more` is below the last card and `↑2` in the heading, in `dim`.
- **No task.** One bold line in the middle says so, with the button `n New task` below it.

Below 100 columns, the board is one list, with Needs you first, then Working, Queued, and Ready.

A row has the mark, the number, the issue, the title, the reason, and the age. The issue is `#176` without the word, with a `─` in `line` before it: `⠹ 4 ─ #176 Fix the crash`. It takes its room from the title of its own row, and is left out if fewer than 8 cells would remain for the title.

### Projects

- The list is 22 cells wide, with a rule at its right edge. From 118 columns on, it is always there. Below that, it covers part of the board.
- Each project has two rows, followed by one empty row: its number and name, and then the numbers of its tasks, each in the color of its mark. `?` and its number are bold on the background `yellow`, or reversed without color. A bold `yellow` `●` is in front of a project's number if one of its tasks has begun to need you since its board was last open.
- After the name, a bold `yellow` `■` marks a stopped project.
- The rule is `yellow` while the list has the keys, and `line` otherwise. The chosen card then has a thin border and no background.

### Groups

A group is a heading in the list, and its projects are indented under it by three cells. [Groups of projects](terminal-ui/groups.md) explains how they work.

In 80 columns, with the group folded:

```text
 shop group of 2  ? Help                             8 need you  5 of 8 running
                     │
  Projects           │ rate limiting to … Specs are approved by humans +4   12m
                     │te the API client … lint: passed before, exit code 1… 50m
▌ 1  shop ▸          │ the crash when th… The task changed nothing           1h
▌    ?8  ▸5  ·1  ✓3  │ete accounts never… High risk: deletes data            2h
                     │ber 1               The task changed nothing          10m
  2  website         │ort the customer l… test: exit code 101               25m
     ✓1              │ber 2               test: exit code 101                5m
                     │ge uploads to a ba… agent: exit code 1                 1h
```

- `▾` or `▸` in `dim` follows the name of a group. The row below it has the combined numbers of all its projects. A folded group has the marks of its projects, `●`, `!`, and `■`.
- A chosen group is highlighted with all its projects. On the board of one project, only its own rows are highlighted.
- **The project on a card.** On the board of a group, the project follows the number of the task: `18 · app`. It takes at most 16 cells. It is left out where fewer than 5 cells remain and the whole name does not fit. The age keeps its place, and the rows of the list and of the closed tasks have the project in its own column.
- The first row says `group of 2` in `dim` after the name of the group. The title of a dialog names the project after `·`: `Drop task 18 · app?`.
- Without a group, the list looks the same as without this feature.

## An open task

- **Place.** It leaves four columns and two rows of the board free on each side, or one column and one row below 100 columns. The thick border has the color of the state. The top line has the place among the tasks that need you (`1 of 6`) and the title, and at the right the number, the age, `?`, and `✕`.
- **Steps.** The first row has the steps with ` ─ ` between them, and at the right, in `dim`, what comes next: `Approve goes on, talk goes back`.
- **Status.** The second row has the background `panel`. It gives the status of the task in bold, in the color of the state, and then the reason. At the right are the buttons for the next step, unless the row of actions below has them.
- **List.** It is 46 cells wide. Its border has the color of the state while it has the keys, and `line` otherwise. Headings are bold `blue`, and bold `yellow` above the signals. A signal has `●` in `yellow` or `○` in `dim`, its kind in bold `yellow`, and why in `dim`. The next row shows what it is about. A gate that did not pass is `red`. The right end of a gate's row shows in `dim` how long it took, how long it has been running, or `Did not run`.
- **More.** Rarely needed items are behind the last item of the list, which names them: `What the agent said, logs`. Anything that matters for a decision about the task is never there: the reasons to look at, conflicts, what was not pushed, gates that did not pass, and commits made by hand.
- **Text.** The border is `blue` while it has the keys. The title is bold `blue`. The reason is in the first row, in bold `yellow` on `note`, and `▸` points at the line that it refers to.
- **Diff.** An added line is `green` on `added`, a removed line `red` on `removed`, and an `@@` line `cyan`. The background goes over the whole width, not only behind the text.
- **What was asked.** The prompts are in `text`. What nook says about them and what it added to them is `dim`, with a label, such as `nook added before the prompt:`. Each run has a heading in bold `blue` with its number and its agent, the last run first. The issue comes before the runs. The whole text for the agent is an item of the list, but only if it contains more than the prompt.
  - **Order.** What nook added is shown where the agent got it: above the prompt or below it, with an empty row between. It is in the row of its heading if both fit into 72 cells, and otherwise below the heading.
  - **First row.** It says that there are several runs, and that nook added a text after the prompt of the last one, which can be out of view. A text before the prompt is right below, so the row does not mention it, unless an issue is between them. The row has at most 72 cells, such as `2 runs, last one first · nook added text after the prompt`. An empty row follows it, unless the heading of a run or a text before the prompt comes next.
  - **80x24.** Only five rows of the text are in view, and the start of the last prompt is one of them, unless the task is from an issue. So if a text before the prompt of the last run does not fit into one row, it is cut: `nook added before the prompt, see the whole text: You work in the repos…`. The item of the list has the rest. The row `nook wrote this prompt to fix: conflict with main` is cut at this size too, and takes the place of the empty row. In an earlier run, nothing is cut.
  - **Scrolling.** Nothing is folded, so the scrolling keys and `/` reach every run.
- **Log.** Text in `text`, and lines that report a failure in `red`. Matches found with `/` are `ink` on `yellow`.
- **Actions.** If the frame has at least 26 rows inside, there is a row of filled buttons above the last one: `Approve all 6`, `Reject`, `Talk to the agent`, `Open on GitHub`, and in other states `Fix`, `Resume`, `Retry`, `Open a pull request`, `Merge`, or `Stop`. With fewer rows, they are small buttons in the last row.

A failed task looks the same in `red`.

A pull request is an item of the list. Names are `mauve`, and a request for changes is `yellow`.

Below 100 columns, the list is above the text and has nine rows.

## The conversation

- The terminal of the agent takes 52% of the width, and the changes take the rest. Below 100 columns, only one of them is shown, and `d` switches.
- **Status.** The row below the steps shows the status of the conversation: `⠹ Working` in `mauve`, `? Undecided` in `yellow`, or `✓ Decided` in `green`, and the number of changed files. At its right is the button for the next step: `It is decided`, and then `End talk, run gates`. While the keys go to the agent, the button's key is `ctrl+g a` or `ctrl+g f`.
- **After the end.** The frame has the color of the state, and the status row says the same as in the details. The last output of the agent stays.
- While the keys go to the agent, its border is thick and `mauve`, and the last row shows only how to stop typing and how to end the conversation: `type /exit End talk, run gates`. At its right is `Other keys go to the agent`, or `Keys go to the agent` below 100 columns. Otherwise the agent's border is thin and `line`, and that of the changes is `blue`.
- What the agent draws keeps its own colors.

## Dialogs

A dialog is in the middle of the screen, at most 76 cells wide, with the background `panel`. The border and the title have the color of its main button. `✕` is at the right of the top line. The last row has the main button with `enter`, then `esc Cancel`, and then hints in `dim`. The row above it is for an error, in bold `red`. A text field has the background `surface`. While nook asks the daemon, the last row says so instead. If the daemon refuses, its answer is shown as the error.

Approve. The signals are listed, and those that you have not looked at are `yellow`.

Start a task, written by hand or from an issue on GitHub. The chosen tab and the chosen agent are `ink` on `blue`.

Below the agents are the branch and the scope, each a field of one row with its name before it and a hint in `dim` while it is empty. The row with the keys has its name in bold `yellow`.

Fix what is wrong. Each fault is in bold `text`, with up to three lines about it in `dim`. Below, in `text`, is what the agent gets and what happens then, and in `yellow` how many comments were left out. The last row also has small buttons for the other ways to continue.

`e` hides the lines about the faults and shows the prompt and the agents, as for a new task. If something else went wrong in the meantime, a row in bold `yellow` says that the text is out of date.

Resume or retry a task: like a new task, in `blue`, with a field for what to add. The rows above the field say in `text` that the changes are kept, whether the conversation continues, and what the agent is told, and in `dim` what an empty field does. Below the field, a retry has the agents, and a resume has the name of the agent that has the conversation.

The dialog of a resume opens before nook knows whether it is possible. Its rows are kept free, so that nothing moves once the answer is there, and until then its main button is `dim`. If only a retry is possible, it becomes the dialog for a retry, with the reason above in bold `yellow`.

Change what a task is asked, or add to the next run that nook starts by itself: like a retry, in `blue`, with only the field. The title and the main button say what it is for. The rows above the field say in `text` what happens with the text, and in `dim` what applies only sometimes: that an empty field is fine for a conversation, or that the text goes with another run if you start one first. If the task has moved on in the meantime, the rows say that instead, and what was written stays in the field.

Check it again: `blue`. Stop it, cancel it, remove its worktree, or keep it from resuming after a usage limit: `red`. These four have no field. They say in `text` what happens and in `dim` what is refused.

The usage of the agents, at most 56 cells wide, in `blue`. Each kind that is used has a section with its name in bold, and an empty row separates them. The dialog only shows information, so its last row has `r Ask again` and `esc Close`. Each limit has its name in `text`, a bar of 14 cells with `▓` in `text` and `░` in `line`, its share, and the time of its reset in `dim`. From 80% on, the bar is `yellow`, and the share is bold `yellow` with `!` in front. A limit whose reset has passed has no bar and no share. `Usage unavailable` is bold `red`, with the reason below:

```text
╭─ Usage ────────────────────────────────────────── ✕ ─╮
│ claude                                Updated 2m ago │
│   5 hours          ▓░░░░░░░░░░░░░     5%  20:10      │
│   Week             ▓▓▓▓▓▓▓░░░░░░░    49%  Tue 00:00  │
│   Week (Fable)     ░░░░░░░░░░░░░░     0%  Tue 00:00  │
│   Credits          Off                               │
│                                                      │
│  r Ask again   esc Close                             │
╰──────────────────────────────────────────────────────╯
```

If a later try failed, the numbers stay, with their own age at the top. Below them, after an empty row, is `Last try failed 1m ago` in bold `red`, with the reason in `text`. While an agent is asked again, `asking…` follows the age.

Merge a pull request: `green`. The title of the pull request is above rows for the branch, the commit, the checks, and the review. If the repository allows more than one way of merging, they are in a row like the agents of a new task. Close a pull request: `red`, with a field of one row for the reason.

The issues that wait for a person are a list in `blue`, with the numbers in bold `yellow`. Below the list, in `dim`, is the reason why the chosen one waits. The text of an issue is in `green`, because its main button gives your agreement. That button has `a`, not `enter`, so that a second `enter` does not agree to a text that nobody has read. It is `dim` on `surface` until the end of the text has been on the screen. Each line of the text has `│` at its left, so that it cannot look like something nook says. What changed since an earlier agreement is above the text, in the colors of a diff:

```text
╭─ Issue #53 ────────────────────────────────────────────────────────── ✕ ─╮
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
│  a Agree   O On GitHub   esc Leave it out                                │
╰──────────────────────────────────────────────────────────────────────────╯
```

## What you can do here

`space` opens a list of everything that can be done on the screen, at the bottom left, with a `yellow` border on `panel`. The headings are bold `blue`, the keys bold `yellow`, and entries that only move are `dim`. The entry that `enter` selects has the background of a chosen row. Below 100 columns, there are two columns.

## Help

`?` opens the help, at most 100 cells wide and 22 rows tall, in `blue`. It opens at the topic that fits the screen. The topics are at the left, and the chosen one is explained at the right. A word or a key is bold `yellow`, unless it has a color of its own on the other screens. Below is the link to [terminal-ui.md](terminal-ui.md), underlined in `blue`, until the website has pages for the topics.

Every mark and every key of the list above appears in a topic, and each topic fits completely into 80 columns and 24 rows.

## Closed tasks

`v` opens the list of merged and dropped tasks in a frame like that of an open task, in `blue`.

## A screen that is not here

Build it from the parts above, and add it to this page.
