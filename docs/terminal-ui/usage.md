# The usage of your agents

If an agent of one of your projects runs Claude Code or Codex, the right side of the board's last row shows how much of your plan is used, and how long it is until each limit starts again:

```text
claude  5% 3h41m   49% 1d8h
```

The first limit is the one for 5 hours, and the second the one for a week.

From 80% on, or if the agent says so, a limit stands out and has `!` in front. Below 100 columns, you see only one limit. For Claude Code that is the one it marks, and for Codex the one of which you have used the most. The usage stays in its place whichever task is chosen. If there isn't enough room for all buttons, the last ones are left out, and `space` lists them all. While you type after `/` or `:`, the field takes the whole row. If you [hide the keys in that row](settings.md#without-the-row-of-keys), a message can also take the place of the usage.

While a task, a conversation, a lead, or the list of closed tasks is open, the usage stays visible in the last row of the board below it, and isn't faded.

`claude  -` means that nook asks Claude Code but has no numbers. Either there was no answer yet, the first try failed, the last numbers are too old, or every limit has started again since. If there are no numbers for Codex, the row doesn't mention it, and [the dialog](#all-limits) says why.

If a later try fails, for example because the computer is busy, the last numbers stay until they are 30 minutes old. They look the same on the board. After that they could be far from the truth, so nook removes them.

If you have [several accounts](accounts.md) of an agent, you see the numbers of the one that new agents use, with its name: `claude work  5% 3h41m   49% 1d8h`.

## If you use both

Claude Code is first, and Codex is beside it:

```text
claude  5% 3h41m   49% 1d8h   codex  30% 2h10m   12% 4d3h
```

In a window with less room, the row shortens both. The buttons up to `r Reject` keep their place:

1. One limit of each: `claude  49% 1d8h   codex  30% 2h10m`
2. Only the percentages: `claude  49%   codex  30%`. This fits into 80 columns.
3. Only one of the two: the one at a limit, or else the one from 80% on, or else Claude Code.

The dialog always shows both.

## When a limit is reached

When the 5-hour or the weekly limit is reached, no agent that uses the plan can work until the limit ends. The last row then says so in place of the numbers, with the time at which the limit ends:

```text
claude  ! limit reached, no agent can work until 16:40
```

In a window with less room, it says `claude  ! limit until 16:40`, or `claude  ! limit 1d8h` with the time that is left. If you use both agents, it is always one of these two, because an agent of the other kind can still work.

The row shows this as soon as an agent has stopped at the limit, on the board of every project. It also shows it if Claude Code or Codex reports 100% and no credits pay for more. It stops when the limit ends, or when the agent later reports that less than 80% is used or that credits pay.

