# The board

The tasks are in four groups.

| Group | Its tasks | Order |
|---|---|---|
| Queued | Wait for a free slot (`max_parallel`) or [another limit](../task-model.md#what-else-holds-a-task-back), or [for other tasks](#a-task-that-waits-for-others), or failed and [Nook retries them by itself](../resume.md#automatic-retries), or stopped at a usage limit and [Nook resumes them](usage.md#a-task-that-waits-for-its-limit) once it is over | [The one that starts next first](#the-order-in-which-tasks-start) |
| Working | The setup, the agent, or the gates run | The newest first |
| Needs you | Nothing moves until you decide or answer: Needs review, Failed or Error if Nook does not start it again by itself, Passed with a [pull request](pull-requests.md) that needs you or with [new changes in a task that it needs](../task-model.md#when-an-earlier-task-changes), a conversation in which the agent [waits for you](#whose-turn-it-is), or a task [behind one that you gave up, behind some that conflict, or behind an issue that is not planned](#a-task-that-waits-for-others) | Needs review, the conversations, the pull requests, and the tasks behind others, then Failed, then Error, each with the newest first |
| Ready | Passed, and nothing is wrong with its pull request | The newest first |

From 100 columns on, the groups are columns. From 118 columns on, the list of projects is beside them. If there are enough rows, [a box below them](#the-box-below-the-cards) shows why the chosen task needs you and what helps, or else how it is, its gates, how many commits and files it has, and its prompt. In a narrower terminal they are one list, with the tasks that need you at the top. A task that was merged, cleaned, or dropped is not on the board. The first row counts it as closed, and `v` [lists it](closed-tasks.md).

If the project is [stopped](projects.md#stopping), the second row says so after `■`, with the reason and the keys that start it again. If its [automatic retries are stopped](stopped-retries.md), a row says so after `□` in the same way, below the other one if both are true. Otherwise, if Nook reads [the issues with a label](issues.md#tasks-from-a-label), the row says when it did so last, or why it could not, and how many of them [wait for you](issues.md#the-issues-that-wait-for-you).

### The box below the cards

```text
╭─ task 18  Add rate limiting to the login endpoint ───────────────── then  a approve  r reject ─╮
│ look at  ○ protected file changed docs/spec/auth.md:20                                         │
│          ● protected file changed tests/legacy_login.rs   ● high risk Cargo.lock            …  │
│ gates  ✓ format  ✓ lint  ✓ test  ✗ mutation                                3 commits, 6 files  │
│ issue #52  Add rate limiting to the login endpoint  An attacker can try passwords as fast as…  │
╰────────────────────────────────────────────────────────────────────────────────────────────────╯
```

If the chosen task needs you, the box says the same as [its details](details.md#why-a-task-needs-you), in short:

- **`look at` has the reasons.** `●` marks one that you have not looked at in the details, and `○` one that you have. `…` at the end means that there are more. If somebody asked for changes, the reason is what the review says.
- **`then` has what goes on,** the best first, with its keys, which you can click. What you do outside of Nook is a sentence and has no key. [What else you can do](actions.md#what-helps-first) is in the last row and behind `space`.
- **What does not fit** after `then` is left out from the end and never cut. The title gives way first. If there is no room for the first one, `then` is not there. The details have all of it.

A task that needs nobody has neither, and the box says how it is. The box also says that until the daemon has answered what helps. Until then, the last row and `space` leave out the keys that could be refused. In the list, which has no box, they come once you have stayed on a task for a moment. If the daemon cannot say what helps, they are what the state of the task allows.

### A task that waits for others

A task that was started with `nook run --after 12 --after 13` waits until the tasks 12 and 13 have passed or are merged. A task from a label also waits for [the issues that block its issue](issues.md#issues-that-block-each-other).

Its card says what it waits for, such as `after task 12`. If that does not go on by itself, the card says so first: `task 12 failed · after task 13`. `task 12` is always a task of Nook, and `#12` an issue or a pull request. The box below the board and the details say the same with the state of each task, such as `waits for task 12 (failed), task 13 (running)`.

The card of a task that holds others back says how many: `2 wait for this`. In the list, that is `2 wait` after the reason. It counts only the tasks that wait for it directly.

If you choose a task, the tasks directly before and after it say `before` or `after` in place of their age. The chosen task needs the one `before` it, and the one `after` it needs the chosen task. [The details](details.md#what-a-task-depends-on) list them, and lead from one to the next.

- **Needs review is not enough.** The task starts after you approve the other one.
- **If the other task fails,** this one stays where it is, and every task that does not need it goes on. Once the other one runs again and passes, this one starts by itself.
- **If you drop or clean the other task,** this one would wait forever, and so would the tasks behind it. They all move to Needs you, with the mark `?`, and Nook does nothing about them by itself. [`B`](stuck-tasks.md) is for all of them at once, and so is `nook task behind 12`: they do not wait for it anymore, wait for another task instead, or are dropped too. For one alone, [`C`](actions.md#when-a-task-starts) takes the dependency away or drops the task too, and so do `nook task change 14 --not-after 12` and `nook task drop 14`. A dropped task can also be retried: the others go back to the group Queued at once, and start after it passes.
- **If the changes of the other tasks conflict,** this one cannot start, because [it starts with their changes](../task-model.md#where-a-task-starts). It moves to Needs you, and its card names the tasks and the files. Correct one of the tasks, for example in [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped). This one starts by itself if that solved it.
- **If an issue that blocks this one was closed as not planned** and has no task, nobody will do it. The task moves to Needs you, and its card says `#5 is not planned`. [Remove the blocker on GitHub, reopen it, or drop the task](issues.md#issues-that-block-each-other).

### The order in which tasks start

The tasks in Queued are in the order in which they will start, if each one passes. Those of which nobody knows when they start come last, such as one behind a task that failed.

A card says `urgent` or `low` if [the priority](../task-model.md#which-task-is-next) of its task is not the usual one. `urgent for task 5` means that the task has it only because task 5 waits for it. `nook status` shows the same order, and why the next task does not start yet.

If the tasks wait for [space on the disk or for memory](../task-model.md#space-and-memory), each card in Queued says so, as it is at the moment. Where there is little room, that is `3.1 GB free on ~/.nook`, and the details have the whole reason. A task that still waits once there is room says `waiting for its turn`.

## The marks on a card

A card shows the mark and the number of the task, how long it has been in its state, the first line of its prompt, what it is doing or why it stopped, and how far it is.

For a task [from an issue](issues.md), the issue follows the number of the task: `4 ─ issue #176`. A narrow card and the list show only `4 ─ #176`. A pull request is always written `PR #191`, so `#176` alone is the issue. A very narrow card leaves out the age before the issue.

If Nook made the task because of [the label of the issue](issues.md#tasks-from-a-label), the word is `sync`, as in `4 ─ sync #176`. The list shows it too, and so does the box below the board, also if the card has no room for it. If the issue has changed since the task started, the card says what is different: `issue: closed`, `not planned`, `gone`, `new text`, `other blockers`, or `no label`. The details say more about it.

If somebody added commits to the branch of a task that has stopped, its card says so before the reason: `2 commits by you · the check "test" was interrupted by the user`. The reason is about the older commit, so it is what a narrow card cuts off. `c` [runs the gates on them](by-hand.md).

If a task ran more than once, `run 2` follows, or the number of its last run: `4 ─ issue #176 ─ run 2`. Each retry, each fix, each recheck, and each [conversation about a task that has stopped](talking.md#a-conversation-about-a-task-that-has-stopped) is a run, also a conversation in which nothing happened, and a run that is still queued. It is the number that `nook status <task-id>` shows as `runs`. A narrow card leaves it out before the age and the number of the issue, and the list does not show it. The details show it too.

If the changes of a task [conflict with those of another one or with the base branch](conflicts.md), the card says `conflicts with 23` or `conflicts with main`. If the task needs you or has new commits, that comes first, and the conflict is only there if there is room for both. Otherwise the conflict comes first, and what the task is doing is only there if there is room. While the agent [solves a conflict with the base branch](../task-model.md#a-conflict-with-the-base-branch) that Nook found before the gates, the card says `the agent solves the conflict with main`, or `with task 19` for [a task whose pull request merges by itself](../task-model.md#a-task-whose-pull-request-merges-by-itself). That is a run of its own too.

| Mark | Of a task | Of a step in `✓agent ✓gates ?you ·PR` |
|---|---|---|
| `·` | Queued, waiting for other tasks, or its gate [waits for another task](gates.md#exclusive-gates) | Not yet |
| `⠹`, which turns | Working | Runs now |
| `?` | Needs review, a pull request that needs you, Passed with new changes in a task that it needs, an agent that waits for you, or a task behind one that you gave up, behind some that conflict, or behind an issue that is not planned | Waits for you |
| `✓` | Passed, or merged | Done |
| `✗` | Failed | Did not pass, also after you approved it, or you rejected it |
| `!` | Error | Stopped with an error |
| `-` | | Not needed: no one had to decide, or there is no gate |

`PR` is `✓` once the [pull request](pull-requests.md) can be merged now. What happens to it on GitHub is [on the card and in the details](pull-requests.md#after-the-pull-request-is-open).

| The pull request | Step |
|---|---|
| There is none yet, or it lacks the last commit | `·PR`, dim |
| It is from an earlier run, and the task works again | `·PR`, dim |
| Checks run, or GitHub has not decided yet | `▸PR`, blue |
| It needs you: a check failed or was cut off, a conflict, changes requested, closed without a merge | `?PR`, yellow, in Needs you |
| A rule of GitHub stops the merge: a draft, a required approval | `·PR`, yellow, and the card says why |
| [Somebody else pushed to it](pull-requests.md#after-the-pull-request-is-open), so Nook does not merge it | `·PR`, yellow, and the card says why |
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

The priority of a task and how many wait for it are at the end of the same line. If there is no room for both, they are there in place of the steps:

```
╭─ · 3 ─────────────────── 40s ─╮
│ Move the settings             │
│ after task 2                  │
╰ urgent · 1 waits for this ────╯
```

## Quiet, or waiting for you

A card in Working says how long the agent or the gate has given no sign, once that is a minute. The details and `nook status` say it too:

```
│ the agent works               │
│ the agent works · quiet 4m    │   no sign for a while
│ waits for you                 │   a conversation where it is your turn, with ? as its mark
```

- **What counts as a sign.** Everything that the agent or the gate prints, and each operation that the agent tells Nook about, when it starts and when it has ended. An operation that Nook refuses counts too. Only an agent with a kind [tells Nook about its operations](agents.md#what-an-agent-did). In a conversation, only what the agent draws on its screen counts.
- **Quiet is not stuck.** A long build gives no sign either, also if it is an operation that Nook knows to be running. With the next sign, the words go away.
- **An agent that has given no sign yet** is not called quiet. `claude --print` prints only at its end, so without an operation its silence says nothing, and the card says `the agent works`. The same goes for a gate without any output, and nothing is said about the setup.
- **Nothing of this is recorded.** The daemon knows it only while the step runs.

### Whose turn it is

If the agent of a conversation waits for you, the task moves to Needs you with the mark `?`, and you get [a notification](notifications.md). Only its place on the board changes. Its state is still Running. A conversation [takes no slot](talking.md#a-conversation-about-a-task-that-has-stopped), so the first row never counts it among those that run. This is also so if you marked the conversation as decided.

- **When it counts as waiting.** The agent has been quiet for 10 seconds. It is back in Working as soon as you send something with `enter`, or once its screen has moved on its own for 2 seconds. This is slower than [the line in the conversation](talking.md#the-keys), so that a card does not jump back and forth.
- **A question or a permission** counts too. Nook does not read which one it is. No agent tells Nook that it asks, but a dialog that waits for an answer stands still.
- **Which agents it works for.** Those that move their screen while they work, such as with a mark that turns or a clock. Nook believes the silence of an agent only after its screen has moved for 2 seconds since the conversation began, or if it was given nothing to do yet. Of an agent that works without any sign, the card never says that it waits, only `talking with you · quiet 4m`.
- **It is a guess.** An agent that stops moving its screen for 10 seconds in the middle of its work looks as if it waited.

## The mark that turns

The mark of what Nook runs now goes through `⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏` once a second: that of a working task, of its step, of its gate, and of an agent that works in a conversation. All of them turn at the same time.

- **It does not say that something moves on.** The mark also turns while an agent or a gate hangs. [How long it is quiet](#quiet-or-waiting-for-you) can tell. Beside the gate that runs is how long it has been running, such as `⠹ test 1m 20s`, in the details and in the box below the board. On a file system that does not record when a file was created, the time is missing.
- **What does not turn.** `▸` stands for a check of a pull request that runs, because GitHub runs it, and for the number of working tasks in the list of projects.
- **It costs little.** The screen is drawn 10 times a second only while such a mark is on it, and otherwise once. The terminal gets only the cells that changed.
- It also turns with `NO_COLOR` and over SSH.

Turn the motion off in [`~/.nook/ui.toml`](settings.md), which applies at once:

```toml
[screen]
motion = false
```

The mark is then `▸`. The setting belongs to you, so the `nook.toml` of a repository cannot have it.

## The keys of the board

| Key | What it does |
|---|---|
| `h`, `j`, `k`, `l`, the arrows | Moves between the cards. In the list, only up and down. `h` from the first column, or from the list, goes to [the projects](projects.md) |
| `gg`, `G`, `home`, `end` | Goes to the first or the last card of the column, or of the list |
| `ctrl+d`, `ctrl+u` | Moves down or up by three cards |
| `tab`, `shift+tab` | Goes to the next or the previous task that needs you. If none on this board does, it goes on to the next project that has one |
| `0` to `9` | Chooses the task with that number at once. A second digit within 2 seconds goes on: `1` `8` is task 18 |
| `ctrl+p` | Goes to [the list of projects](projects.md). There, a digit chooses a project |
| `ctrl+1` to `ctrl+9` | Goes to the project or [group](groups.md) with that number, [if your terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal). For project `12`, press `ctrl+1` and then `ctrl+2` within 2 seconds. `ctrl+p` and then the number works in every terminal |
| `ctrl+j`, `ctrl+k`, `ctrl+down`, `ctrl+up` | Goes to the next or the previous project or [group](groups.md). On macOS, [only the first two work](groups.md#in-the-list) unless you change a setting |
| `b` | Hides the list of projects, or shows it again |
| `enter` | Opens the details of the chosen task |
| `/` | Finds a task by its number, its prompt, its reason, or its branch |
| `n` | Starts a new task |
| `i` `t` | [Talks with the agent](talking.md) of the chosen task: goes on with the conversation, or starts one about a task that has stopped |
| `i` `p`, `i` `g` | Talks with [the lead](lead.md) of the project, or of its group. After `i`, the last row names who each key talks to |
| `n`, `N` after `/` | Goes to the next or the previous task that was found. `esc` ends the search, and `n` starts a new task again |
| `a`, `r`, `s`, `C`, `E`, `f`, `t`, `T`, `U`, `c`, `p`, `m`, `X`, `D` | [Does something with the chosen task](actions.md) |
| `o` | Shows [what was asked](details.md#what-was-asked) in the details of the chosen task |
| `O` | Opens the pull request of the chosen task on GitHub, or else its issue |
| `P` | Shows [what Nook knows about the pull request](pull-requests.md#look-at-a-pull-request-or-an-issue) of the chosen task, or else about its issue |
| `A` | Lists [the issues that wait for you](issues.md#the-issues-that-wait-for-you), if Nook reads the issues |
| `S` | Reads the issues now, as `nook issue sync` does |
| `u` | Shows [how much of your plan is used](usage.md) |
| `v` | Lists [the closed tasks](closed-tasks.md), as a click on their number in the first row does |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](../terminal-ui.md#help) |
| `:` | Takes [a command](../terminal-ui.md#commands) |

A click chooses a card, and a click on the chosen card opens its details. A click on an underlined number, such as `PR #40`, [shows that pull request or issue](pull-requests.md#look-at-a-pull-request-or-an-issue) and chooses nothing. The wheel moves through the column under the pointer. The buttons in the last row, also those of the details, do the same as their keys when you click them. You can [hide the keys in that row](settings.md#without-the-row-of-keys).

## Messages

The row above the last one says what came of your last action. If you hide the keys in the last row, it is said there.

- **A message that only confirms something**, such as `The project is now called api.`, is at the right, and goes away after 4 seconds, or at the next key. The 4 seconds begin when the message is on the screen. A message that comes while a dialog or a field is open waits until you close it.
- **Everything else** is at the left, and stays until the next key: what went wrong, what you can do next, such as `Rejected task 4. t resumes it, T retries it.`, the commit that has the changes of a dropped task, and the question whether to leave.
