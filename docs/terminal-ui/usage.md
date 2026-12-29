# The usage of your agents

If an agent of one of your projects runs Claude Code or Codex, the last row of the board says at the right how much of your plan is used, and how long it is until each limit starts again:

```text
claude  5% 3h41m   49% 1d8h
```

The first limit is that of 5 hours, and the second that of a week.

From 80% on, or if the agent says so, a limit has `!` in front and stands out. Below 100 columns, only one limit is there: the one that Claude Code marks, or the one of which you have used the most of Codex. The usage stays in its place whichever task is chosen. If there is not enough room for all buttons, the last ones are left out, and `space` lists them all. While you type after `/` or `:`, the field has the whole row. If you [hide the keys in that row](settings.md#without-the-row-of-keys), a message is there in place of the usage too.

`claude  -` says that Nook asks Claude Code but has no numbers: there was no answer yet, the first try failed, the last numbers are too old, or every limit has started again since. Without numbers of Codex, the row says nothing about it, and [the dialog](#all-limits) says why.

If a later try fails, for example because the computer is busy, the last numbers stay until they are 30 minutes old. They look the same on the board. After that they could be far from the truth, and they go.

If you have [several accounts](accounts.md) of an agent, these are the numbers of the one that new agents use, with its name: `claude work  5% 3h41m   49% 1d8h`.

## If you use both

Claude Code is first, and Codex is beside it:

```text
claude  5% 3h41m   49% 1d8h   codex  30% 2h10m   12% 4d3h
```

In a window with less room, the row says less of each. The buttons up to `r reject` keep their place:

1. One limit of each: `claude  49% 1d8h   codex  30% 2h10m`
2. Only the shares: `claude  49%   codex  30%`. This fits into 80 columns.
3. Only one of the two: the one at a limit, or else the one from 80% on, or else Claude Code.

The dialog always has both.

## When a limit is reached

If the limit of 5 hours or that of a week is reached, no agent that uses the plan can work until it ends. The last row then says so in place of the numbers, with the time at which the limit ends:

```text
claude  ! limit reached, no agent can work until 16:40
```

In a window with less room it is `claude  ! limit until 16:40`, or `claude  ! limit 1d8h` with the time that is left. If you use both, it is one of these two, because an agent of the other kind can still work.

The row says it as soon as an agent has stopped there, on the board of every project. It also says it if Claude Code or Codex reports 100% and no credits pay for more. It stops when the limit ends, or when the agent reports later that less than 80% is used or that credits pay.

The task whose agent stopped is an Error with the reason `usage limit`. Nothing is lost: the changes are still in the worktree, and [Nook resumes the task by itself](#a-task-that-waits-for-its-limit) once the limit is over.

A limit is that of one account. If you have [another account](accounts.md), press `u` and choose it, and new agents can work at once. The task that stopped waits for its own account: `t` says so, and `T` starts a new conversation with the chosen one.

Nook says `usage limit` only if the agent itself recorded that it stopped there. That needs [a `kind`](agents.md#the-kind-of-an-agent) for the agent, and for Codex that [you trust the hooks of Nook](agents.md#codex) or have [`--json` in `args`](agents.md#resume-codex). Without that, and if Nook is not sure, the reason is what it is for any failure, such as `the agent exited with code 1`. A limit of only one model is the reason of the task too, but the last row does not say it, because agents with another model can work. In a conversation, the agent tells you about the limit itself.

## A task that waits for its limit

One minute after the limit is over, Nook resumes the task. Until then it is in the group Queued of the board and needs nobody. Its card, its details, and `nook status` say when it goes on:

![The board with a task that stopped at its usage limit, and says when it resumes](../images/terminal-ui/limit-board.svg)

- **This is no automatic retry.** It needs no `[retry]` in a `nook.toml`, and it does not count as one.
- **The agent goes on in its conversation,** and is told that the limit is over. If the conversation cannot go on, the agent starts a new one and gets what you asked for before. If the agent finds that out only after it has started, and a Git setting, a hook, or the default branch changed by then, the task ends in an Error instead. The details and `nook status 1` say why.
- **It waits for a slot** like every other task. If several tasks wait for the same limit, the free slots and [the priorities](../task-model.md#which-task-is-next) decide which one goes on first.
- **If its pull request is closed meanwhile,** [the rules about that](closed-pull-requests.md) come first. A task is not resumed if one of them drops it, nor if Nook had to leave that drop to you. Until GitHub has answered, the task waits.
- **In a stopped project, nothing resumes.** What was due meanwhile goes on after the start, in the usual order.
- **The time is that of the machine that the daemon runs on,** shown in your time zone, also with `nook --host`. If that machine slept, the task goes on after it wakes.

You can do something else at any time:

| To | In the terminal UI | In the command line |
|---|---|---|
| Resume it now, for example because credits pay for more | [`t`](resume.md) | `nook task resume 1` |
| Keep it from resuming by itself | `s` | `nook task no-resume 1` |
| Add to what the agent is told | [`E`](prompt.md#before-nook-resumes-a-task) | `nook task prompt 1 "..."` |

![The dialog that keeps a task from resuming by itself](../images/terminal-ui/limit-no-resume.svg)

After `s`, the task needs you, and `t` still resumes it. If its agent stops at a limit after that, Nook plans the next resume again.

**Nook does not resume the task by itself if:**

- **the end of the limit is not known,** because the agent did not say it.
- **it stopped at the same limit again.** Nook had resumed the task, and its agent stopped at a limit that ends no later than the one before. Another try would only go around in circles. If the new limit ends later, Nook waits for that. If that is over too by the time Nook records it, for example because the machine slept, the task goes on at once.
- **it got no further in 3 starts.** Nook had started the task 3 times in a row, and each time the agent stopped at another limit that ended soon, or did not even start. An automatic retry in between changes nothing about that, but after a run that you start, the count begins anew. A start got further if the next one is due at least an hour after its agent began. So a limit that is hours away, such as one of five hours or of a week, never leads to this, however many of them there are.
- **a protected Git setting changed** while the agent ran. You have to look at that first.
- **you turned that off,** with `s` or `nook task no-resume`, or with `Ctrl-C` in `nook run --wait` just when the agent had stopped at its limit.

The task then needs you, and its card and `nook status` give the reason, such as `no resume by itself: the end of the limit is not known`.

**A resume that fails before the agent starts.** The daemon can be stopped or killed during the setup, the setup can fail, or the disk can be full. The task is then an Error with that reason, and Nook tries again. How long it waits depends on the starts in a row that got no further, of whatever kind: 5 minutes after the first one, an hour after the second, and after the third the task needs you. The card says when, such as `resumes at 14:05`.

Nook does not try again if you stopped the task. If a process of the last run may still run, Nook waits for its end: the card says `no resume yet` and names the process group, and Nook looks again about once a minute. An automatic retry waits in the same way. If the daemon was killed and the next one cannot stop such a process, the task needs you, and its reason says so. If the computer is only too busy to say what runs, the next daemon [looks again by itself](../resume.md#after-the-daemon-stopped-unexpectedly).

**A last run that does not end.** A run can hang after the task has ended, for example on a disk that does not answer. Nook then starts the other tasks that are due. A minute after the end, the card says `no resume yet` and that the last run still works in its worktree. The task goes on as soon as that is over. An automatic retry waits in the same way.

**A full disk when the agent stops.** If Nook cannot record that the agent stopped at its limit, the task stays Running until there is room again. Nook then compares the Git settings, and the task waits for its limit as usual.

**An agent that stays open at its limit.** Claude Code can stay open there, for example while a command runs that it started in the background. Nook looks at the record of the conversation every 10 seconds. If two looks in a row find that it ends with the same limit, Nook stops the agent and what it started, as at the end of every agent, and the task waits for its limit like any other. In [a conversation](talking.md) Nook stops nothing: you see the limit there, and decide.

## All limits

`u`, or a click on the usage or the hyphen, opens a dialog with the accounts of each agent. The row of an account has its limits in short. Below the one that new agents use is every limit that the agent reports, the time at which each one starts again, whether credits pay for more, and how old the numbers are. If the last try failed, the dialog says when and why. The accounts of OpenCode have no numbers, because Nook does not know its usage, and the dialog says that too. If the window is too low for all of it, the limits of the agent whose row has the keys are there first.

| Key | What it does |
|---|---|
| `r` | Asks again |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

[Several accounts](accounts.md) has the other keys, which add, choose, rename, and remove an account.

## How Nook asks

Nook asks the agent itself when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It also does so while a lead [may do something without being asked](../lead.md#what-it-may-do-without-being-asked), because that waits near a limit. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. Claude Code and Codex are asked at the same time, and neither waits for the other.

Every question starts the agent for a moment. So [an account](accounts.md) that new agents do not use is asked only when you press `r`, and when you open the dialog and its numbers are more than 5 minutes old. An account is asked in a project in which nothing else decides about the login, if there is one.

It runs in the data directory of Nook, outside your repositories, and takes no slot. Nook does not read your login. It uses the command and the `[env]` of the first agent of [each kind](agents.md#the-kind-of-an-agent), whatever the agent is called.

- **Claude Code** is asked with `claude -p /usage`. That calls no model, costs nothing, and leaves no session behind. It runs without your hooks, plugins, and MCP servers. Until the first release, an agent without a `kind` counts too if its command is `claude` or an absolute path that ends in `/claude`. The numbers need a login with a plan: with an API key there are none.
- **Codex** is asked with `codex app-server`, only for an agent with `kind = "codex"`. The question names no conversation, so it changes none. The numbers need a login with ChatGPT.

### What is not known about Codex

Nobody has tried this with a real login of Codex. It follows [what was found out](../agent-behavior.md#27-usage-limits) about codex-cli 0.179.0:

- **Whether the question costs anything.** Nothing says that it does, and nothing says that it does not.
- **Which limits your plan has.** A limit has its name from its length. One that is not exactly 5 hours or 7 days long is in the dialog, for example as `30 days`. The board shows it only if you have used the most of it, and does not say that no agent can work once it is reached.
- **When a limit ends, if Codex does not say it.** Nook then shows the share without a time, and does not say that the limit is reached.
