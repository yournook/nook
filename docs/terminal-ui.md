# The terminal UI

`nook` without a command opens the board of a project: its tasks, as they change. Beside it is the list of all your [projects](#projects). This page says how the board, the projects, the details of a task, the dialogs, and the text fields work, and what depends on your terminal. The text of the UI is English.

[terminal-ui-design.md](terminal-ui-design.md) describes how the terminal UI is meant to look. Not all of it is built yet. This page describes what is.

## Starting and leaving

- `nook` opens in every directory and asks nothing. The directory only decides which board is shown first:

  | Where `nook` starts | What it shows first |
  |---|---|
  | In a registered repository, or in one of its worktrees | The board of that project |
  | In a repository that is not registered | The board that was open last, and which keys add the repository |
  | Anywhere else, also in a directory that was deleted | The board that was open last |
  | Anywhere, while no project is registered | The empty board and the list of projects, where `n` adds one |

- If the project whose board was open last was removed, the first project of the list is shown. If you use several terminal UIs at the same time, the last one that opened another board counts.
- When the input or the output is not a terminal, `nook` prints the help instead.
- Leave with `q` pressed twice, `ctrl+c` pressed twice, or `:q`. The tasks keep running.
- `?` [explains](#help) the words and marks of the screen that you see.
- When the connection to the daemon is lost, a line below the first row says so and the tasks may be out of date. The terminal UI connects again when the daemon is back, but does not start one. After an update of `nook`, leave it and open it again.

## The board

The tasks are in four groups.

| Group | Its tasks | Order |
|---|---|---|
| Queued | Wait for a free slot (`max_parallel`) | The next one to start first |
| Working | The setup, the agent, or the gates run | The newest first |
| Needs you | Nothing moves until you decide or answer: Needs review, Failed, or Error, Passed with a [pull request](#pull-requests) that needs you, or a conversation in which the agent [waits for you](#whose-turn-it-is) | Needs review, the conversations, and the pull requests, then Failed, then Error, each with the newest first |
| Ready | Passed, and nothing is wrong with its pull request | The newest first |

From 100 columns on, the groups are columns. From 118 columns on, the list of projects is beside them. If there are enough rows, a box below them shows the signals of the chosen task, its gates, how many commits and files it has, and its prompt. In a narrower terminal they are one list, with the tasks that need you at the top. A task that was merged, cleaned, or dropped is not on the board. The first row counts it as closed, and `v` [lists it](#the-closed-tasks).

### The marks on a card

A card shows the mark and the number of the task, how long it has been in its state, the first line of its prompt, what it is doing or why it stopped, and how far it is.

For a task [from an issue](#tasks-from-an-issue), the issue follows the number of the task: `4 ─ issue #176`. A narrow card and the list show only `4 ─ #176`. A pull request is always written `PR #191`, so `#176` alone is the issue. A very narrow card leaves out the age before the issue.

If a task ran more than once, `run 2` follows, or the number of its last run: `4 ─ issue #176 ─ run 2`. Each retry, each fix, each recheck, and each [conversation about a task that has stopped](#a-conversation-about-a-task-that-has-stopped) is a run, also a conversation in which nothing happened, and a run that is still queued. It is the number that `nook status <task-id>` shows as `runs`. A narrow card leaves it out before the age and the number of the issue, and the list does not show it. The details show it too.

| Mark | Of a task | Of a step in `✓agent ✓gates ?you ·PR` |
|---|---|---|
| `·` | Queued, or its gate [waits for another task](#exclusive-gates) | Not yet |
| `⠹`, which turns | Working | Runs now |
| `?` | Needs review, a pull request that needs you, or an agent that waits for you | Waits for you |
| `✓` | Passed, or merged | Done |
| `✗` | Failed | Did not pass, or you rejected it |
| `!` | Error | Stopped with an error |
| `-` | | Not needed: no one had to decide |

`PR` is `✓` once the [pull request](#pull-requests) can be merged now. What happens to it on GitHub is [on the card and in the details](#after-the-pull-request-is-open).

| The pull request | Step |
|---|---|
| There is none yet, or it lacks the last commit | `·PR`, dim |
| It is from an earlier run, and the task works again | `·PR`, dim |
| Checks run, or GitHub has not decided yet | `▸PR`, blue |
| It needs you: a check failed, a conflict, changes requested, closed without a merge | `?PR`, yellow, in Needs you |
| A rule of GitHub stops the merge: a draft, a required approval | `·PR`, yellow, and the card says why |
| [Somebody else pushed to it](#after-the-pull-request-is-open), so Nook does not merge it | `·PR`, yellow, and the card says why |
| It can be merged | `✓PR`, green |
| It was merged | `✓PR`, green |

A card that is wide enough has the number of the pull request in the step, such as `✓PR #213`, and then its reason leaves the number out:

```
╭─ ✓ 8 ─ issue #199 ─────── 3m ─╮
│ Show the issue of a task on … │
│ ✓ ready to merge              │
╰ ✓agent ✓gates ✓you ✓PR #213 ──╯
```

A narrower card has `✓PR`, and its reason begins with the number: `PR #213 ✓ ready to merge`.

### Quiet, or waiting for you

A card in Working says how long the agent or the gate has printed nothing, once that is a minute. The details and `nook status` say it too:

```
│ the agent works               │
│ the agent works · quiet 4m    │   no output for a while
│ waits for you                 │   a conversation where it is your turn, with ? as its mark
```

- **Quiet is not stuck.** A long build prints nothing either. When something is printed again, the words go away.
- **An agent that has printed nothing yet** is not called quiet. `claude --print` prints only at its end, so its silence says nothing, and the card says `the agent works` all the time. The same goes for a gate without any output, and nothing is said about the setup.
- **Nothing of this is recorded.** The daemon knows it only while the step runs.

#### Whose turn it is

If the agent of a conversation waits for you, the task moves to Needs you with the mark `?`, and you get [a notification](#notifications). Only its place on the board changes. Its state is still Running, it keeps its slot, and the first row counts it among those that run. This is also so if you marked the conversation as decided.

- **When it counts as waiting.** The agent has been quiet for 10 seconds. It is back in Working as soon as you send something with `enter`, or once its screen has moved on its own for 2 seconds. This is slower than [the line in the conversation](#the-keys), so that a card does not jump back and forth.
- **A question or a permission** counts too. Nook does not read which one it is. No agent tells Nook that it asks, but a dialog that waits for an answer stands still.
- **Which agents it works for.** Those that move their screen while they work, such as with a mark that turns or a clock. Nook believes the silence of an agent only after its screen has moved for 2 seconds since the conversation began, or if it was given nothing to do yet. Of an agent that works without any sign, the card never says that it waits, only `talking with you · quiet 4m`.
- **It is a guess.** An agent that stops moving its screen for 10 seconds in the middle of its work looks as if it waited.

### The mark that turns

The mark of what Nook runs now goes through `⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏` once a second: that of a working task, of its step, of its gate, and of an agent that works in a conversation. All of them turn at the same time.

- **It does not say that something moves on.** The mark also turns while an agent or a gate hangs. [How long it is quiet](#quiet-or-waiting-for-you) can tell. Beside the gate that runs is how long it has been running, such as `⠹ test 1m 20s`, in the details and in the box below the board. On a file system that does not record when a file was created, the time is missing.
- **What does not turn.** `▸` stands for a check of a pull request that runs, because GitHub runs it, and for the number of working tasks in the list of projects.
- **It costs little.** The screen is drawn 10 times a second only while such a mark is on it, and otherwise once. The terminal gets only the cells that changed.
- It also turns with `NO_COLOR` and over SSH.

Turn the motion off in `~/.nook/nook.toml`, and open `nook` again:

```toml
[screen]
motion = false
```

The mark is then `▸`. The setting belongs to you, so the `nook.toml` of a repository cannot have it.

### The keys of the board

| Key | What it does |
|---|---|
| `h`, `j`, `k`, `l`, the arrows | Moves between the cards. In the list, only up and down. `h` from the first column goes to [the projects](#projects) |
| `gg`, `G`, `home`, `end` | Goes to the first or the last card of the column, or of the list |
| `ctrl+d`, `ctrl+u` | Moves down or up by three cards |
| `tab`, `shift+tab` | Goes to the next or the previous task that needs you. If none in this project does, it goes on to the next project that has one |
| `w` | Goes to [the projects](#projects) |
| `1` to `9` | Goes to the project with that number |
| `b` | Hides the list of projects, or shows it again |
| `enter` | Opens the details of the chosen task |
| `/` | Finds a task by its number, its prompt, its reason, or its branch |
| `n` | Starts a new task |
| `i` | [Talks with the agent](#talking-with-the-agent) of the chosen task: goes on with the conversation, or starts one about a task that has stopped |
| `n`, `N` after `/` | Goes to the next or the previous task that was found. `esc` ends the search, and `n` starts a new task again |
| `a`, `r`, `s`, `t`, `c`, `p`, `m`, `X`, `D` | [Does something with the chosen task](#what-you-can-do-with-a-task) |
| `o` | Shows [what was asked](#what-was-asked) in the details of the chosen task |
| `O` | Opens the pull request of the chosen task on GitHub, or else its issue |
| `P` | Shows [what Nook knows about the pull request](#look-at-a-pull-request-or-an-issue) of the chosen task, or else about its issue |
| `u` | Shows [how much of your plan is used](#the-usage-of-claude-code) |
| `v` | Lists [the closed tasks](#the-closed-tasks), as a click on their number in the first row does |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](#help) |
| `:` | Takes [a command](#commands) |

A click chooses a card, and a click on the chosen card opens its details. A click on an underlined number, such as `PR #40`, [shows that pull request or issue](#look-at-a-pull-request-or-an-issue) and chooses nothing. The wheel moves through the column under the pointer. The buttons in the last row, also those of the details, do the same as their keys when you click them.

### Messages

The row above the last one says what came of your last action.

- **A message that only confirms something**, such as `The project is now called api.`, is at the right, and goes away after 4 seconds, or at the next key. The 4 seconds begin when the message is on the screen. A message that comes while a dialog or a field is open waits until you close it.
- **Everything else** is at the left, and stays until the next key: what went wrong, what you can do next, such as `Rejected task 4. t runs the agent again.`, the commit that has the changes of a dropped task, and the question whether to leave.

### The usage of Claude Code

If an agent of one of your projects runs Claude Code, the last row of the board says at the right how much of your plan is used, and how long it is until each limit starts again:

```text
claude  5% 3h41m   49% 1d8h
```

The first limit is that of 5 hours, and the second that of a week.

From 80% on, or if Claude Code says so, a limit has `!` in front and stands out. Below 100 columns, only the limit that Claude Code marks is there. The usage stays in its place whichever task is chosen. If there is not enough room for all buttons, the last ones are left out, and `space` lists them all. While you type after `/` or `:`, the field has the whole row.

`claude  -` says that Nook asks Claude Code but has no numbers: there was no answer yet, the first try failed, the last numbers are too old, or every limit has started again since.

If a later try fails, for example because the computer is busy, the last numbers stay until they are 30 minutes old. They look the same on the board. After that they could be far from the truth, and the hyphen takes their place.

`u`, or a click on the usage or the hyphen, opens a dialog with every limit that Claude Code reports, the time at which each one starts again, whether credits pay for more, and how old the numbers are. If the last try failed, the dialog says when and why.

| Key | What it does |
|---|---|
| `r` | Asks Claude Code again |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

Nook asks Claude Code itself, with `claude -p /usage`, when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. It calls no model, costs nothing, and takes no slot. It runs in the data directory of Nook, outside your repositories, without your hooks, plugins, and MCP servers, and leaves no session behind. Nook does not read your login. It uses the command and the `[env]` of the first agent whose command is `claude` or an absolute path that ends in `/claude`, whatever the agent is called. The numbers need a login with a plan: with an API key there are none.

## Projects

The list of projects shows every project that is registered on this computer, in the order in which you added them, and how many of its tasks need you (`?`), work (`▸`), wait for a slot (`·`), and are ready (`✓`). Nook follows all of them, whichever board you look at.

The number of tasks that need you has a background while it is not zero. `●` is in front of a project in which a task began to need you since you last had its board open. Opening the board removes it. Moving past the project in the list does not. Tasks that already waited when you started `nook` do not get it.

From 118 columns on, the list is beside the board, and `b` hides it. In a narrower terminal `w` opens it over the board. While the list is hidden, the first row says how many tasks need you in the other projects, for example `●+2 elsewhere`.

Either the board or the list has the keys. The other one steps back: the board fades, or the edge of the list is gray. While the list has the keys, they only manage projects and never do anything to a task.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Shows the board of the next or the previous project |
| `gg`, `G`, `home`, `end` | Shows the board of the first or the last project |
| `enter`, `l`, `right` | Goes to the board that is shown |
| `1` to `9` | Goes to the board of the project with that number |
| `esc`, `w`, `h`, `left` | Goes back to the project from before |
| `n` | Adds a project |
| `e` | Changes the name of the project on the screen |
| `D` | Removes the project from Nook |
| `b` | Hides the list |
| `u` | Shows [how much of your plan is used](#the-usage-of-claude-code) |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](#help) |

A click on a project opens its board. A click on the name of the project in the first row, or on the number of tasks elsewhere, opens the list. Each project keeps its chosen card.

**Adding.** The dialog lists the Git repositories that Nook finds, and what you type narrows the list. If you started `nook` in a repository that is not registered, it is the first one. Nothing is registered until you confirm. Nook looks beside the repositories of your projects, and in your home directory down to four levels. It skips hidden folders, `node_modules`, `target`, and the folders `Library`, `Applications`, `Desktop`, `Documents`, `Downloads`, `Movies`, `Music`, `Pictures`, and `Public` of your home directory. For a repository that is not listed, type its path, beginning with `/` or `~`. Adding does the same as `nook init`: if the project gets a new `nook.toml`, review it and commit it to the default branch.

**Removing.** Nook no longer shows the project and runs no tasks in it. Nothing is deleted, and when you add the repository again, its tasks are back. A project with a task that is queued, runs, or is being pushed is not removed, and the dialog says which task it is.

A project that you add, rename, or remove on the command line meanwhile is shown the next time that you start `nook`.

## The details of a task

The details open over the board. The list has everything there is to look at, and the text beside or below it shows what is chosen. The most important thing is chosen first: the first signal, the gate that failed, the reason of an error, the pull request, or the log that is being written.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Moves in the list, or scrolls the text if it has the keys |
| `l`, `right`, `enter` | Gives the keys to the text |
| `h`, `left` | Gives the keys back to the list |
| `g`, `G`, `home`, `end` | Goes to the first or the last item or line |
| `ctrl+d`, `ctrl+u` | Scrolls the text by half of its height, also from the list |
| `/` | Finds something in the text, also from the list |
| `n`, `N` after `/` | Goes to the next or the previous line that has it, until `esc` ends the search |
| `n` | Starts a new task |
| `i` | [Talks with the agent](#talking-with-the-agent): goes on with the conversation, or starts one about a task that has stopped |
| `a`, `r`, `s`, `t`, `c`, `p`, `m`, `X`, `D` | [Does something with the task](#what-you-can-do-with-a-task) |
| `o` | Chooses [what was asked](#what-was-asked) in every run, with what Nook added |
| `O` | Opens the pull request of the task on GitHub, or its issue if it has no pull request or while what was asked is chosen |
| `P` | Shows [the pull request or the issue](#look-at-a-pull-request-or-an-issue) that is chosen in the list, or else the pull request of the task, or else its issue |
| `e` | Shows the standard error of a log instead of its standard output, and back |
| `tab`, `shift+tab` | Opens the next or the previous task that needs you |
| `space`, `?`, `:` | As on the board |
| `q`, `esc` | Goes one step back: from the text to the list, and from the list to the board, or to the closed tasks if you came from there |

A click on an item chooses it, a click on the text gives it the keys, and a click on `✕` or outside closes the details. The wheel moves what is under the pointer.

A drag over the text or over the reason above it [copies it](#copying-text).

- A signal with `●` is one that you have not looked at, and `○` marks one that you have. Nook remembers it until you leave `nook`. The signals of a new commit, of a recheck, of a retry, or after a conversation have to be looked at again.
- After a recheck, a retry, or a conversation, the gates of the last run are shown first, and those of the earlier runs at the end. If no gate ran because a conversation [changed nothing](#a-conversation-about-a-task-that-has-stopped), the gates of the run before are first.
- `▸` in front of a line of the text marks the line that was found, or the one that the chosen signal is about.
- If a log has only a standard error, that is shown.
- The log of a step that runs is followed while its end is in view. Scroll up to stay at a place, and press `G` to follow it again.
- Of a patch over 64 MiB, only the beginning is shown.

### What was asked

`o` shows the prompt that you wrote. If the agent ran more than once, the prompt of every run is there, the last one first, each with the number of its run and its agent. The first line says how many runs there are, such as `2 runs, last one first · Nook added text after the prompt`. Scroll down for the earlier ones.

- **What Nook added.** An agent can get more than your prompt, because its `prompt` in `nook.toml` is [a text around it](#agents), and because Nook tells an agent that works alone [how to leave a note](#what-the-agent-tells-you). What came before your prompt is above it, and what came after is below it, so you read both in the order in which the agent got them:

  ```text
  Nook added text after the prompt. See below.
  Nook added before the prompt: /pstack:poteto-mode

  Use the new logger in the mailer

  Nook added after the prompt:
  Nook, which started you, adds this: nobody can answer you while you work. …
  ```

  The first line says that there is a text after the prompt, because that can be out of view. If the task is from an issue, the issue comes first, so the line also says if there is a text before the prompt.
- **A long text before the prompt.** In the last run only its beginning is there, after `Nook added before the prompt, see the whole text:`, so that the start of your prompt stays in view. The next item in the list has the rest. The earlier runs have no such item, so nothing is cut there.
- **The whole text.** If the agent of the last run got more than the prompt, `the whole text for the agent` is the next item in the list. It shows that text as one piece, with the prompt in its place. `nook status <task-id>` prints the whole text of every run.
- **A retry with a text.** The agent also got what you asked for before: the first prompt, with the text of the issue if there is one, and then what you added in earlier retries. Each part is under a heading that says what it is, and what you wrote last is at the end. This counts as text that Nook added before the prompt, so the whole text has all of it.
- **When the parts cannot be told apart.** If your prompt is not in the text as you wrote it, or is in there more than once, the first line says that the agent got another text, and the whole text is below the prompt.
- **The same prompt again.** If an earlier run had the same prompt as a later one, only the number of that run is there.
- **A fix.** The line above the prompt says what was to be fixed, such as `Nook wrote this prompt to fix: conflict with main`. You confirmed that prompt before the fix started.
- **A conversation about a task that has stopped.** The prompt is the last one that you wrote. What Nook told the agent is before and after it.
- **A task from before Nook recorded the prompts** says `No prompt was recorded`. So does a conversation that you started without one.

### What the agent tells you

Nobody can answer an agent that works alone, so what it found out is in its last message. The details have that message for every run, the last one first, under `what the agent said`. `nook task message <task-id>` prints it, and `--run 1` that of the first run.

If the agent has something that needs a person, it can leave a **note** in that message: something that it found outside its task, or a decision that it could not make. The task then needs you, also if every gate passed. The card says `note:` with the first line of the note, and the details show all of it.

- **`a` says that you have read it.** The task is then Passed, and Nook pushes it and opens its [pull request](#pull-requests) as without the note. Nothing is pushed before that. The note itself is not in the pull request.
- **Other answers.** `r` rejects the task, so that the agent can do it again, and `i` starts [a conversation](#a-conversation-about-a-task-that-has-stopped), in which Nook gives the agent the note.
- **A note stays until you decide.** `c` and another run do not take it away. If a gate did not pass, the task is Failed as always, the card has `note` in front of the reason, and the note is in the details.
- **The agent wrote it,** and it can be wrong. It never makes a task pass.
- **How the agent knows.** Nook adds a short text at the end of what every agent gets that works alone. [What was asked](#what-was-asked) shows it. It tells the agent to end its last message with this if it has something for you, and to leave it out otherwise:

  ```text
  <nook-note>
  A retry can hang in the mailer.
  </nook-note>
  ```

- **In a conversation** Nook adds no such text and looks for no note, because the agent can ask you directly.
- **If the agent gets the form wrong,** for example without the last line, Nook still shows what is there as a note and says that it is a guess.
- **What counts as the last message** is the end of what the agent printed, at most 16 KiB. `claude --print` prints nothing else. Of an agent that prints all that it does, you see the end of that, and the log has the rest. Nook looks for a note only there, and not in a prompt that the agent printed. It keeps at most 4 KiB of a note. If something was cut, the details say so.

The text cannot be turned off or changed, because Nook reads exactly this form.

### An issue from a note

A note is often about something that needs an issue of its own. `I` opens one on GitHub from the note that is chosen in the details, or else from the last note of the task that has no issue yet. `:issue` does the same.

- **Nook fills in the title and the text.** The title is the first line of the note. The text is the whole note, then a line that says which task and which run it comes from, its branch, and its pull request if it has one in the same repository. If the note was cut, the text says so. You can change both, and `tab` goes from one to the other.
- **You see what is sent.** The dialog shows the repository, and that anyone who can read it can read the issue. The title and the text are sent as the dialog shows them. Only the spaces around the title go. `up` and `down` in the text go through all of it.
- **Paths of your machine.** If the title or the text names a path in your home folder, such as `/Users/mika/app/log.txt`, the dialog says so in a line that begins with `!`, while you type. It does not stop you from sending it.
- **Nothing is sent before `enter`.** Nook never opens an issue on its own. `esc` closes the dialog, and nothing is sent.
- **Once for each note.** The details show `issue #61` beside the note, and the number and the address above its text. `I` then says that it was opened already, and so does the daemon, also for a request from another window.
- **If it does not work,** the dialog stays open with what you wrote, and says why: `gh` is missing or not logged in, the repository does not allow issues, or it has no remote on GitHub. `enter` tries again.
- **No labels and no milestone.** Give them on GitHub. Who may not triage the repository cannot set them, and GitHub leaves them out without saying so.

## The closed tasks

`v` lists the tasks that were merged, cleaned, or dropped, with the last one first: how each ended, and why. Of a dropped task, the reason is your note. Their worktrees are gone, but everything that Nook recorded is still there.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, `g`, `G`, `ctrl+d`, `ctrl+u` | Moves in the list |
| `enter` | Opens the details with the results and the logs. `q` comes back to the list |
| `t` | Runs a dropped task again |
| `/` | Finds a closed task, as on the board |
| `q`, `v`, `esc` | Goes back to the board |

A click on the chosen task opens it, and one outside closes the list. A merged or cleaned task cannot run again.

## What you can do with a task

Each key but `i` opens a dialog, and nothing happens before you press `enter` there. The last row of the board and of the details shows only the keys that the state of the task allows. Another one says why it does nothing.

| Key | What it does | When | The same as |
|---|---|---|---|
| `n` | Starts a new task | Always | `nook run` |
| `a` | Approves the task, with a note if you write one | Needs review | `nook task approve` |
| `r` | Rejects the task. It needs a reason | Needs review | `nook task reject` |
| `s` | Stops the setup, the agent, or the gates | Working | `nook task stop` |
| `i` | Starts [a conversation](#a-conversation-about-a-task-that-has-stopped) with the agent about the task, at once | Needs review, Failed, Error, or Passed | |
| `t` | Lets the agent [fix what is wrong](#fix-what-is-wrong) | Failed, or Passed with a pull request that needs you | |
| `t` | Runs the agent again in the same worktree, with what you asked for before and what you add to it. A dropped task gets a new worktree from its branch | Failed after you rejected the task, Error, or Dropped. For another Failed task, press `t` again in the dialog for a fix | `nook task retry` |
| `c` | Runs the gates again on the same commit, or gives those that [did not finish](#gates-that-did-not-finish) more time | Needs review, Failed, or Error, if there is a commit and you did not reject the task | `nook task recheck` |
| `p` | Pushes the task and opens a [pull request](#pull-requests) | Passed, if it has commits that its pull request lacks | `nook task pr`, which does not ask |
| `m` | [Merges the pull request](#merge-or-close-it) on GitHub | Passed, if its pull request can be merged now | `nook task merge <id> --pr <number>`, which does not ask |
| `X` | [Closes the pull request](#merge-or-close-it) on GitHub without a merge, with a comment if you write a reason | If the task has an open pull request | `nook task close-pr`, which does not ask |
| `D` | Drops the task, with a note if you write one: removes the worktree and keeps the branch and the logs. Cancels a task that has never run | Every open state but Working | `nook task drop` |
| `I` | Opens [an issue from a note](#an-issue-from-a-note) of the agent | If the agent left a note | |

- **The daemon decides.** A dialog stays open until the daemon has answered. If the task has changed in the meantime and the daemon refuses, the dialog says why, and nothing else happens.
- **Approve** lists every reason why the task needs you and says how many you have not looked at, also from the board. It can be confirmed once the reasons of the last run have been shown.
- **Run again** takes what you want to add. The agent gets the first prompt, with the text of the issue if there is one, then what you added in earlier retries, and this last. After a rejection, your reason is already in the field. If you leave the field empty, the agent gets only the first prompt again. The agent is that of the last run until you choose another one.
- **New task** takes the prompt, and after `tab` the agent, whether you [talk with it](#talking-with-the-agent), the name of the branch, and the scope. A branch that you do not name is called `nook/<id>`, or after the title of the [issue](#tasks-from-an-issue). Once the task is created, a message says the name that it got. Patterns of the scope are separated by spaces, so a pattern with a space in it needs `nook run --scope`.
- **Drop** commits what was not committed to the branch first, and says which commit that is. Ignored files, such as build output, are deleted. If you edited a file that Nook copied into the worktree, such as `.env`, the task is not dropped, because Nook does not commit those. To remove a merged branch too, use `nook task clean`.
- After an action in the details, they stay open and show the new state. Only dropping goes back to the board, and a merge that closed the task. On the board, the next task that needs you is chosen once this one does not need you anymore, unless you approved one that can get a pull request: it stays chosen, so that you see its pull request, or why there is none. After `n`, the new task is chosen.

| Key in a dialog | What it does |
|---|---|
| `enter` | Confirms |
| `esc`, or a click on `✕` | Closes the dialog without doing anything. A request that was already sent is not taken back |
| `tab` | Goes to the next row |
| `shift+tab` | Goes to the previous row |
| `ctrl+t` | For a new task, switches between writing it and the [open issues](#tasks-from-an-issue) |
| `left`, `right` | Chooses another agent, in its row, or another way of merging |
| `space` | Chooses whether you talk with the agent, or turns the draft on or off, in its row |
| `up`, `down` | Scrolls the reasons, what is wrong, or the text of a pull request, if they do not fit |

A click outside closes a dialog too, but not one in which you wrote something.

`space` lists what you can do on the screen that you see. Press the key of an entry, choose it with `up`, `down`, and `enter`, or click it. `esc`, `space`, or a click outside closes the list.

## Fix what is wrong

If it is clear what is wrong with a task, `t` says what it is and what the agent will get. `enter` starts the agent without a conversation, in the same worktree and on the same branch. Nook never starts a fix on its own.

| What is wrong | What the agent gets |
|---|---|
| A gate did not pass | The end of its log |
| A check of the pull request failed | The end of its log |
| The pull request conflicts with its base branch | The commit to merge and the files in conflict |
| A review requests changes | The comments of the pull request |
| The pull request was closed without a merge | The comments of the pull request. It does the task again in another way |

The dialog lists everything that is wrong, and one fix is for all of it. The agent also gets what you asked for in the first place, and what you added in later retries. Nook writes the prompt from fixed texts, not with an AI.

| Key in the dialog | What it does |
|---|---|
| `enter` | Starts the fix |
| `e` | Shows the whole prompt, to change it or to choose another agent first |
| `i` | Starts [a conversation](#a-conversation-about-a-task-that-has-stopped) instead |
| `t` | Runs a Failed task again with what you asked for, and with what you add to it |
| `D` | Drops the task, if its pull request was closed |
| `esc` | Does nothing |

- **All gates run again,** and the result is judged like any other change. An approval from before does not count for the new commit. If the task is Passed, Nook pushes the commit to the same pull request, unless you set `auto = false`. If that one was closed, a new one is opened. Nothing is pushed if the task is not Passed.
- **The details show what the fix changed,** in a section of its own.
- **If the agent changed nothing,** the card says so, nothing is pushed, and the task still needs you.
- **Nook asks GitHub again** when you open the dialog and when you press `enter`. If nothing is wrong anymore, or something else is, no agent starts, and the dialog says why. If GitHub does not answer, what it said last counts.
- **Of a long log,** the agent gets at most the last 16 KiB, and less if there are many logs. The prompt then says that the log was cut and where the file is.
- **Only comments of people who belong to the repository** are in the prompt: its owner, members of its organization, and collaborators. Anyone can comment in a public repository, and nobody watches the agent while it works. The dialog says how many comments were left out. You can add one with `e`.

## Tasks from an issue

In the dialog for a new task, `ctrl+t` or a click on `From a GitHub issue` lists the open issues of the repository, the newest first. Type to find one by its number, its title, or a label, choose it with `up` and `down`, and press `enter`. Its title and text are then in the field for the prompt. Read them, and change or add what you like, before `enter` starts the task.

- What you wrote in one tab is still there when you come back to it. `ctrl+t` from the text of an issue goes back to the list.
- The branch gets its name from the title, and the directory of the worktree has the same name: `Fix the login` becomes `fix-the-login`, and `Añadir el menú` becomes `anadir-el-menu`. A long title is cut at the end of a word, after at most 55 characters. If the title has a letter that is not an English one even without its accent, such as in `OAuthのログインを直す`, or if it has no letter or digit at all, the name is the number of the issue, such as `issue-52`. The same goes for a title that is only `Nook` or `HEAD`, because such a branch would be in the way of others.
- The name is in the field for the branch, where you can change it. If you leave it as it is and it is taken, Nook adds a number, as in `fix-the-login-2`. Taken are the names of local branches, of branches on `origin` that your repository knows, and of earlier tasks. A name that you typed is used as it is, and the task does not start if it is taken. It also stays in the field if you choose another issue afterwards. Empty the field to get the name from the title.
- An issue that a task was started from has the number of that task at the right, and `enter` opens the task. Once the task is closed, you can start another one.
- Nook records the issue as you read it. If it changes on GitHub later, the task still shows the text from then. `o` shows it, and below it [what was asked](#what-was-asked) in every run.
- Anyone can write an issue in a public repository. Nook removes escape sequences and other control characters from its text, and the agent gets it as one text. If the title begins with a character such as `-` or `/`, which could be an option or a command for the agent, the text begins with `Issue #52: ` instead.
- The comments of an issue are not read.
- The newest 1,000 entries are listed, and GitHub counts pull requests among them.
- It needs the same as [a pull request](#pull-requests). If something is missing, the tab says what, `enter` tries again, and you can still write a task in the other tab.

`nook run --issue 52` starts the same task without the dialog. The prompt, the name of the branch, and what Nook records are the same, and the board, the details, and the pull request show the issue in the same way. These are the differences:

- You do not see the text before the agent gets it, so read the issue on GitHub first.
- A prompt after the number, as in `nook run --issue 52 "Keep it short."`, is added to the text of the issue as a paragraph of its own. `--branch` names the branch, and `--interactive` starts a conversation about the issue.
- Any issue of the repository works, also one that is too old for the list. A closed one gives a warning, and the task starts.
- An issue that has a task already gets another one.
- If the issue does not exist, was moved to another repository, or is a pull request, or if `gh` is missing or not logged in, the command says so and creates no task.

## Talking with the agent

In the dialog for a new task, go to `Talk with the agent` with `tab` and press `space`. Then the agent does not work alone: its own screen opens in the terminal UI, and you type to it as in any terminal. A prompt is optional. This is the same as `nook run --interactive`, and the agent needs `interactive_args` in `nook.toml`. `i` comes back to a conversation that goes on, also to one that was started by `nook run --interactive`.

### A conversation about a task that has stopped

`i` also starts a new conversation about a task that is Needs review, Failed, Error, or Passed. It opens at once, without a dialog.

- **The agent** is that of the last run, in the same worktree and on the same branch, so everything that it changed is there. It is a new session, which does not remember the one before, and it needs `interactive_args` with `{prompt}` in `nook.toml`.
- **What it is told.** Nook gives it what you asked for, why the task stopped, the gates that did not pass and where their output is, the signals, the last note that an agent left for you, and the reason if you rejected the task. It is asked to read that and to wait for you. [`o`](#what-was-asked) shows all of it.
- **No slot is needed.** It starts also if `max_parallel` tasks run. No other task starts until fewer than `max_parallel` run again.
- **The end** is that of every conversation: Nook commits the changes and runs the gates, and compares with the commit that the task started from. An approval from before does not count for the new commit.
- **Nothing happened.** If you sent the agent no message and nothing changed, the task is as it was before, with its state, its reason, its signals, and your decision, and no gate runs. It does not matter how the conversation ended: with `f`, with `s`, because the agent exited, also with an error, or because you stopped the daemon.
  - `enter` alone, and `/exit`, `/quit`, `exit`, or `quit` are no message. Everything else that you send is one, also the answer to a question of the agent if you type more than `enter`.
  - A change is a file that is not as it was, a commit, another branch or tag, or a setting of the repository. If Nook cannot tell, the gates run. In a repository with submodules they always run.
  - Files that Git ignores and those that Nook copied into the worktree, such as `.env`, do not count, because the gates would not commit them either.
  - If the daemon was killed or crashed during the conversation, the task is Error, as for every task that runs. `c` runs its gates again.
- **You wrote something, but nothing changed.** A Passed task is Passed again at once, with the decision it had, and no gate runs. Every other task goes through the gates again.
- `t` lets the agent work alone again, if the task was started so.

A task whose worktree was never ready, for example because the setup failed, has nothing to talk about. Run it again with `t`.

### The keys

Every key and everything you paste goes to the agent, also `ctrl+c` and `esc`. Only `ctrl+g` belongs to Nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter` | Types to the agent again |
| `ctrl+g` | Sends `ctrl+g` to the agent and types again |
| `a` | Marks the conversation as decided, or takes that back |
| `f` | `end talk, run gates`: ends the conversation. Nook commits the changes and runs the gates. If the task passes, Nook pushes it and opens [its pull request](#pull-requests). Later, `i` starts [another conversation](#a-conversation-about-a-task-that-has-stopped) |
| `q`, `esc` | Goes back to the details and ends nothing. The agent goes on, and `i` comes back to it |
| `d` | Shows [the changes](#the-changes) in place of the screen of the agent, or goes back. In a window of 100 columns or more both are there, and `d` chooses the one that the next keys scroll |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls the changes, or what the agent printed before |
| `s`, `n`, `o`, `O`, `P`, `space`, `?`, `:` | As in the details |

The line above the screen of the agent says where the conversation stands:

| | What it means |
|---|---|
| `⠹ working` | The agent got a message or prints something |
| `? undecided` | The agent has been quiet for 2 seconds, so it is your turn. The number of files that changed since the start of the conversation follows |
| `✓ decided` | You pressed `a` |

- **Working or waiting** is a guess. An agent does not say whether it waits for you, so Nook goes by what it prints. One that thinks without moving anything on its screen looks as if it waited. The board [is more careful](#whose-turn-it-is).
- **Decided** is a note for yourself. Only you set it, and the next message that you send with `enter` takes it away. The gates run with or without it. Nook forgets it when you leave `nook`.
- **The end.** When the agent exits by itself, the same happens as after `f`. Claude Code exits when you type `/exit` to it, so the last row says `type /exit end talk, run gates` while you type. A click on that does the same as `f`. After `f`, the exit code of the agent does not matter. If it exits by itself with another code than 0, the task is Error, unless [nothing happened](#a-conversation-about-a-task-that-has-stopped). The screen stays open and shows the gate that runs and then the result. `s` stops the task without running the gates.
- **The size.** The agent gets the size of its area and draws again when your window changes. If it is also open elsewhere, the last one that was opened or changed sets the size.
- **The mouse.** The agent gets clicks and the wheel if it asks for them. Otherwise the wheel scrolls, and a drag [copies text](#copying-text). Over the changes the wheel always scrolls them, also while you type, and a click on them stops typing.
- **Colors.** What the agent draws keeps its own colors. With `NO_COLOR`, only bold, underlined, and reversed text is left.

### The changes

What the agent has changed since the conversation started is at the right of its screen. Below 100 columns it has no room there, and `ctrl+g` and then `d` shows it in place of the screen.

- **What counts.** Every file that is not as it was when the conversation started, whether the agent committed it or not, and new files too. What an earlier run of the task changed does not count. If the agent merges the base branch for a pull request, what others changed there does not count either, and the files are then compared with the merged commit.
- **When.** Nook looks at the files by itself, at most once a second. If that takes long, for example in a large repository, it waits four times as long before the next time. It looks for the last time while the gates run.
- **Nothing is touched.** Nook changes nothing in the worktree, in the index, or on the branch, so it does not get in the way of the Git commands of the agent.
- **What is not shown.** Files that Git ignores never are. A binary file and one that is larger than 1 MB have only a line that says so. After 500 files or 2 MB of changed lines, one line says how many more files there are.

## Pull requests

When a task passes, or you approve it, Nook pushes its branch and opens a pull request without being asked. When the task passes again with a new commit, Nook pushes that to the same pull request. Nook never merges on its own and never forces a push. [Merging and closing](#merge-or-close-it) are up to you.

- If it fails, the task stays Passed and in Ready. The card says why, such as `no PR: nook/1 was not pushed`, the details have the whole reason, and Nook does not try again on its own. `p` does.
- If the pull request was closed or merged, Nook does not open another one, unless you let the agent [do a closed one again](#fix-what-is-wrong). `p` does.
- A daemon that starts again goes on with a push that was cut short, and opens no second pull request.

To push only with `p` or `nook task pr`, turn this off in `~/.nook/nook.toml` for every project, or in the `nook.toml` of a repository for that one:

```toml
[pull_request]
auto = false
```

If either file turns it off, it is off. Turning it on again pushes only tasks that run after that.

`p` asks GitHub and then shows the repository, the branch, the number of commits, and the text that Nook writes: the gates, who approved the task, and [what you asked for](#what-the-pull-request-says). You can change the title, and open the pull request as a draft. `enter` pushes the branch and opens it. The title and the text are those that Nook uses on its own, and it opens no drafts.

For both:

- It needs a remote `origin` on github.com and the [GitHub CLI](https://cli.github.com) with a login (`gh auth login`). If something is missing, the dialog or the card says what.
- The title is the one of `nook run --title`, or else the first line of the first prompt.
- Only the commit that the gates ran on is pushed. If the branch has moved since, nothing is pushed.
- If the branch already has an open pull request, the commits go to that one, and its title and text stay.
- Commits that are on your base branch but not on GitHub are pushed too, because the branch contains them. The dialog of `p` says how many there are.
- If the push is refused, the dialog says why, and the task stays Passed. If only opening the pull request fails, `enter` tries that again and pushes nothing twice.

### What the pull request says

Your prompt is in a closed block at the end of the text, because it is written for the agent. What Nook or the `prompt` of an agent in `nook.toml` adds to it is left out.

- **If the task had more than one run,** a line such as `runs: 3` says so, and the name of each block says which runs had that prompt. The same prompt is there only once.
- **If you added a text when you retried the task,** what you added last comes first, and the prompt of the first run follows. What you added in the runs between them is left out.
- **The prompt of [a fix](#fix-what-is-wrong) is left out,** also if you changed it, because it can have logs and comments of others in it. The line about the runs says which of them were fixes. What you asked for in the last run before the fix counts as the last prompt.
- **What you type in a conversation** is not in the text.
- **For a task from an issue,** the text begins with `Closes #52.`, so that GitHub closes the issue when the pull request is merged into the default branch. The text of the issue is left out, and what you added to it in the first run follows. If you changed the text of the issue itself, your whole prompt follows. If you asked for something else in the last run, that is in a closed block at the end.
- **GitHub takes at most 65,536 characters.** If the text would be longer, Nook cuts the first prompt, and then the last one if that is not enough. A line that begins with `cut:` says so.

The text is written when the pull request is opened. A later run does not change it.

### After the pull request is open

Nook asks GitHub about once a minute, and right after a push. The details show the checks, the reviews, and the comments. While nothing is wrong, the task stays in Ready, and the card, the details, and `nook status` say whether it can be merged:

| On GitHub | The card says |
|---|---|
| A check runs | `PR #40 ▸ checks run` |
| GitHub has not answered about the last commit yet | `PR #40 ▸ waits for GitHub` |
| Every check passed or was skipped, and it can be merged | `PR #40 ✓ ready to merge` |
| It has no checks, and it can be merged | `PR #40 ✓ ready to merge` |
| Every check passed, and a rule stops the merge | `PR #40 ✓ checks passed, draft`, or `needs an approval`, `behind main`, `blocked by a rule` |
| It has no checks, and a rule stops the merge | `PR #40 draft` |
| Its branch has commits that Nook did not push | `PR #40 has other commits, ✓ checks passed`, or what else GitHub says about them |

- **Right after a push,** GitHub may not have registered the checks of the commit yet. A commit without checks counts as one without any only two minutes after Nook pushed it, and until then the card says `▸ waits for GitHub`.
- **If GitHub still talks about an earlier commit** than the one that Nook pushed last, that does not count, and the card waits.
- **If somebody else pushed to the branch,** for example a merge of `main`, the card says `has other commits`. Your gates did not check them, so Nook does not merge the pull request. Merge it on GitHub, which `O` opens. The checks, the reviews, and a conflict that you see are those of the last commit on GitHub. If one of them is wrong, the task needs you as always. A commit without checks counts as one without any two minutes after GitHub first told Nook about it.
- **`behind main`** is there only if the repository requires a branch to be up to date before a merge.

The task stays Passed whatever GitHub says, but it moves to Needs you if something is wrong, and the card says what:

| The card says | What you can do |
|---|---|
| `PR #40 conflicts with main` | `t`: the agent merges the base branch into the branch of the task and solves the conflict |
| `PR #40 changes requested` | `t`: the agent does what the comments that are not resolved ask for |
| `PR #40 CI failed: test` | `t`: the agent gets the log of the failed check and fixes it. Or run the check again on GitHub |
| `PR #40 was closed without a merge` | `t`: the agent does the task again in another way. `p` opens another pull request if there are new commits, and `D` drops the task |
| `PR #40 was merged, but the task is open` | The task has commits that the pull request lacked. `p` opens another one for them, and `D` drops the task |

- **`t` is [a fix](#fix-what-is-wrong)** that the agent does alone. With `i`, you talk with the agent about the same things.
- **After both,** all gates run again. If the task is Passed, its new commit goes to the same pull request. Nothing is fixed until you ask.
- **It goes back to Ready on its own** when nothing is wrong anymore, for example after a check passed that was run again. Until then it stays where it is, also while that check runs or while GitHub has not decided about a conflict. A request for changes is answered by a push, and counts again with the next review.
- **Every check counts,** also one that GitHub does not require. One that was cancelled or timed out has failed, and one that was skipped has passed. Only people who can write to the repository can request changes.
- **When the pull request is merged,** the task is closed as merged and leaves the board. Its worktree and its local branch are removed, and its logs stay. Changes that were not committed are committed to the branch first. The branch stays if its last commit is not the one that GitHub merged, for example because of such changes, if another worktree has it checked out, or if Git cannot delete it. [The list of closed tasks](#the-closed-tasks) then says why. It does not matter whether your local base branch has the merge, or whether it was a squash or a rebase. A task that ended in an error after its last push stays, because it can hold work that was never checked.
- **If GitHub does not answer,** the card keeps its last mark and says how old it is, such as `PR #40 ✓ ready to merge, as of 5m ago`, and the details show what GitHub said last. No task moves because of it, and Nook asks less often until there is an answer.
- A pull request that was closed and opened again on GitHub is followed again after `p`.

### Look at a pull request or an issue

A number that is underlined, such as `PR #40` or `issue #52`, can be clicked: on a card, in the lists, in the details, and in a dialog. A click opens a dialog with what Nook knows about it, and the screen behind stays as it is. `P` opens the same dialog for the chosen task.

- **For a pull request,** it has the title, the state, the checks, the reviews, and the comments. They are from the last time that Nook asked GitHub, and the dialog says so if GitHub does not answer. It changes when Nook hears something new.
- **For an issue,** it has the title and the text. If a task was started from the issue, this is the text that Nook recorded then, and the dialog says that it can be old. Of an issue that was opened [from a note](#an-issue-from-a-note), Nook knows only the number and the page.

| Key | What it does |
|---|---|
| `enter`, `O` | Opens the page on GitHub in the browser, as a click on its address does. The dialog stays open |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g`, `G`, `home`, `end` | Scrolls a long text, as the wheel does |
| `esc`, `q`, `P` | Closes the dialog, as a click on `✕` or outside does |

A number in a text that you, an agent, or somebody on GitHub wrote is not underlined and cannot be clicked, because Nook does not know what it is about. `O` on the board and in the details goes straight to the browser.

### Merge or close it

`m` merges the pull request of the chosen task, on the board and in the details. The row of the state in the details says whether that is possible now, such as `✓ ready to merge`, or why not, such as `▸ checks run` or `CI failed: test`. At the top right is `m merges it` or `it cannot be merged yet`, or what a fix would do if something is wrong. The details also have a button. If the pull request cannot be merged now, the button is dim and says `Merge, not yet`, or `no merge` in a small window. If [somebody else pushed to it](#after-the-pull-request-is-open), it says `Merge, not here`, and at the top right is `O opens GitHub, to merge it there`. Pressing it, or `m`, says why.

`m` asks GitHub again and then shows what would be merged: the pull request, the branch that it goes into, the commit, its checks, its reviews, and the way of merging. Nothing happens on GitHub before you press `enter`, and `esc` leaves everything as it is. A merge cannot be undone.

- **The way of merging.** The dialog has only those that the repository allows: a merge commit, a squash, or a rebase. It begins with the default that GitHub names, or else with a merge commit. If there are several, `left` and `right` choose another one.
- **Exactly that commit.** GitHub gets the commit that the dialog showed, and refuses if the branch has another one by then. So a push in between is not merged unseen.
- **What stops a merge.** Nook refuses while a check runs or after one failed, if there is a conflict, if a request for changes has no answer yet, for a draft, if a rule of GitHub is not met, and if the branch has commits that Nook did not push. It says which of these it is, and it has no way around them. Because [every check counts](#after-the-pull-request-is-open), Nook also refuses after a failed check that GitHub does not require. You can still merge such a pull request on GitHub.
- **After the merge,** the same happens as after one on GitHub: the task is closed as merged, and [its worktree and its local branch are removed](#after-the-pull-request-is-open). Whether the branch on GitHub is deleted is up to the settings of the repository.

`X` closes the pull request without a merge. You can write a reason, which becomes a comment there, and `enter` closes it. Nook does not ask whether you are sure, because a closed pull request can be opened again on GitHub. The task keeps its worktree and its branch and moves to Needs you. If the comment cannot be written, the pull request stays open, and the dialog says why.

`nook task merge <id> --pr <number>` and `nook task close-pr <id> --reason <text>` do the same without a terminal. Without `--pr`, or with the number of another pull request, nothing is merged. `--method` chooses the way of merging: `merge`, `squash`, or `rebase`.

## Gates

A gate is a command that judges a change, such as the tests of your project. You give it a name and write it into `nook.toml` as a `[[gate]]`. It passes if it exits with code 0. Only that result counts, not what the agent reports.

| `on_fail` | If the gate does not pass |
|---|---|
| `"fail"`, the default | The task is Failed |
| `"review"` | The task is Needs review, and you judge the result. These gates run only after all the others passed |

- A task without any gate is Needs review, because nothing was checked.
- A task can be Needs review although every gate passed, for example because it changed nothing, changed a protected file, or removed a test, or because the agent left [a note](#what-the-agent-tells-you). Each such reason is a signal in the details.
- `~/.nook/nook.toml` has settings for every project. If the `nook.toml` of a project has any `[[gate]]`, only those run.
- `c` runs the gates again on the same commit, and `t` lets the agent [fix what did not pass](#fix-what-is-wrong).

### Gates that did not finish

A gate that reaches its `timeout` is stopped, and what it found by then does not count. The card, the details, and `nook status` say so, such as `mutants did not finish in 45m`, and the question of an approval says it too.

`c` then asks whether the gates that did not finish get more time. The field has one line for each, with its name and twice its last limit, such as `mutants 90m`. Change a limit there with `s`, `m`, or `h`, up to `168h`. `enter` runs only those gates again, on the same commit with these limits, and the other gates keep their results. An empty field runs every gate again instead.

- The limit is for this task only, and `nook.toml` stays as it is. The details show it with the result, such as `with your limit 90m`. A gate that kept its result says `from run 1`.
- The next run gets the files of the stopped run in `NOOK_STOPPED_CHECK_DIR`, next to `NOOK_CHECK_DIR`, if the commit, the command, and the environment are the same. A gate that can goes on from where it stopped. One that ignores it starts from the beginning.
- A gate that timed out and then passes with more time gets no signal for a changed result, as a flaky check would.
- A gate that runs out of time again asks again. `nook task recheck --more-time` does the same as `c`, and `--limit mutants=2h` gives a limit.

### Gates that have not run

From the moment when the gates begin, the box below the board, the details, and `nook status <id>` name all of them in the order in which they run:

```
gates  ✓ fmt  ✓ clippy  ⠹ test 1m 20s  · mutants
```

| In the box | Meaning |
|---|---|
| `· mutants` | It has not run yet |
| `· mutants waits` | It is its turn, but it [waits for another task](#exclusive-gates). The details say for which one |
| `- mutants did not run` | It will not run in this run, because a gate before it failed the task, or because the run was stopped |

- **The names are those of the run.** If you change `nook.toml` while the gates run, only a later run has the new ones.
- **If there is no room in the box,** the gates that passed are left out first, and then those that have not run. `+2 more` says how many are missing.
- A run from before Nook recorded the names shows only the gates that were started.

### Exclusive gates

Heavy gates that run at the same time slow each other down until they run out of time. Give such a gate `exclusive = true`:

```toml
[[gate]]
name = "mutants"
command = "scripts/mutants.sh"
timeout = "45m"
on_fail = "review"
exclusive = true
```

At most one exclusive gate runs at a time, over all projects. The default is `false`.

- **It waits for its turn.** The gates start in the order in which they began to wait. The card, the details, and `nook status` say what a gate waits for, such as `mutants waits for task 19`, or `mutants waits for task 19 of web` if that task is in another project.
- **Its `timeout` counts from its start,** not while it waits.
- **The task stays Verifying and keeps its slot.** `s` stops it, and its gate never starts. If the daemon stops, the task ends in an error, like one whose gate runs. `c` runs its gates again.
- **It does not reserve the machine.** Other programs, the agents, and the gates without `exclusive` go on at the same time.

## Agents

An agent is a program that writes code, such as Claude Code. Each `[[agent]]` in `nook.toml` gives one a name and says how to start it.

- The first one is used unless you choose another one in the dialog for a new task, or when you run a task again.
- `prompt` is a text around what you write, and `{task}` in it stands for that. In `args`, `{prompt}` stands for the whole text. If the agent works alone, it ends with [what Nook says about notes](#what-the-agent-tells-you).
- [Talking with an agent](#talking-with-the-agent) needs `interactive_args`.
- An agent in the `nook.toml` of a project replaces the one with the same name in `~/.nook/nook.toml`.

The `nook.toml` that `nook init` creates explains every setting.

## Help

`?` explains the columns, the marks, the gates, and everything else that has a name on the screen, in nine topics. It opens at the topic that fits the screen, and a click on `? help` in the first row, or on `?` in the top line of a task, does the same.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, `tab`, `shift+tab`, the wheel | Goes to the next or the previous topic |
| `enter`, or a click on the link | Opens the part of this page about the topic in the browser |
| `?`, `q`, `esc` | Closes the help |

A click on `✕` or outside closes it too. The screen behind it is as it was. In a text field, and while you type to the agent, `?` is a character like any other.

## Commands

`:` takes the name of an action and opens the same dialog as its key: `new`, `approve`, `reject`, `stop`, `fix`, `retry`, `recheck`, `pr`, `merge`, `close-pr`, or `drop`. `:talk` does the same as `i`, `:issue` the same as `I`, `:closed` the same as `v`, and `:help` the same as `?`. An action is always about the chosen task.

- Text after `new`, `approve`, `retry`, and `drop` is put into the dialog: `:new Fix the login`.
- `:reject <reason>` rejects the task at once, and `:close-pr <reason>` closes its pull request at once. If another task was chosen while you typed, nothing happens.
- `:q` or `:quit` leaves.

## Keys in a text field

The fields for finding and for a command have one line, and so have the note of an approval or of a dropped task, the reason for closing a pull request, the branch, and the scope. The prompt and the reason of a rejection have several.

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

- A long line is shown on several rows, broken between words. Chinese and Japanese have no spaces and are broken at any wide character. Korean and Hindi words stay whole, and Thai is broken at its spaces. A word that is wider than a row is cut. What is sent has none of these breaks.
- A character is what a person takes for one. A Thai letter with its vowel signs, a letter with its accent, a flag, and a family emoji are each one step.
- Words follow the Unicode rules, which use no dictionary. In Chinese, in Thai, and in the kanji and hiragana of Japanese, a step can be a single character.
- Pasted text never sends, if the terminal marks it as pasted (bracketed paste), as current terminals do. Its line breaks and tabs reach the agent unchanged. Escape sequences and other control characters are removed from it. A field of one line turns line breaks and tabs into spaces.
- A character that changes the direction of text, such as U+202E, stays in the text and is shown by its number.

## Finding

`/` takes these for the same: both cases, full and half width (`ガ` and `ｶﾞ`), and an accent that is part of the letter or a code point of its own.

## Keys outside a text field

`space` lists the keys of the screen that you see. They are also in the tables about [the board](#the-keys-of-the-board), [the projects](#projects), [the details](#the-details-of-a-task), [the closed tasks](#the-closed-tasks), [the actions](#what-you-can-do-with-a-task), and [the conversation](#the-keys).

The keys are English letters. Full-width letters and the full-width space work too, so you do not have to turn off an input method that types them. For a letter of another script, a message asks you to switch.

## Notifications

When a task begins to need you, in any project of the list, Nook sends a notification and a sound through your terminal. A task needs you when it becomes Needs review, Failed, or Error, when its [pull request](#after-the-pull-request-is-open) does, or when the agent of a conversation begins to [wait for you](#whose-turn-it-is). This also works over SSH.

- The notification names the project, the task, and the reason. Nook waits 2 seconds for other tasks. If several need you by then, there is one notification with their number.
- While the terminal has the focus, there is only the sound. A terminal that does not report its focus gets both.
- Nothing is sent when a task starts or passes, when you stopped or rejected it yourself, for an agent that waits while its conversation is on the screen, or for tasks that already waited when you opened `nook` or when it connected to the daemon again.
- **The terminal UI has to be open.** The daemon sends nothing by itself.

Both are on. Turn them off in `~/.nook/nook.toml`, and open `nook` again:

```toml
[notify]
desktop = false # the notification
sound = false   # the bell
```

They belong to you, so the `nook.toml` of a repository cannot have them.

Your terminal decides what arrives. Nook sends the notification as `OSC 9` and the sound as the bell (`BEL`).

| Terminal | Notification | Sound | What to turn on |
|---|---|---|---|
| Ghostty | Yes | Only a mark in the title and the Dock | For a sound, `bell-features = system` in the configuration of Ghostty. macOS has to allow the notifications of Ghostty |
| Orca | Not that of Nook | Orca shows a notification of its own for the bell, without the name of the task | Leave `sound` on |
| tmux | Passed on to the terminal around it | Passed on | `set -g allow-passthrough on` for the notification, and `set -g focus-events on` for the focus |
| herdr | Dropped | Passed on | Leave `sound` on |

[platform-behavior.md](platform-behavior.md#13-notifications-through-the-terminal-143) has what was measured.

## Copying text

Drag over a text with the mouse, and let go: the text is in your clipboard. This works in the text of [the details](#the-details-of-a-task), also in those of a closed task, on the screen of the agent, and in the changes beside it.

- **More than one screen.** Hold the button beyond the upper or the lower edge, or turn the wheel, and the text scrolls. The further away the pointer is, the faster it goes.
- **A word, a line.** Click twice for a word, and three times for a line. Both are copied too. A path is one word.
- **What is copied** is the text alone, without borders and marks, and without a line break where Nook only wrapped a long line. Escape sequences and other control characters are removed. An agent that breaks its lines itself gives them to you with those breaks.
- **What you see stays.** While you hold the button, the text stands still, even if the log grows or the agent prints. `esc` ends the selection and copies nothing.
- **An agent that asks for the mouse** gets the drag, and selects on its own. What it writes to the clipboard within a second after you let go of the button is passed on, once. Everything else that an agent writes there is dropped, also after a key, and it can never read your clipboard.
- **The selection of your terminal** still works. In most terminals, hold `shift` while you drag. It takes everything in its way, also the borders.

Copying is on. Turn it off in `~/.nook/nook.toml`, and open `nook` again:

```toml
[clipboard]
copy = false
```

Then Nook selects nothing and never writes the clipboard, also not for an agent. Like the notifications, this belongs to you, so the `nook.toml` of a repository cannot have it.

Nook asks your terminal to write the clipboard (`OSC 52`), so it also works over SSH. No terminal answers, so the last row says that the text was sent, not that it arrived. If it did not, the clipboard has what it had before.

| Terminal | What to turn on | The longest text |
|---|---|---|
| Ghostty | Nothing. `clipboard-write` is `allow` unless you changed it | 64 MiB, according to its configuration |
| Orca | Not measured yet. It has a setting that lets programs write the clipboard | |
| tmux | `set -g allow-passthrough on` | Less than 1 MB |
| herdr | Nothing | Less than 200 KB |

[platform-behavior.md](platform-behavior.md#15-writing-the-clipboard-through-the-terminal-168) has what was measured.

## What depends on the terminal

- **Colors.** Nook asks the terminal for its background and takes colors for a dark or a light one. A terminal that does not answer gets those for a dark one. With `COLORTERM` set to `truecolor` or `24bit`, it uses the exact colors, and otherwise the nearest ones of a terminal with 256 colors. It paints the background too, so a transparent terminal does not show through. With `NO_COLOR` set, or with `TERM=dumb`, no color is used. Nothing is said by color alone.
- **`shift+enter`.** A terminal without the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) sends the same for `shift+enter` as for `enter`, so it sends the text. The field names the key that begins a line in your terminal: `shift+enter` with the protocol, and `ctrl+j` without it. `alt+enter` needs a terminal that sends `alt` (on macOS, often a setting for the option key).
- **`ctrl+backspace`.** Without that protocol, many terminals send the same for it as for `backspace` or `ctrl+h`, and it deletes one character. `ctrl+w` works everywhere.
- **Shortcuts on other layouts.** With that protocol, a terminal can report `ctrl+c` on a Russian layout, for example, as `ctrl` with the Cyrillic letter. Switch to English letters for shortcuts. `esc` closes a field on every layout.
- **Input methods.** The terminal shows the text that an input method converts, at the cursor, and gives Nook only the result.
- **Right-to-left text.** The order in which Arabic and Hebrew appear is up to the terminal. Nook stores the text in the order in which it was typed, and the arrow keys follow that order.
- **Width.** Terminals disagree about how wide some characters are: emoji of several parts, some Devanagari letters, and characters that Unicode calls ambiguous, such as `…` and the lines of the borders. If yours has a setting for ambiguous characters, choose narrow. Otherwise a row can look shifted.
