# Talking with the lead

[The lead](../lead.md) is an agent that you talk with in a project or a group, outside of any task. This page is about the terminal UI.

## Going to the lead

| Where | Keys | Who you talk to |
|---|---|---|
| [The list of projects](projects.md) | `i` | The lead of the project or the group that is chosen there |
| [The board](board.md) | `i` `p` | The lead of the project. On the board of a group, that is the project of the chosen task |
| The board | `i` `g` | The lead of the group, on its board or on that of one of its projects |
| The board | `i` `t` | [The agent of the chosen task](talking.md) |

After `i` on the board, the last row shows who each key talks to. Whoever isn't available is left out, for example `t` on a board without a task:

```text
 Talk to  t Task 18   p Lead of app   g Lead of shop   esc Cancel
```

`esc`, a click beside the names, and every other key except `i` cancel this. [Each can have another key](keys.md#who-to-talk-to-and-where-to-open-a-terminal), even one that doesn't come after `i`.

**Opening a conversation starts the program of the lead,** as `nook lead` does, unless it is already running. If it can't start, the last row says why.

## The conversation

The window is the terminal of the program. Every key and everything you paste goes to the lead, even `esc` and `ctrl+c`. Only `ctrl+g` belongs to nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter`, a click on the terminal | Types to the lead again. If the program has ended, starts it again |
| `ctrl+g` | Sends `ctrl+g` to the lead and types again |
| `c` | Clears the conversation: ends it at once, even if the lead is working, and doesn't ask first. The next one is new |
| `q`, `esc` | Leaves. The lead keeps running, even if you close nook |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls |
| `space`, `?` | Lists the keys, or opens the help |

- **The size.** If the conversation is also open elsewhere, the terminal that was opened or changed last sets the size.
- **If the daemon stops,** the window says that there is no way to the lead, and what you type then doesn't reach it. The lead ends with the daemon, and `i` starts it again.
- **What you type before the lead is there does nothing,** and `esc` goes back. The same applies to the rest of what you type if the program ends in the meantime. After a pause of a second, the keys are those of the table above.
- **If the project or the group is removed,** the window closes, and the last row says why.
- **If the projects of a group change,** the lead works with those from its start until it starts again. The first row of the window says so.
