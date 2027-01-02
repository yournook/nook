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

Each task and each clone has one terminal. If it is open already, you come back to it, with everything that it has on its screen. A task has a worktree from its first start until it is merged, cleaned, or dropped, also if its setup failed.

## The window

Every key and everything you paste goes to the shell, even `esc` and `ctrl+c`. Only `ctrl+g` belongs to nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `!`, `enter`, a click on the terminal | Types into the terminal again |
| `ctrl+g` | Sends `ctrl+g` to the terminal and types again |
| `f` | Closes the terminal, and ends everything that runs in it, except for [what left it](#what-nook-does-not-notice) |
| `q`, `esc` | Leaves. The shell goes on with what runs in it, even if you close nook |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls |
| `space`, `?` | Lists the keys, or opens the help |

`exit` closes the terminal too.

While one is open, the card of its task says `terminal open`, and the list of projects has a blue `>` beside the project whose clone has one.

## The shell

- **It is your login shell,** with the environment that it has in any other terminal. Nothing of `[env]` in `nook.toml` is in it, and nothing that nook gives an agent.
- **It belongs to the daemon.** That is why it goes on when you leave, and why it runs on [the other machine](another-machine.md) if the project is there.
- **nook keeps what it printed, up to 64 MiB.** After more than that, a window that opens shows only the screen as it is and the last 1000 lines before it.
- **Its screen has at most 1000 rows and 2000 columns.** A larger window shows that much of it.

## What you change there

- **A commit in the worktree is [work by hand](by-hand.md).** The card says so, and `c` runs the gates for it.
- **While the agent works in the same worktree,** the first row of the window says so. `nook terminal` says it in the last row, if the agent works when you open the terminal. What you change then counts as the work of the agent, and is in its commits.
- **After `B`,** if nook can't update the base branch because of something in the clone, the last row says why, and which key opens a terminal there.

## When it is in use

A terminal is in use while one of these is true:

- It is on a screen somewhere.
- A program that you started runs in it, also in the background.
- The shell itself works, such as in a loop. A shell that lets you edit the line, such as `zsh`, `bash`, or `fish`, waits for a command only while it edits one. Of another one, such as `dash`, nook looks whether it did anything in the last moment.

What the profile of your shell starts, such as a helper for the prompt, doesn't count. If it starts another shell, that one counts like the first. nook notes it once the profile is over, so what you type before that waits until then, for at most 3 seconds. `ctrl+c` doesn't wait, unless you typed something else before it. If nook can't find out whether something runs, the terminal is in use.

For [a lead](../lead.md), each open terminal is in use, so nothing that it asks nook for closes one. [Security](../security-model.md#the-terminal-of-a-person) says what still can.

### What nook does not notice

A program that left the session of the shell goes on when the terminal closes, even if its worktree is removed then. Such a program was started with `setsid`, or runs in `tmux` or `screen`, whose server is such a program. So end it yourself before you close the task.

## When nook waits for it

| What happens | In use | Not in use |
|---|---|---|
| The task is merged, cleaned, or dropped | The worktree stays until the terminal is closed or not used anymore. The answer names the program, and no log or history does | The terminal closes, and the worktree is removed |
| A retry or a conversation is to start at a planned time | It waits | It starts, and the terminal stays open |
| A task that passed is to get the newest base branch before it can be merged | It waits | It starts, and the terminal stays open |
| You remove the project | nook says what is in use, and removes nothing | The terminal closes |
| nook updates itself | It waits while a program runs, and says for which. A shell that only waits for you ends | The shell ends |

If the daemon stops, the shell ends with it. The files stay as they are. If the daemon was killed, a program that ignores the end of its terminal, as under `nohup`, goes on until the next daemon starts. That one ends it before it removes a worktree.

## Who can use it

Only a person: an agent or [a lead](../lead.md) can't open a terminal, type into it, read it, or close it. [Security](../security-model.md#the-terminal-of-a-person) says how nook tells them apart.
