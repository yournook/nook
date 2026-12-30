# Talking with the lead

[The lead](../lead.md) is an agent that you talk with in a project, outside of any task. This page is about the terminal UI.

## Going to the lead

| Where | Keys | Who you talk to |
|---|---|---|
| [The list of projects](projects.md) | `i` | The lead of the project that is chosen there. A group has none |
| [The board](board.md) | `i` `p` | The lead of the project. On the board of a group, that is the project of the chosen card |
| The board | `i` `t` | [The agent of the chosen task](talking.md) |

After `i` on the board, the last row names who each key talks to. Whoever is not there is left out, for example `t` on a board without a task:

```text
 talk to  t task 18   p lead of app   esc cancel
```

`esc`, a click beside the names, and every other key but `i` take the question back. [Both can have another key](keys.md#who-to-talk-to), also one that does not come after `i`.

**To open a conversation starts the program of the lead,** as `nook lead` does, unless it runs. If it cannot start, the last row says why.

## The conversation

The window is the terminal of the program. Every key and everything you paste goes to the lead, also `esc` and `ctrl+c`. Only `ctrl+g` belongs to Nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter`, a click on the terminal | Types to the lead again. Once the program has ended, starts it again |
| `ctrl+g` | Sends `ctrl+g` to the lead and types again |
| `c` | Clears the conversation: ends it at once, also if the lead works, and does not ask before. The next one is new |
| `q`, `esc` | Leaves. The lead goes on, and also if you close Nook |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls |
| `space`, `?` | Lists the keys, or opens the help |

- **The size.** If the conversation is also open elsewhere, the last terminal that was opened or changed sets the size.
- **If the daemon stops,** the window says that there is no way to the lead, and what you type then does not reach it. The lead ends with the daemon, and `i` starts it again.
- **What you type before the lead is there does nothing,** and `esc` goes back. The same holds for the rest of what you type if the program ends meanwhile. After a pause of a second, the keys are those of the table above.
- **If the project is removed,** the window closes, and the last row says why.
`c` ends the conversation at once, also if the lead works, and does not ask before. The next one begins without what was said. Nothing is deleted. If the project or the group is not in Nook anymore, the notes name the directory that keeps what was on the screen. [`nook lead list`](../lead.md#earlier-conversations) lists all of them, and `nook lead log` prints what was on the screen in one.
