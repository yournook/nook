# Notifications

When a task begins to need you, in any project of the list, nook sends a notification and a sound through your terminal. This happens when a task becomes Needs review, Failed, or Error, when its [pull request](pull-requests.md#after-the-pull-request-is-open) needs you, or when the agent of a conversation begins to [wait for you](board.md#whose-turn-it-is). It also works over SSH.

- The notification names the project, the task, and why it needs you, such as `a gate did not pass: checks failed: "test" exited with code 101`. If there are several causes, it has as many of them as there is room for. `nook status <task-id>` also says where to look and [what helps](../status-json/needs-you.md).
- If the pull request of a task was merged and [nook can't close the task](pull-requests.md#a-merged-task-that-stays-open), the task begins to need you once the second try has failed. Later tries that fail send nothing.
- If [nook has merged a task by itself](pull-requests.md#let-nook-merge), a notification without a sound says so, such as `nook merged task 12`. A merge by a person sends nothing.
- nook waits 2 seconds for other tasks. If several need you by then, you get one notification with their number.
- While the terminal has the focus, you get only the sound. A terminal that doesn't report its focus gets both.
- nook sends nothing in these cases:
  - A task starts or passes.
  - A task failed and [nook retries it by itself](../resume.md#automatic-retries), or it stopped at a usage limit and [nook resumes it](usage.md#a-task-that-waits-for-its-limit) once that is over.
  - You stopped or rejected the task yourself.
  - An agent waits while its conversation is on the screen.
  - A task was already waiting when you opened `nook` or when it connected to the daemon again.
- **The terminal UI or the app has to be open.** The daemon sends nothing by itself.

Both are on by default. You can turn them off in [`~/.nook/ui.toml`](settings.md). The change applies at once:

```toml
[notify]
desktop = false # the notification
sound = false   # the bell
```

These are personal settings, so the `nook.toml` of a repository can't have them.

The app sends the notification through macOS while its window isn't in front. The sound is the alert sound that you have chosen in the settings of macOS, and it also comes while you look at the app. The app also tells you when a device was paired with this Mac, even with `desktop = false`, so that nobody pairs one without you.

Your terminal decides what arrives. nook sends the notification as `OSC 9` and the sound as the bell (`BEL`).

| Terminal | Notification | Sound | What to turn on |
|---|---|---|---|
| Ghostty | Yes | Only a mark in the title and the Dock | For a sound, `bell-features = system` in the configuration of Ghostty. macOS has to allow the notifications of Ghostty |
| Orca | Not that of nook | Orca shows its own notification for the bell, without the name of the task | Leave `sound` on |
| tmux | Passed on to the terminal around it | Passed on | `set -g allow-passthrough on` for the notification, and `set -g focus-events on` for the focus |
| herdr | Dropped | Passed on | Leave `sound` on |

[platform-behavior.md](../platform-behavior.md#13-notifications-through-the-terminal-143) has what was measured.
