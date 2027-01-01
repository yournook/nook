# Talking with the agent

In the dialog for a new task, go to `Talk with the agent` with `tab` and press `space`. The agent then doesn't work alone: its own screen opens in the terminal UI, and you type to it as in any terminal. A prompt is optional. This is the same as `nook run --interactive`, and the agent needs `interactive_args` in `nook.toml`. To return to an open conversation, press `i` in the details, or `i` and then `t` on the board. This also works for one that was started by `nook run --interactive`.

## A conversation about a task that has stopped

The same keys also start a new conversation about a task that is Needs review, Failed, Error, or Passed. It opens at once, without a dialog. On this page, `i` stands for `i` `t` if you are on the board. To talk about the code without a task, go to [the lead](lead.md) of the project.

- **The agent** is that of the last run, in the same worktree and on the same branch, so everything that it changed is there. It is a new session, which doesn't remember the one before, and it needs `interactive_args` with `{prompt}` in `nook.toml`.
- **What it is told.** nook gives it what you asked for, why the task stopped, the gates that did not pass and where their output is, the signals, the last note that an agent left for you, and the reason if you rejected the task. nook asks it to read that and to wait for you. [`o`](details.md#what-was-asked) shows all of it.
- **It needs no slot.** It starts even if `max_parallel` tasks are running, and it takes no slot from the others, not even while its gates run. The same applies to a new task that is a conversation. `c` runs the gates again, and that takes a slot.
- **The end** is that of every conversation: nook commits the changes, runs the gates, and compares with the commit that the task started from. An earlier approval doesn't count for the new commit.
- **Nothing happened.** If you sent the agent no message and nothing changed, the task is as it was before, with its state, its reason, its signals, and your decision, and no gate runs. It doesn't matter how the conversation ended: with `f`, with `s`, because the agent exited (even with an error), or because you stopped the daemon.
  - A Passed task that you resumed with `t` doesn't go back. After `f`, its gates run. After `s`, a timeout, or an agent that failed, it is an Error.
  - `enter` alone, and `/exit`, `/quit`, `exit`, or `quit` don't count as a message. Everything else that you send does, including the answer to a question of the agent if you type more than `enter`.
  - A change is a file that isn't as it was, a commit, another branch or tag, or a setting of the repository. If nook can't tell, the gates run. In a repository with submodules they always run.
  - Files that Git ignores and those that nook copied into the worktree, such as `.env`, don't count. Neither does [what the setup made](made-by-setup.md) if nobody changed it. The gates wouldn't commit any of these either.
  - If the agent didn't start at all, for example because its program is gone or `{prompt}` is no longer in `interactive_args`, the reason of the task also says why. What you wrote for it [is kept](../resume.md#when-a-task-cannot-be-resumed) for the next agent.
  - If you resumed the task with `t` and its last conversation can't be continued, the task is Failed instead, and its reason says [what you can do](../resume.md#when-a-task-cannot-be-resumed). If only [a variable](accounts.md#if-the-choice-has-no-effect) is in the way and the conversation is still there, the reason says so, and `t` continues it once the variable is gone.
  - If the daemon was killed or crashed during the conversation, the task is Error, as for every task that runs. The same applies if you stopped the daemon and it had no time left to record how the conversation ended. `c` can't run its gates then, because nobody knows what the agent did. `t` continues the task, or `T` starts over, and the gates run after that.
- **You wrote something, but nothing changed.** A Passed task is Passed again at once, with the decision it had, and no gate runs. There is one exception: if the agent [asked nook nothing](../security-model.md#what-nook-protects), somebody has to look at that, so its gates run, even after `s`. Every other task goes through the gates again.
- [`t` and `T`](resume.md) let the agent work alone again, if the task was started that way.

If the worktree of a task was never ready, for example because the setup failed, there is nothing to talk about. Run the task again with `T`.

## The keys

Every key and everything you paste goes to the agent, even `ctrl+c` and `esc`. Only `ctrl+g` belongs to nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter` | Types to the agent again |
| `ctrl+g` | Sends `ctrl+g` to the agent and types again |
| `a` | Marks the conversation as decided, or takes that back |
| `f` | `End talk, run gates`: ends the conversation. nook commits the changes and runs the gates. If the task passes, nook pushes it and opens [its pull request](pull-requests.md). Later, `i` starts [another conversation](#a-conversation-about-a-task-that-has-stopped) |
| `q`, `esc` | Goes back to the details and ends nothing. The agent keeps running, and `i` returns to it |
| `d` | Shows [the changes](#the-changes) in place of the screen of the agent, or goes back. In a window of 100 columns or more you see both, and `d` chooses the one that the next keys scroll |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls the changes, or what the agent printed before |
| `s`, `n`, `o`, `O`, `space`, `?`, `:` | As in the details |

The line above the screen of the agent says where the conversation stands:

| | What it means |
|---|---|
| `⠹ Working` | The agent got a message or prints something |
| `? Undecided` | The agent has been quiet for 2 seconds, so it is your turn. The number of files that changed since the start of the conversation follows |
| `✓ Decided` | You pressed `a` |

- **Working or waiting** is a guess. An agent doesn't say whether it waits for you, so nook goes by what it prints. An agent that thinks without moving anything on its screen looks as if it were waiting. The board [is more careful](board.md#whose-turn-it-is).
- **Decided** is a note for yourself. Only you set it, and the next message that you send with `enter` removes it. The gates run with or without it. nook forgets it when you leave `nook`.
- **The end.** When the agent exits by itself, the same happens as after `f`. The screen stays open and shows the gate that runs and then the result.
  - Claude Code exits when you type `/exit` to it, so the last row says `type /exit End talk, run gates` while you type. A click on that does the same as `f`.
  - After `f`, the exit code of the agent doesn't matter. If the agent exits by itself with a code other than 0, the task is Error, unless [nothing happened](#a-conversation-about-a-task-that-has-stopped).
  - `s` stops the task without running the gates, unless [nothing happened and they have to run](#a-conversation-about-a-task-that-has-stopped).
- **If the agent ends or the conversation closes while you type,** the rest of what you type does nothing. After a pause of a second, the keys are those of nook again.
- **The size.** The agent gets the size of its area and draws again when your window changes. If the conversation is also open elsewhere, the terminal that was opened or changed last sets the size.
- **The mouse.** The agent gets clicks and the wheel if it asks for them. Otherwise the wheel scrolls, and a drag [copies text](copying.md). Over the changes, the wheel always scrolls them, even while you type, and a click on them stops typing.
- **Colors.** The agent runs with `TERM=xterm-256color`, whatever your terminal is. A `TERM` in `[env]` of `nook.toml` or in your shell profile doesn't change that. What the agent draws keeps its own colors. With `NO_COLOR`, only bold, underlined, and reversed text is left.

## The changes

To the right of the agent's screen, you see what the agent has changed since the conversation started. Below 100 columns there is no room for that. Press `ctrl+g` and then `d` to show the changes in place of the screen.

- **What counts.** Every file that isn't as it was when the conversation started, whether the agent committed it or not, and new files too. What an earlier run of the task changed doesn't count. If the agent merges the base branch for a pull request, what others changed there doesn't count either, and the files are then compared with the merged commit.
- **When.** nook looks at the files by itself, at most once a second. If that takes long, for example in a large repository, it waits four times as long before the next time. It looks for the last time while the gates run.
- **Nothing is touched.** nook changes nothing in the worktree, in the index, or on the branch, so it doesn't get in the way of the Git commands of the agent.
- **What isn't shown.** Files that Git ignores are never shown. For a binary file and one that is larger than 1 MB, there is only a line that says so. After 500 files or 2 MB of changed lines, one line says how many more files there are.