The task whose agent stopped is an Error with the reason `Usage limit`. Nothing is lost: the changes are still in the worktree, and [nook resumes the task by itself](#a-task-that-waits-for-its-limit) once the limit is over.

A limit applies to one account. If you have [another account](accounts.md), press `u` and choose it, and new agents can work at once. The task that stopped waits for its own account. `t` tells you so, and `T` starts a new conversation with the account you chose.

nook says `usage limit` only if the agent itself recorded that it stopped there. For that, the agent needs [a `kind`](agents.md#the-kind-of-an-agent). For Codex, you also have to [trust the hooks of nook](agents.md#codex) or have [`--json` in `args`](agents.md#resume-codex). Without that, or if nook isn't sure, the reason is the same as for any failure, such as `the agent exited with code 1`. A limit of only one model is also given as the reason of the task, but the last row doesn't show it, because agents with another model can work. In a conversation, the agent tells you about the limit itself.

## A task that waits for its limit

One minute after the limit is over, nook resumes the task. Until then, the task is in the group Queued of the board and needs nobody. Its card, its details, and `nook status` say when it will continue:

- **This isn't an automatic retry.** It needs no `[retry]` in a `nook.toml`, and it doesn't count as one.
- **The agent continues its conversation,** and is told that the limit is over. If the conversation can't be continued, the agent starts a new one and gets what you asked for before. There is one exception: if the agent finds that out only after it has started, and a Git setting, a hook, or the default branch has changed by then, the task ends in an Error instead. The details and `nook status 1` say why.
- **It waits for a slot** like every other task. If several tasks wait for the same limit, the free slots and [the priorities](../task-model.md#which-task-is-next) decide which one continues first.
- **If its pull request is closed in the meantime,** the task isn't resumed until [you have decided](pull-requests.md#a-pull-request-that-was-closed).
- **In a stopped project, nothing resumes.** Tasks that were due in the meantime continue after you start the project, in the usual order.
- **The time is that of the machine that the daemon runs on,** shown in your time zone. This also applies with `nook --host`. If that machine slept, the task continues after it wakes.

You can do something else at any time:

| To | In the terminal UI | In the command line |
|---|---|---|
| Resume it now, for example because credits pay for more | [`t`](resume.md) | `nook task resume 1` |
| Keep it from resuming by itself | `s` | `nook task no-resume 1` |
| Add to what the agent is told | [`E`](prompt.md#before-nook-resumes-a-task) | `nook task prompt 1 "..."` |

After `s`, the task needs you, and `t` still resumes it. If its agent then stops at a limit again, nook plans the next resume as usual.

**nook doesn't resume the task by itself if:**

- **the end of the limit isn't known,** because the agent didn't say it.
- **it stopped at the same limit again.** nook had resumed the task, and its agent stopped at a limit that ends no later than the one before. Another try would only go around in circles. If the new limit ends later, nook waits for that. If that is also over by the time nook records it, for example because the machine slept, the task continues at once.
- **it got no further in 3 starts.** nook had started the task 3 times in a row, and each time the agent stopped at another limit that ended soon, or didn't even start. An automatic retry in between doesn't change the count, but a run that you start resets it. A start counts as progress if the next one is due at least an hour after its agent began. So a limit that is hours away, such as one of five hours or of a week, never leads to this, however many of them there are.
- **a protected Git setting changed** while the agent ran. You have to look at that first.
- **you turned that off,** with `s` or `nook task no-resume`, or with `Ctrl-C` in `nook run --wait` just when the agent had stopped at its limit.

The task then needs you, and its card and `nook status` give the reason, such as `No resume by itself: the end of the limit is not known`.

**A resume that fails before the agent starts.** This happens when the daemon is stopped or killed during the setup, when the setup fails, or when the disk is full, for example. The task is then an Error with that reason, and nook tries again. How long it waits depends on how many starts in a row got no further, for whatever reason: 5 minutes after the first one and an hour after the second. After the third, the task needs you. The card says when nook tries again, such as `Resumes at 14:05`.

nook doesn't try again if you stopped the task. If a process of the last run may still be running, nook waits for its end. The card then says `No resume yet` and names the process group, and nook looks again about once a minute. An automatic retry waits in the same way. If the daemon was killed and the next one can't stop such a process, the task needs you, and its reason says so. If the computer is only too busy to say what is running, the next daemon [looks again by itself](../resume.md#after-the-daemon-stopped-unexpectedly).

**A last run that doesn't end.** A run can hang after the task has ended, for example on a disk that doesn't answer. nook then starts the other tasks that are due. A minute after the end, the card says `No resume yet` and that the last run still works in its worktree. The task continues as soon as that run is over. An automatic retry waits in the same way.

**A full disk when the agent stops.** If nook can't record that the agent stopped at its limit, the task stays Running until there is room again. nook then compares the Git settings, and the task waits for its limit as usual.

**An agent that stays open at its limit.** Claude Code can stay open there, for example while a command that it started in the background is running. nook looks at the record of the conversation every 10 seconds. If it finds two times in a row that the record ends with the same limit, nook stops the agent and everything it started, as at the end of every agent, and the task waits for its limit like any other. In [a conversation](talking.md), nook stops nothing: you see the limit there, and decide.

## All limits

Press `u` on the board, or click the usage or the hyphen, to open a dialog with the accounts of each agent. The row of an account shows its limits in short. Below the account that new agents use, you see every limit that the agent reports, the time at which each one starts again, whether credits pay for more, and how old the numbers are. If the last try failed, the dialog says when and why. The accounts of OpenCode have no numbers, because nook doesn't know its usage, and the dialog says that too. If the window is too low for everything, the limits of the agent whose row is selected come first.

| Key | What it does |
|---|---|
| `r` | Asks again |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

[Several accounts](accounts.md) lists the other keys, which add, choose, rename, and remove an account.

## How nook asks

nook asks the agent itself when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. nook asks Claude Code and Codex at the same time, and neither waits for the other.

Every question starts the agent for a moment. That is why [an account](accounts.md) that new agents don't use is asked only when you press `r`, or when you open the dialog and its numbers are more than 5 minutes old. If there is a project in which nothing else decides about the login, nook asks for an account's numbers there.

The question runs in the data directory of nook, outside your repositories, and takes no slot. nook doesn't read your login. It uses the command and the `[env]` of the first agent of [each kind](agents.md#the-kind-of-an-agent), whatever the agent is called.

- **Claude Code** is asked with `claude -p /usage`. That calls no model, costs nothing, and leaves no session behind. It runs without your hooks, plugins, and MCP servers. Until the first release, an agent without a `kind` counts too if its command is `claude` or an absolute path that ends in `/claude`. You get numbers only with a login that has a plan, not with an API key.
- **Codex** is asked with `codex app-server`, only for an agent with `kind = "codex"`. The question names no conversation, so it changes none. You get numbers only with a login with ChatGPT.

### What is not known about Codex

Nobody has tried this with a real login of Codex. It follows [what was found out](../agent-behavior.md#27-usage-limits) about codex-cli 0.179.0. Three things are open:

- **Whether the question costs anything.** Nothing says that it does, and nothing says that it doesn't.
- **Which limits your plan has.** A limit is named after its length. One that isn't exactly 5 hours or 7 days long is in the dialog, for example as `30 days`. The board shows it only if you have used the most of it, and doesn't say that no agent can work once it is reached.
- **When a limit ends, if Codex doesn't say it.** nook then shows the percentage without a time, and doesn't say that the limit is reached.
