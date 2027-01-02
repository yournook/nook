# A terminal of your own

Your shell, where a task or a project has its files. You need no other window to correct a file, to solve a conflict, or to run a command yourself. The terminal UI, the app, and the command line have the same one:

```sh
nook terminal             # in the clone of the project of this directory
nook terminal 18          # in the worktree of task 18
nook terminal 18 --close  # ends it, with everything that runs in it
```

## Opening it

| Where | Keys | Where the shell starts |
|---|---|---|
| [The details of a task](details.md) | `!` | In the worktree of the task |
| [The board](board.md) | `!` `t` | In the worktree of the chosen task |
| The board | `!` `p` | In the clone of the project. On the board of a group, that is the project of the chosen task |
| [The list of projects](projects.md) | `!` | In the clone of the project that is chosen there |

After `!` on the board, the last row shows what each key opens. `esc` cancels. [Each can have another key](keys.md#who-to-talk-to-and-where-to-open-a-terminal).

Each task and each clone has one terminal. If it is open already, you come back to it, with everything that it has on its screen. A task has a worktree from its first start until it is merged, cleaned, or dropped.

## The window

Every key and everything you paste goes to the shell, even `esc` and `ctrl+c`. Only `ctrl+g` belongs to nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `!`, `enter`, a click on the terminal | Types into the terminal again |
| `ctrl+g` | Sends `ctrl+g` to the terminal and types again |
| `f` | Closes the terminal, and ends everything that runs in it |
| `q`, `esc` | Leaves. The shell goes on with what runs in it, even if you close nook |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls |
| `space`, `?` | Lists the keys, or opens the help |

`exit` closes the terminal too.

While one is open, the card of its task says `terminal open`, and the list of projects has a blue `>` beside the project whose clone has one.

## The shell

- **It is your login shell,** with the environment that it has in any other terminal. Nothing of `[env]` in `nook.toml` is in it, and nothing that nook gives an agent.
- **It belongs to the daemon.** That is why it goes on when you leave, and why it runs on [the other machine](another-machine.md) if the project is there.
- **nook keeps the last 64 MiB of its output.** After more than that, a window that opens shows the screen as it is, without what was printed long before.

## What you change there

- **A commit in the worktree is [work by hand](by-hand.md).** The card says so, and `c` runs the gates for it.
- **While the agent works in the same worktree,** the first row of the window says so. What you change then counts as the work of the agent, and is in its commits.
- **After `B`,** if nook can't update the base branch because of something in the clone, the last row says why, and which key opens a terminal there.

## When nook waits for it

A terminal is in use while a program runs in it, also in the background, or while it is on a screen somewhere.

| What happens | In use | Not in use |
|---|---|---|
| The task is merged, cleaned, or dropped | The worktree stays until the terminal is closed or not used anymore. The reason names the program | The terminal closes, and the worktree is removed |
| A retry or a conversation is to start at a planned time | It waits | It starts, and the terminal stays open |
| You remove the project | nook says what is in use, and removes nothing | The terminal closes |
| nook updates itself | It waits while a program runs, and says for which. A shell that only waits for you ends | The shell ends |

If the daemon stops, the shell ends with it. The files stay as they are.

## Who can use it

Only a person: an agent or [a lead](../lead.md) can't open a terminal, type into it, read it, or close it. [Security](../security-model.md#the-terminal-of-a-person) says how nook tells them apart.
