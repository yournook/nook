# The usage of your agents

If an agent of one of your projects runs Claude Code or Codex, the last row of the board says at the right how much of your plan is used, and how long it is until each limit starts again:

```text
claude  5% 3h41m   49% 1d8h
```

The first limit is that of 5 hours, and the second that of a week.

From 80% on, or if the agent says so, a limit has `!` in front and stands out. Below 100 columns, only one limit is there: the one that Claude Code marks, or the one of which you have used the most of Codex. The usage stays in its place whichever task is chosen. If there is not enough room for all buttons, the last ones are left out, and `space` lists them all. While you type after `/` or `:`, the field has the whole row.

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

The task whose agent stopped is an Error with the reason `usage limit`. Nothing is lost: the changes are still in the worktree. To go on:

1. Wait until the time in the last row. A run before that stops again.
2. Choose the task and press `t`. The dialog says whether the limit has ended.
3. Press `enter`. The agent goes on in the same conversation. If that is not possible, the dialog says why and [starts a new one](resume.md#when-the-task-cannot-be-resumed). Its field then has a text that tells the agent to go on from the changes in the worktree, which you can change.

A limit is that of one account. If you have [another account](accounts.md), press `u` and choose it, and new agents can work at once. The task that stopped waits for its own account: `t` says so, and `T` starts a new conversation with the chosen one.

With commands, `nook task resume <task-id>` lets Claude Code or Codex go on [in the same conversation](../resume.md), and `nook task retry <task-id> --prompt "..."` starts a new one. Nook does not start the task again by itself.

Nook says `usage limit` only if the agent itself recorded that it stopped there. That needs [a `kind`](agents.md#the-kind-of-an-agent) for the agent, and for Codex that [you trust the hooks of Nook](agents.md#codex) or have [`--json` in `args`](agents.md#resume-codex). Without that, and if Nook is not sure, the reason is what it is for any failure, such as `the agent exited with code 1`. A limit of only one model is the reason of the task too, but the last row does not say it, because agents with another model can work. In a conversation, the agent tells you about the limit itself.

## All limits

`u`, or a click on the usage or the hyphen, opens a dialog with the accounts of each agent. The row of an account has its limits in short. Below the one that new agents use is every limit that the agent reports, the time at which each one starts again, whether credits pay for more, and how old the numbers are. If the last try failed, the dialog says when and why. If the window is too low for all of it, the limits of the agent whose row has the keys are there first.

| Key | What it does |
|---|---|
| `r` | Asks again |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

[Several accounts](accounts.md) has the other keys, which add, choose, rename, and remove an account.

## How Nook asks

Nook asks the agent itself when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. Claude Code and Codex are asked at the same time, and neither waits for the other.

Every question starts the agent for a moment. So [an account](accounts.md) that new agents do not use is asked only when you press `r`, and when you open the dialog and its numbers are more than 5 minutes old. An account is asked in a project in which nothing else decides about the login, if there is one.

It runs in the data directory of Nook, outside your repositories, and takes no slot. Nook does not read your login. It uses the command and the `[env]` of the first agent of [each kind](agents.md#the-kind-of-an-agent), whatever the agent is called.

- **Claude Code** is asked with `claude -p /usage`. That calls no model, costs nothing, and leaves no session behind. It runs without your hooks, plugins, and MCP servers. Until the first release, an agent without a `kind` counts too if its command is `claude` or an absolute path that ends in `/claude`. The numbers need a login with a plan: with an API key there are none.
- **Codex** is asked with `codex app-server`, only for an agent with `kind = "codex"`. The question names no conversation, so it changes none. The numbers need a login with ChatGPT.

### What is not known about Codex

Nobody has tried this with a real login of Codex. It follows [what was found out](../agent-behavior.md#27-usage-limits) about codex-cli 0.179.0:

- **Whether the question costs anything.** Nothing says that it does, and nothing says that it does not.
- **Which limits your plan has.** A limit has its name from its length. One that is not exactly 5 hours or 7 days long is in the dialog, for example as `30 days`. The board shows it only if you have used the most of it, and does not say that no agent can work once it is reached.
- **When a limit ends, if Codex does not say it.** Nook then shows the share without a time, and does not say that the limit is reached.
