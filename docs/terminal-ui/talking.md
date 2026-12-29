# Talking with the agent

In the dialog for a new task, go to `Talk with the agent` with `tab` and press `space`. Then the agent does not work alone: its own screen opens in the terminal UI, and you type to it as in any terminal. A prompt is optional. This is the same as `nook run --interactive`, and the agent needs `interactive_args` in `nook.toml`. `i` in the details, or `i` and then `t` on the board, comes back to a conversation that goes on, also to one that was started by `nook run --interactive`.

## A conversation about a task that has stopped

The same keys also start a new conversation about a task that is Needs review, Failed, Error, or Passed. It opens at once, without a dialog. On this page, `i` stands for `i` `t` if you are on the board. To talk about the code without a task, go to [the lead](lead.md) of the project.

- **The agent** is that of the last run, in the same worktree and on the same branch, so everything that it changed is there. It is a new session, which does not remember the one before, and it needs `interactive_args` with `{prompt}` in `nook.toml`.
- **What it is told.** Nook gives it what you asked for, why the task stopped, the gates that did not pass and where their output is, the signals, the last note that an agent left for you, and the reason if you rejected the task. It is asked to read that and to wait for you. [`o`](details.md#what-was-asked) shows all of it.
- **No slot is needed.** It starts also if `max_parallel` tasks run, and it takes no slot from the others, also while its gates run. The same goes for a new task that is a conversation. `c` runs the gates again, and that takes a slot.
- **The end** is that of every conversation: Nook commits the changes and runs the gates, and compares with the commit that the task started from. An approval from before does not count for the new commit.
- **Nothing happened.** If you sent the agent no message and nothing changed, the task is as it was before, with its state, its reason, its signals, and your decision, and no gate runs. It does not matter how the conversation ended: with `f`, with `s`, because the agent exited, also with an error, or because you stopped the daemon.
  - The gates of a Passed or Needs review task run all the same if [another repository changed](reach.md#if-another-repository-changed) that the agent could read. `s` stops only the conversation then, and another `s` stops the gates.
  - A Passed task that you resumed with `t` does not go back. Its gates run after `f`, and after `s`, a timeout, or an agent that failed, it is an Error.
  - `enter` alone, and `/exit`, `/quit`, `exit`, or `quit` are no message. Everything else that you send is one, also the answer to a question of the agent if you type more than `enter`.
  - A change is a file that is not as it was, a commit, another branch or tag, or a setting of the repository. If Nook cannot tell, the gates run. In a repository with submodules they always run.
  - Files that Git ignores and those that Nook copied into the worktree, such as `.env`, do not count, and neither does [what the setup made](made-by-setup.md) and nobody changed, because the gates would not commit them either.
  - If the agent did not start at all, for example because its program is gone or `{prompt}` is no longer in `interactive_args`, the reason of the task also says why. What you wrote for it [is kept](../resume.md#when-a-task-cannot-be-resumed) for the next agent.
  - If you resumed the task with `t` and its last conversation cannot go on, the task is Failed instead, and its reason says [what you can do](../resume.md#when-a-task-cannot-be-resumed). If only [a variable](accounts.md#if-the-choice-has-no-effect) is in the way and the conversation is still there, the reason says so, and `t` goes on in it once the variable is gone.
  - If the daemon was killed or crashed during the conversation, the task is Error, as for every task that runs. The same holds if you stopped the daemon and it had no time left to record how the conversation ended. `c` cannot run its gates then, because nobody knows what the agent did. `t` goes on with the task, or `T` begins anew, and the gates run after that.
- **You wrote something, but nothing changed.** A Passed task is Passed again at once, with the decision it had, and no gate runs. Its gates run only if somebody has to look at something else: another repository changed, or the agent [asked Nook nothing](../security-model.md#what-nook-protects). Then they also run after `s`. Every other task goes through the gates again.
- [`t` and `T`](resume.md) let the agent work alone again, if the task was started so.

A task whose worktree was never ready, for example because the setup failed, has nothing to talk about. Run it again with `T`.

## The keys

Every key and everything you paste goes to the agent, also `ctrl+c` and `esc`. Only `ctrl+g` belongs to Nook. It stops typing, and then these keys work:

| Key | What it does |
|---|---|
| `i`, `enter` | Types to the agent again |
| `ctrl+g` | Sends `ctrl+g` to the agent and types again |
| `a` | Marks the conversation as decided, or takes that back |
| `f` | `end talk, run gates`: ends the conversation. Nook commits the changes and runs the gates. If the task passes, Nook pushes it and opens [its pull request](pull-requests.md). Later, `i` starts [another conversation](#a-conversation-about-a-task-that-has-stopped) |
| `q`, `esc` | Goes back to the details and ends nothing. The agent goes on, and `i` comes back to it |
| `d` | Shows [the changes](#the-changes) in place of the screen of the agent, or goes back. In a window of 100 columns or more both are there, and `d` chooses the one that the next keys scroll |
| `j`, `k`, `down`, `up`, `ctrl+d`, `ctrl+u`, `g g`, `G` | Scrolls the changes, or what the agent printed before |
| `s`, `n`, `o`, `O`, `P`, `space`, `?`, `:` | As in the details |

The line above the screen of the agent says where the conversation stands:

| | What it means |
|---|---|
| `⠹ working` | The agent got a message or prints something |
| `? undecided` | The agent has been quiet for 2 seconds, so it is your turn. The number of files that changed since the start of the conversation follows |
| `✓ decided` | You pressed `a` |

- **Working or waiting** is a guess. An agent does not say whether it waits for you, so Nook goes by what it prints. One that thinks without moving anything on its screen looks as if it waited. The board [is more careful](board.md#whose-turn-it-is).
- **Decided** is a note for yourself. Only you set it, and the next message that you send with `enter` takes it away. The gates run with or without it. Nook forgets it when you leave `nook`.
- **The end.** When the agent exits by itself, the same happens as after `f`. Claude Code exits when you type `/exit` to it, so the last row says `type /exit end talk, run gates` while you type. A click on that does the same as `f`. After `f`, the exit code of the agent does not matter. If it exits by itself with another code than 0, the task is Error, unless [nothing happened](#a-conversation-about-a-task-that-has-stopped). The screen stays open and shows the gate that runs and then the result. `s` stops the task without running the gates, unless [nothing happened and they have to run](#a-conversation-about-a-task-that-has-stopped).
- **The size.** The agent gets the size of its area and draws again when your window changes. If it is also open elsewhere, the last one that was opened or changed sets the size.
- **The mouse.** The agent gets clicks and the wheel if it asks for them. Otherwise the wheel scrolls, and a drag [copies text](copying.md). Over the changes the wheel always scrolls them, also while you type, and a click on them stops typing.
- **Colors.** The agent runs with `TERM=xterm-256color`, whatever your terminal is, and a `TERM` in `[env]` of `nook.toml` or in your shell profile does not change that. What the agent draws keeps its own colors. With `NO_COLOR`, only bold, underlined, and reversed text is left.

## The changes

What the agent has changed since the conversation started is at the right of its screen. Below 100 columns it has no room there, and `ctrl+g` and then `d` shows it in place of the screen.

- **What counts.** Every file that is not as it was when the conversation started, whether the agent committed it or not, and new files too. What an earlier run of the task changed does not count. If the agent merges the base branch for a pull request, what others changed there does not count either, and the files are then compared with the merged commit.
- **When.** Nook looks at the files by itself, at most once a second. If that takes long, for example in a large repository, it waits four times as long before the next time. It looks for the last time while the gates run.
- **Nothing is touched.** Nook changes nothing in the worktree, in the index, or on the branch, so it does not get in the way of the Git commands of the agent.
- **What is not shown.** Files that Git ignores never are. A binary file and one that is larger than 1 MB have only a line that says so. After 500 files or 2 MB of changed lines, one line says how many more files there are.
