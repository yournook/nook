# The usage of Claude Code

If an agent of one of your projects runs Claude Code, the last row of the board says at the right how much of your plan is used, and how long it is until each limit starts again:

```text
claude  5% 3h41m   49% 1d8h
```

The first limit is that of 5 hours, and the second that of a week.

From 80% on, or if Claude Code says so, a limit has `!` in front and stands out. Below 100 columns, only the limit that Claude Code marks is there. The usage stays in its place whichever task is chosen. If there is not enough room for all buttons, the last ones are left out, and `space` lists them all. While you type after `/` or `:`, the field has the whole row.

`claude  -` says that Nook asks Claude Code but has no numbers: there was no answer yet, the first try failed, the last numbers are too old, or every limit has started again since.

If a later try fails, for example because the computer is busy, the last numbers stay until they are 30 minutes old. They look the same on the board. After that they could be far from the truth, and the hyphen takes their place.

## When a limit is reached

If the limit of 5 hours or that of a week is reached, no agent that uses your plan can work until it ends. The last row then says so in place of the numbers, with the time at which the limit ends:

```text
claude  ! limit reached, no agent can work until 16:40
```

In a window with less room it is `claude  ! limit until 16:40`, or `claude  ! limit 1d8h` with the time that is left.

The row says it as soon as an agent has stopped there, on the board of every project. It also says it if Claude Code reports 100% and no credits pay for more. It stops when the limit ends, or when Claude Code reports later that less than 80% is used or that credits pay.

The task whose agent stopped is an Error with the reason `usage limit`. Nothing is lost: the changes are still in the worktree. To go on:

1. Wait until the time in the last row. A run before that stops again.
2. Choose the task and press `t`. The dialog says whether the limit has ended.
3. Press `enter`. The field has a text that tells the agent to go on from the changes in the worktree. You can change it. Without a text, the agent gets only the first prompt again.

With commands, it is `nook task retry <task-id> --prompt "..."`. Nook does not start the task again by itself.

Nook says `usage limit` only if Claude Code itself recorded that the agent stopped there. That needs [`kind = "claude-code"`](agents.md#the-kind-of-an-agent) for the agent. Without it, for another agent, and if Nook is not sure, the reason is what it is for any failure, such as `the agent exited with code 1`. A limit of only one model is the reason of the task too, but the last row does not say it, because agents with another model can work. In a conversation, Claude Code tells you about the limit itself.

## All limits

`u`, or a click on the usage or the hyphen, opens a dialog with every limit that Claude Code reports, the time at which each one starts again, whether credits pay for more, and how old the numbers are. If the last try failed, the dialog says when and why.

| Key | What it does |
|---|---|
| `r` | Asks Claude Code again |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

Nook asks Claude Code itself, with `claude -p /usage`, when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. It calls no model, costs nothing, and takes no slot. It runs in the data directory of Nook, outside your repositories, without your hooks, plugins, and MCP servers, and leaves no session behind. Nook does not read your login. It uses the command and the `[env]` of the first agent with [`kind = "claude-code"`](agents.md#the-kind-of-an-agent), whatever the agent is called. Until the first release, an agent without a `kind` counts too if its command is `claude` or an absolute path that ends in `/claude`. The numbers need a login with a plan: with an API key there are none.
