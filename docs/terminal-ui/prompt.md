# Add to what a task is asked

While no agent works on a task, you can write what its agent gets next. What happens with the text depends on where the task is:

| The task | In the terminal UI | In the command line | What happens |
|---|---|---|---|
| Has not started: it is Waiting or Queued | `E`, with the word `edit` | `nook task prompt 1 "..."` | The agent is asked your text instead of the one before |
| Failed, and Nook will [retry it by itself](../resume.md#automatic-retries) | `E`, with the word `add` | `nook task prompt 1 "..."` | The next automatic retry gets your text, after what you asked for before |
| Stopped at a usage limit, and Nook will [resume it by itself](usage.md#a-task-that-waits-for-its-limit) | `E`, with the word `add` | `nook task prompt 1 "..."` | The agent gets your text when it goes on |
| Stopped for another reason | [`t`](resume.md) | `nook task resume 1 "..." --or-retry` | The agent goes on at once with your text, or starts a new conversation if it cannot go on |

In all of them, the agent works alone, and every gate runs after it ends. You can leave. To talk with the agent instead, press [`i`](talking.md#a-conversation-about-a-task-that-has-stopped) in the details, or `i` and then `t` on the board.

`:prompt` opens the same dialog as `E`. The key is not `e`, because that one shows the other output of a log in [the details](details.md).

## Before a task has started

![The dialog with the text that the task is asked, to be changed](../images/terminal-ui/prompt-change.png)

- **The field has the text of now.** Change it, and press `enter`. `nook task prompt` replaces the whole text.
- **The task keeps its place in the queue,** and everything else that you chose for it.
- **If the task starts while the dialog is open,** the daemon refuses the text and says so. The agent never gets a part of it, and what you wrote stays in the dialog until you close it. The same goes if somebody else changed the text meanwhile, also with [a file that was given again](../task-files.md#giving-a-file-again). The dialog then shows how theirs begins, and a second `enter` replaces it with yours.
- **An issue on GitHub stays as it is.** Only the task changes. If the issue gets [another text later](issues.md#tasks-from-a-label), the task keeps yours, and Nook shows that the issue changed.
- **An empty text is refused.** Only a [conversation](talking.md) can start without one: its agent then waits for what you type.

A task that has run before and waits to run again keeps its text, unless Nook began that run by itself. What the first run was asked never changes.

## Before an automatic retry

![The dialog that adds a text to the next retry, and says when that starts](../images/terminal-ui/prompt-add.png)

- **The retry does not start earlier,** and your text is no retry of its own. It counts for nothing in `max` of `[retry]`.
- **The agent gets it once.** You can add more than one text. The agent gets all of them, in order.
- **It also works while the retry waits for a slot.** Once its agent has started, it is too late, and Nook says so.
- **If you resume, retry, or fix the task before that,** your text goes with that run, also if you add it in the moment in which the run begins. For [a fix](fix.md), it is in the prompt that you can change. If you take it out there, this fix is without it. A later fix or retry can have it again, because the task was still asked for it.

## Before Nook resumes a task

A task that [waits for the end of its usage limit](usage.md#a-task-that-waits-for-its-limit) takes a text in the same way, and the same rules hold. The dialog says when the task resumes. Your text does not make it resume earlier: `t` does that.

## How long a text can be

An agent gets everything that you asked for as one argument of its program, and Linux allows 128 KiB for that. So Nook refuses a text if it has more than 120 KiB together with the earlier ones. That holds from the first one on, however you create the task. The text of an issue counts as yours: an issue with the label whose text is longer gets no task, and `nook issue sync` says so. If a task has more than 16 texts, the headings that the agent sees above them count too. That holds for a resume too: its agent remembers the earlier ones, but a later run can need a new conversation. What Nook adds to it, such as the end of a log, gets only the room that your texts leave. Put a long text in a file of the repository, and name that file.

## What was asked so far

[`o` in the details](details.md#what-was-asked) and `nook status 1` show each part in the order in which it was added, with who wrote it and for which run. `nook status 1 --json` has them in [`asked`](../status-json/asked.md).
