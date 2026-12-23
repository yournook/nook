# The usage of Claude Code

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

Nook asks Claude Code itself, with `claude -p /usage`, when the first terminal UI opens, every 5 minutes while one is open, and when you press `r`. It waits up to 2 minutes for the answer. After a failure it asks again sooner: 1 minute later, then 2, then 4, and then every 5 minutes until an answer comes. It calls no model, costs nothing, and takes no slot. It runs in the data directory of Nook, outside your repositories, without your hooks, plugins, and MCP servers, and leaves no session behind. Nook does not read your login. It uses the command and the `[env]` of the first agent with [`kind = "claude-code"`](agents.md#the-kind-of-an-agent), whatever the agent is called. Until the first release, an agent without a `kind` counts too if its command is `claude` or an absolute path that ends in `/claude`. The numbers need a login with a plan: with an API key there are none.
