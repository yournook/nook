# Talking with the lead

Each project and each [group](groups.md) has a **lead**: an agent that belongs to no task and answers questions about the code. There is nothing to set up or to start: go to it and talk. [The lead of a project or a group](../lead.md) says what it reads, how it makes a task, and which agent it is. This page is about the terminal UI.

## Going to a lead

| Where | Keys | Who you talk to |
|---|---|---|
| [The list of projects](projects.md) | `i` | The lead of the project or the group that is chosen there |
| [The board](board.md) | `i` `p` | The lead of the project. On the board of a group, that is the project of the chosen card |
| The board | `i` `g` | The lead of the group, if the project is in one |
| The board | `i` `t` | [The agent of the chosen task](talking.md) |

After `i` on the board, the last row names who each key talks to. Whoever is not there is left out, for example `t` on a board without a task:

```text
 talk to  t task 18   p lead of app   g lead of shop   esc cancel
```

`esc`, a click beside the names, and every other key but `i` take the question back. [Each of the three can have another key](keys.md#who-to-talk-to), also one that does not come after `i`.

**To open a conversation starts the program of the lead,** as `nook lead` does. To look at the list or at the board starts nothing.

If the lead cannot start, the window says why and what helps, for example that the project has no agent that can be the lead. `i` tries again.

## The marks in the list

The mark at the end of the name of a project or a group says what its lead does:

| Mark | What it means |
|---|---|
| `◇` | It waits, and there is nothing new |
| `●` | It has answered or done something by itself since you last looked, or it asks you for a permission or a choice |
| `▸` | It works |

A project without [an agent that can be the lead](../lead.md#which-agent-it-is) has no mark, and neither has a lead of which Nook cannot read what it has recorded. A lead is not counted among the tasks that need you, nor among those that run.

`●` goes away once somebody has opened the conversation after that answer, here or with `nook lead` in another terminal. A mark is about a second old. After a change of the agents in `nook.toml`, it can take two minutes until a mark comes or goes. The same holds if Nook could not read the settings of a project when you started the terminal UI, for example because of a typo in them. While the connection to the daemon is lost, there is none.

## The conversation

```text
┏━ ◆  the lead of the group shop ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ ? ━ ✕ ━┓
┃ reads app, api          changes nothing itself · makes a task when you ask ┃
┃                                                            ◇ waits for you ┃
┃> make it a task                                                            ┃
┃                                                                            ┃
┃● I made it a task. It is for app: the change is there. Tell                ┃
┃  me if it should be another.                                               ┃
┃                                                                            ┃
┃ + task 24 for app · Check the coupon only once, in api · queued            ┃
┃  ctrl+g stop typing   enter send         “make it a task” and it is queued ┃
┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
```

The first row says which projects the lead is given to read. [It can read more than that](../lead.md#what-it-reads). If the lead [may do something without being asked](../lead.md#what-it-may-do-without-being-asked), the row names that at its end, such as `adds tasks from issues · deals with small things`. The rows in the middle are the terminal of its program. Nook writes the last task that the lead made in green below it. It stays there while the conversation goes on, with `+2 before` if there were others.

Every key and everything you paste goes to the lead, also `esc` and `ctrl+c`. Only `ctrl+g` belongs to Nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter`, a click on the terminal | Types to the lead again. Once the program has ended, starts it again |
| `ctrl+g` | Sends `ctrl+g` to the lead and types again |
| `d` | Shows [the notes](#the-notes) in place of the terminal, or goes back |
| `c` | [Clears](#clearing) the conversation |
| `q`, `esc` | Leaves. The lead goes on, and also if you close Nook |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls what is shown |
| `space`, `?` | Lists the keys, or opens the help |

- **The size.** If the conversation is also open elsewhere, the last terminal that was opened or changed sets the size.
- **If the daemon stops,** the window says that there is no way to the lead, and what you type then does not reach it. It comes back by itself if the program still runs. If the program has ended, `i` goes on in the same conversation.
- **What you type before the lead is there does nothing,** and `esc` goes back. The same holds for the rest of what you type if the program ends meanwhile. After a pause of a second, the keys are those of the table above.
- **If the project or the group is removed,** the window closes, and the last row says why. Only what a conversation that is cleared or over has left to say stays open. If a project leaves the group, the conversation of the group is over, and the notes say so.

### The notes

Everything that `nook lead` prints before and after the terminal is in the notes, because the program of the lead can draw over the whole terminal:

- why a new conversation has begun
- hooks that you have not [trusted](../lead.md#a-lead-with-codex)
- [what the lead changed](../lead.md#it-changes-nothing), which Nook took away, and where it is kept
- a program that Nook could not stop
- what the lead did [without being asked](../lead.md#what-it-may-do-without-being-asked), each with its time and its reason: first what is new since somebody looked last, and then the rest
- the commit of each project that it reads, and why it cannot read one
- each task that it made in this conversation
- each [plan](../lead.md#a-plan-of-several-tasks) that it has drafted and that waits for you, with the command that shows it, such as `nook lead plan 1 --conversation 2`; the terminal UI has no window for a plan yet, so use that command in another terminal, for a project in its directory
- the [tasks that it suggests from issues](../lead.md#tasks-from-issues), each with a number: type only the numbers that you want to the lead, such as `1 3`, and `enter`; `nook lead suggestions` in another terminal shows the whole text of each issue and prompt

If there is something that you have to know, the row above the terminal has the most important of it, with `ctrl+g d 2 notes` in front. A note stays until you close the window or go on in another conversation, also if it is not so anymore, because the daemon says some things only once. A plan is different: a few seconds after you agree to it, turn it down, or get a later one, it is not in the notes anymore. Once the conversation is over, the notes stay as they were then.

## Clearing

`c` ends the conversation at once, also if the lead works, and does not ask before. The next one begins without what was said. Nothing is deleted: `v` on the board lists it [with the closed tasks](closed-tasks.md#the-conversations-with-a-lead), and `enter` opens it there. If the project or the group is not in Nook anymore, the notes name the directory that keeps what was on the screen. [`nook lead list`](../lead.md#earlier-conversations) lists all of them.

If somebody clears it in another terminal while it is open here, the window says that it is over, and `i` goes to the next one. What Nook finds only while it clears, such as a last change of the lead, is said where it was cleared.
