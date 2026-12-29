# Notifications

When a task begins to need you, in any project of the list, Nook sends a notification and a sound through your terminal. A task needs you when it becomes Needs review, Failed, or Error, when its [pull request](pull-requests.md#after-the-pull-request-is-open) does, or when the agent of a conversation begins to [wait for you](board.md#whose-turn-it-is). This also works over SSH.

- The notification names the project, the task, and why it needs you, such as `a gate did not pass: checks failed: "test" exited with code 101`. If there are several causes, it has each of them, as far as there is room. `nook status <task-id>` also says where to look and [what helps](../status-json/needs-you.md).
- A task whose pull request was merged and that [Nook cannot close](pull-requests.md#a-merged-task-that-stays-open) begins to need you once the second try failed. Later tries that fail send nothing.
- Nook waits 2 seconds for other tasks. If several need you by then, there is one notification with their number.
- When Nook stops [the automatic retries of a project](stopped-retries.md) after 5 failures in a row, that is a notification too, once. If tasks need you at the same moment, it also has their number. A terminal UI that you open later shows the stop, but does not notify. A task that fails while they are stopped, and would have been retried, sends nothing of its own.
- While the terminal has the focus, there is only the sound. A terminal that does not report its focus gets both.
- Nothing is sent when a task starts or passes, when it failed and [Nook retries it by itself](../resume.md#automatic-retries), when it stopped at a usage limit and [Nook resumes it](usage.md#a-task-that-waits-for-its-limit) once that is over, when you stopped or rejected it yourself, for an agent that waits while its conversation is on the screen, or for tasks that already waited when you opened `nook` or when it connected to the daemon again.
- **The terminal UI has to be open.** The daemon sends nothing by itself.

Both are on. Turn them off in [`~/.nook/ui.toml`](settings.md), which applies at once:

```toml
[notify]
desktop = false # the notification
sound = false   # the bell
```

They belong to you, so the `nook.toml` of a repository cannot have them.

Your terminal decides what arrives. Nook sends the notification as `OSC 9` and the sound as the bell (`BEL`).

| Terminal | Notification | Sound | What to turn on |
|---|---|---|---|
| Ghostty | Yes | Only a mark in the title and the Dock | For a sound, `bell-features = system` in the configuration of Ghostty. macOS has to allow the notifications of Ghostty |
| Orca | Not that of Nook | Orca shows a notification of its own for the bell, without the name of the task | Leave `sound` on |
| tmux | Passed on to the terminal around it | Passed on | `set -g allow-passthrough on` for the notification, and `set -g focus-events on` for the focus |
| herdr | Dropped | Passed on | Leave `sound` on |

[platform-behavior.md](../platform-behavior.md#13-notifications-through-the-terminal-143) has what was measured.
