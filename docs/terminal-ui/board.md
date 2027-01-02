# The board

The board has four groups of tasks.

| Group | Its tasks | Order |
|---|---|---|
| Queued | Wait for a free slot (`max_parallel`), for [another limit](../task-model.md#what-else-holds-a-task-back), or [for other tasks](#a-task-that-waits-for-others). Also tasks that failed and that [nook retries by itself](../resume.md#automatic-retries), and tasks that stopped at a usage limit and that [nook resumes](usage.md#a-task-that-waits-for-its-limit) once it is over | [The one that starts next first](#the-order-in-which-tasks-start) |
| Working | The setup, the agent, or the gates run | The newest first |
| Needs you | Nothing moves until you decide or answer: Needs review, Failed or Error if nook doesn't start it again by itself, Passed with a [pull request](pull-requests.md) that needs you or with [new changes in a task that it needs](../task-model.md#when-an-earlier-task-changes), a conversation in which the agent [waits for you](#whose-turn-it-is), or a task [behind one that you gave up, behind some that conflict, or behind an issue that is not planned](#a-task-that-waits-for-others) | Needs review, the conversations, the pull requests, and the tasks behind others, then Failed, then Error, each with the newest first |
| Ready | Passed, and nothing is wrong with its pull request | The newest first |

If your terminal has at least 100 columns, the groups are shown as columns. From 118 columns on, the list of projects is beside them. In a narrower terminal, the groups are one list, with the tasks that need you at the top. Tasks that were merged, cleaned, or dropped aren't on the board. `v` [lists them](closed-tasks.md).

If the project is [stopped](projects.md#stopping), the second row says so after `■`, with the reason and the keys that start it again. Otherwise, if nook reads [the issues with a label](issues.md#tasks-from-a-label), the row says how many of them [wait for you](issues.md#the-issues-that-wait-for-you), and, if nook couldn't read them, why. If there is nothing to say, the row isn't there.

If the base branch in your clone is behind GitHub, the first row says so, such as `main is 3 commits behind GitHub, as of 2m ago`. `B` or a click [updates it](../task-model.md#updating-the-base-branch-here). On the board of a group, the line is about the first project that `B` can update. If there is none, it is about the first one whose base branch has diverged from GitHub.

### A task that waits for others

A task that you start with `nook run --after 12 --after 13` waits until the tasks 12 and 13 have passed or are merged. A task from a label also waits for [the issues that block its issue](issues.md#issues-that-block-each-other).

Its card says what it waits for, such as `After task 12`. If the other task can't continue by itself, the card says that first: `Task 12 failed · after task 13`. `task 12` is always a task of nook, and `#12` is an issue or a pull request. The details say the same with the state of each task, such as `Waits for task 12 (failed), task 13 (running)`.

If other tasks wait for a task, its card says how many: `2 wait for this`. In the list, that is `2 wait` after the reason. Only the tasks that wait for it directly are counted.

When you choose a task, the tasks directly before and after it say `Before` or `After` in place of their age. The chosen task needs the one marked `Before`, and the one marked `After` needs the chosen task. [The details](details.md#what-a-task-depends-on) list them, and let you go from one to the next.

- **Needs review is not enough.** The task starts after you approve the other one.
- **If the other task fails,** this one stays where it is, and every task that doesn't need the failed one continues. Once the other task runs again and passes, this one starts by itself.
- **If you drop or clean the other task,** this one would wait forever, and so would the tasks behind it. They all move to Needs you, with the mark `?`, and nook does nothing about them by itself. For each of them, [`C`](actions.md#when-a-task-starts) removes the dependency or drops the task too. `nook task change 14 --not-after 12` and `nook task drop 14` do the same. You can also retry a dropped task: the others go back to the group Queued at once, and start after it passes.
- **If the changes of the other tasks conflict,** this one can't start, because [it starts with their changes](../task-model.md#where-a-task-starts). It moves to Needs you, and its card names the tasks and the files. Correct one of the tasks, for example in [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped). If that resolves the conflict, this one starts by itself.
- **If an issue that blocks this one was closed as not planned** and has no task, nobody will do it. The task moves to Needs you, and its card says `#5 is not planned`. [Remove the blocker on GitHub, reopen it, or drop the task](issues.md#issues-that-block-each-other).

### The order in which tasks start

The tasks in Queued are in the order in which they will start, if each one passes. Tasks whose start nobody can predict come last, such as one behind a task that failed.

A card says `urgent` or `low` if [the priority](../task-model.md#which-task-is-next) of its task is not the usual one. `urgent for task 5` means that the task is urgent only because task 5 waits for it. `nook status` shows the same order, and why the next task doesn't start yet.

If the tasks wait for [space on the disk or for memory](../task-model.md#space-and-memory), each card in Queued says so, as things stand at the moment. Where there is little room, the card says `3.1 GB free on ~/.nook`, and the details have the whole reason. Once there is room, a task that still waits says `Waiting for its turn`.

## The marks on a card

A card shows the mark and the number of the task, how long it has been in its state, the first line of its prompt, what it is doing or why it stopped, and how far it has got. If a task needs review for several reasons, the card has the first one and the number of the others: `The gate "mutants" exited with code 2 +3`. The details have all of them.

For a task [from an issue](issues.md), the issue follows the number of the task: `4 ─ Issue #176`. A narrow card and the list show only `4 ─ #176`. A pull request is always written `PR #191`, so `#176` alone is the issue. A very narrow card drops the age before it drops the issue.

If nook made the task because of [the label of the issue](issues.md#tasks-from-a-label), the word is `Sync`, as in `4 ─ Sync #176`. The list shows it too. If the issue has changed since the task started, the card says what is different: `Issue: closed`, `not planned`, `gone`, `new text`, `other blockers`, or `no label`. The details say more about it.

If somebody added commits to the branch of a stopped task, its card says so before the reason: `2 commits by you · the check "test" was interrupted by the user`. The reason is about the older commit, so a narrow card cuts off the reason. `c` [runs the gates on the new commits](by-hand.md).

If a task ran more than once, the number of its last run follows, such as `run 2`: `4 ─ Issue #176 ─ run 2`. Each retry, each fix, each recheck, and each [conversation about a task that has stopped](talking.md#a-conversation-about-a-task-that-has-stopped) is a run. A conversation in which nothing happened counts too, and so does a run that is still queued. It is the number that `nook status <task-id>` shows as `runs`. A narrow card drops it before the age and the number of the issue, and the list doesn't show it. The details do.

If there is room left in that line, it ends with [the tokens that the task used](tokens.md), such as `1.3M tokens` or only `1.3M`. Everything else in the line comes before them.

If nook found [a conflict with the base branch](../task-model.md#a-conflict-with-the-base-branch) before the gates, the agent solves it. Meanwhile, the card says `The agent solves the conflict with main`. That is a run of its own too.

| Mark | Of a task | Of a step in `✓Agent ✓Gates ?You ·PR` |
|---|---|---|
| `·` | Queued, waiting for other tasks, or its gate [waits for another task](gates.md#exclusive-gates) | Not yet |
| `⠹`, which turns | Working | Runs now |
| `?` | Needs review, a pull request that needs you, Passed with new changes in a task that it needs, an agent that waits for you, or a task behind one that you gave up, behind some that conflict, or behind an issue that is not planned | Waits for you |
| `✓` | Passed, or merged | Done |
| `✗` | Failed | Didn't pass (even if you approved it later), or you rejected it |
| `!` | Error | Stopped with an error |
| `-` | | Not needed: nobody had to decide, or there is no gate |

`PR` is `✓` once the [pull request](pull-requests.md) can be merged. You can see what happens to it on GitHub [on the card and in the details](pull-requests.md#after-the-pull-request-is-open).

| The pull request | Step |
|---|---|
| There is none yet, or it lacks the last commit | `·PR`, dim |
| It is from an earlier run, and the task works again | `·PR`, dim |
| Checks run, or GitHub has not decided yet | `▸PR`, blue |
| It needs you: a check failed, a conflict, changes requested, closed without a merge | `?PR`, yellow, in Needs you |
| A rule of GitHub stops the merge: a draft, a required approval | `·PR`, yellow, and the card says why |
| [Somebody else pushed to it](pull-requests.md#after-the-pull-request-is-open), so nook does not merge it | `·PR`, yellow, and the card says why |
| It can be merged | `✓PR`, green |
| It can be merged, and [nook leaves that to you](pull-requests.md#let-nook-merge) although it merges by itself | `✓PR`, in Needs you |
| It was merged | `✓PR`, green |

If a card is wide enough, the step includes the number of the pull request, such as `✓PR #213`, and the reason leaves the number out:

```
╭─ ✓ 8 ─ Issue #199 ─────── 3m ─╮
│ Show the issue of a task on … │
│ ✓ Ready to merge              │
╰ ✓Agent ✓Gates ✓You ✓PR #213 ──╯
```

A narrower card has `✓PR`, and its reason begins with the number: `PR #213 ✓ ready to merge`.

The priority of a task and the number of tasks that wait for it are at the end of the same line. If there isn't room for both, they replace the steps:

```
╭─ · 3 ─────────────────── 40s ─╮
│ Move the settings             │
│ After task 2                  │
╰ urgent · 1 waits for this ────╯
```

## Quiet, or waiting for you

Once the agent or the gate has given no sign for a minute, a card in Working says how long it has been quiet. The details and `nook status` say it too:

```
│ The agent works               │
│ The agent works · quiet 4m    │   no sign for a while
│ Waits for you                 │   a conversation where it is your turn, with ? as its mark
```

- **What counts as a sign.** Everything that the agent or the gate prints, and each operation that the agent reports to nook, both when it starts and when it ends. An operation that nook refuses counts too. Only an agent with a kind [reports its operations to nook](agents.md#what-an-agent-did). In a conversation, only what the agent draws on its screen counts.
- **Quiet is not stuck.** A long build gives no sign either, even if it is an operation that nook knows to be running. The words go away at the next sign.
- **An agent that has given no sign yet** is not called quiet. `claude --print` prints only at its end, so without an operation its silence means nothing, and the card says `The agent works`. The same applies to a gate without any output. nook says nothing of this kind about the setup.
- **None of this is recorded.** The daemon knows it only while the step runs.

### Whose turn it is

If the agent of a conversation waits for you, the task moves to Needs you with the mark `?`, and you get [a notification](notifications.md). Only its place on the board changes. Its state is still Running. A conversation [takes no slot](talking.md#a-conversation-about-a-task-that-has-stopped), so the first row, `4 of 4 running`, never counts it among those that run. All of this also applies if you marked the conversation as decided.

- **When it counts as waiting.** The agent has been quiet for 10 seconds. It is back in Working as soon as you send something with `enter`, or once its screen has moved on its own for 2 seconds. This is slower than [the line in the conversation](talking.md#the-keys), so that a card doesn't jump back and forth.
- **A question or a permission** counts too. No agent tells nook that it is asking, but a dialog that waits for an answer stands still. nook doesn't read which of the two it is.
- **Which agents it works for.** It works for agents that move their screen while they work, for example with a mark that turns or a clock. nook trusts the silence of an agent only after its screen has moved for 2 seconds since the conversation began, or if it hasn't been given anything to do yet. If an agent works without any sign, the card never says that it waits, only `Talking with you · quiet 4m`.
- **It is a guess.** If an agent stops moving its screen for 10 seconds in the middle of its work, it looks as if it were waiting.

## The mark that turns

The mark of whatever nook is running goes through `⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏` once a second. That applies to a working task, its step, its gate, and an agent that works in a conversation. All of these marks turn at the same time.

- **It isn't a sign of progress.** The mark also turns while an agent or a gate hangs. [How long it has been quiet](#quiet-or-waiting-for-you) tells you more. In the details, the gate that runs also shows how long it has been running, such as `⠹ test 1m 20s`. On a file system that doesn't record when a file was created, the time is missing.
- **What doesn't turn.** `▸` stands for a running check of a pull request, because GitHub runs it, and for the number of working tasks in the list of projects.
- **It costs little.** The screen is drawn 10 times a second only while such a mark is on it, and otherwise once. The terminal gets only the cells that changed.
- It also turns with `NO_COLOR` and over SSH.

You can turn the motion off in [`~/.nook/ui.toml`](settings.md). The change applies at once:

```toml
[screen]
motion = false
```

The mark is then `▸`. This is a personal setting, so the `nook.toml` of a repository can't have it.

## The keys of the board

| Key | What it does |
|---|---|
| `h`, `j`, `k`, `l`, the arrows | Moves between the tasks. In the list, only up and down. `h` from the first column, or from the list, goes to [the projects](projects.md) |
| `gg`, `G`, `home`, `end` | Goes to the first or the last task of the column, or of the list |
| `ctrl+d`, `ctrl+u` | Moves down or up by three tasks |
| `tab`, `shift+tab` | Goes to the next or the previous task that needs you. If there is none on this board, it goes to the next project that has one |
| `0` to `9` | Chooses the task of the project with that number at once. A second digit within 2 seconds is added to the first: `1` `8` is task 18 |
| `ctrl+p` | Goes to [the list of projects](projects.md). There, a digit chooses a project |
| `ctrl+1` to `ctrl+9` | Goes to the project or [group](groups.md) with that number, [if your terminal reports these keys](../terminal-ui.md#what-depends-on-the-terminal). For project `12`, press `ctrl+1` and then `ctrl+2` within 2 seconds. `ctrl+p` and then the number works in every terminal |
| `ctrl+j`, `ctrl+k`, `ctrl+down`, `ctrl+up` | Goes to the next or the previous project or [group](groups.md). On macOS, [only the first two work](groups.md#in-the-list) unless you change a setting |
| `b` | Hides the list of projects, or shows it again |
| `enter` | Opens the details of the chosen task |
| `/`, `ctrl+f` | Finds a task by its number, its issue, its prompt, its reason, or its branch |
| `n` | Starts a new task |
| `i` `t` | [Talks with the agent](talking.md) of the chosen task: continues the conversation, or starts one about a task that has stopped |
| `i` `p` | Talks with [the lead](lead.md) of the project. After `i`, the last row shows who each key talks to |
| `i` `g` | Talks with the lead of the group |
| `!` `t` | [Opens a terminal](terminal.md) in the worktree of the chosen task |
| `!` `p` | Opens a terminal in the clone of the project |
| `n`, `N` after `/` | Goes to the next or the previous task that was found. `esc` ends the search, and then `n` starts a new task again |
| `a`, `r`, `s`, `C`, `E`, `f`, `t`, `T`, `U`, `c`, `p`, `m`, `X`, `D` | [Does something with the chosen task](actions.md) |
| `o` | Shows [what was asked](details.md#what-was-asked) in the details of the chosen task |
| `O` | Opens the pull request of the chosen task on GitHub, or its issue if there is no pull request |
| `A` | Lists [the issues that wait for you](issues.md#the-issues-that-wait-for-you), if nook reads the issues |
| `S` | Reads the issues now, as `nook issue sync` does |
| `u` | Shows [how much of your plan is used](usage.md) |
| `v` | Lists [the closed tasks](closed-tasks.md) |
| `,` | Opens [the settings and the keys](settings.md#change-them-on-a-screen), in which you change them |
| `space` | Lists what you can do here, with the keys |
| `?` | Opens [the help](../terminal-ui.md#help) |
| `:` | Takes [a command](../terminal-ui.md#commands) |

Click a task to choose it, and click the chosen task to open its details. The wheel moves through the column under the pointer. The buttons in the last row, including those of the details, do the same as their keys when you click them. You can [hide the keys in that row](settings.md#without-the-row-of-keys).

## Messages

The row above the last one tells you the result of your last action. If you hide the keys in the last row, the result is shown there instead.

- **A message that only confirms something**, such as `The project is now called api.`, is at the right. It goes away after 4 seconds, or at the next key. The 4 seconds begin when the message is on the screen. If a message comes while a dialog or a field is open, it waits until you close that.
- **Everything else** is at the left, and stays until the next key: what went wrong, what you can do next, such as `Rejected task 4. t resumes it, T retries it.`, the commit that has the changes of a dropped task, and the question whether to leave.
