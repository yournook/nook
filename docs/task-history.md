# When and why a task stopped

A task can stop and start again many times, by itself and because of you. `nook task history <task-id>` lists all of that in order of time, so that you need not read the logs:

```console
$ nook task history 24
09:31  ✗ stopped     test: exit code 101
09:32  ↻ retried     by itself, 1 of 2
       told: the log of the gate
09:50  ‖ stopped     limit of the plan
12:00  ↻ went on     the limit is over
12:41  ✓ gates passed
12:55  ✓ approved    by you
```

## What the command shows

- **Each stop and each start has a line.** The first start has none, and neither have the steps of a run. `nook status <task-id>` shows what the task is now, and `nook task log <task-id>` what its steps printed.
- **The times are those of the machine where you run the command.** If the first entry is not of today, a line with its day comes before it. Another one follows each time that the day changes. A time is when Nook recorded the entry. A start is recorded when it is decided, and its agent can still wait for a free slot then. If the daemon or the machine stopped while a task ran, the next daemon records that when it starts.
- **Nothing is cut in a narrow terminal.** With up to 60 columns, the reason is on the next line.
- **The last 200 entries are shown.** If there are more, the first line says how many older ones are not shown.
- A task to which nothing of this has happened prints `task 24 has never stopped`.

With `--json`, the command prints [the same entries as JSON](status-json/history.md). The details of a task in the terminal UI [show them too](terminal-ui/history.md). When and why [a project was stopped](project-history.md) has a command of its own.

## What the entries say

| Entry | What happened |
| --- | --- |
| `+ added` | [The lead](lead.md#what-it-may-do-without-being-asked) made the task and nobody had asked for it, with the issue and its reason: `by the lead, from #52: Nothing blocks it.` A task that a person wanted has no such entry. |
| `✗ stopped` | Something went wrong. For gates, it names each one that failed the task: its exit code, `did not finish in 45m`, or `ended by a signal`. Otherwise it is the reason that Nook recorded, such as a failed setup or a daemon that stopped unexpectedly. `and you stopped it` means that you stopped the task when this had already happened, for example while the next gate ran, so Nook does not go on by itself. |
| `‖ stopped` | Nothing went wrong: the agent reached the limit of its plan, or you stopped the task or its project. After a limit, it also says if Nook does [not resume the task by itself](terminal-ui/usage.md#a-task-that-waits-for-its-limit). |
| `? unreadable` | Nook recorded something there that cannot be read. `the reason is not known` stands for a stop, a start, or a decision. Otherwise it names what was recorded, such as `check_result`. The entries around it can lack what it would have said. |
| `↻ retried` | An agent began again: `by itself, 1 of 2` for [an automatic retry](resume.md#automatic-retries), `by you`, or because of [a comment on its closed pull request](terminal-ui/closed-pull-requests.md). `by the lead, 1 of 2`, with its reason, stands here and for `fixing` and `updated` if [the lead](lead.md#small-things) did it by itself. |
| `↻ went on` | The agent went on in its conversation, `by you` or because the limit is over. Or a task goes on whose earlier tasks conflicted. |
| `↻ fixing` | You let the agent fix what is named there. Or Nook asked it to solve [a conflict with the base branch](task-model.md#a-conflict-with-the-base-branch), or with [a task whose pull request merges by itself](task-model.md#a-task-whose-pull-request-merges-by-itself), before the gates. |
| `✓ solved`, `! not solved` | What came of that question. If it is not solved, the entry says how the agent ended and which files are in conflict. The gates run after both. |
| `↻ talked` | You started a conversation about the task. |
| `↻ rechecked` | Only the gates ran again: `by you`, with [the commits that they took over](terminal-ui/by-hand.md) if there were some, or because the daemon had stopped while they ran. |
| `↻ updated` | The task got newer changes of the tasks that it needs, and its gates ran again. |
| `↻ began anew` | The agent could not go on in its conversation, so it began a new one in the same run. |
| `= as before` | The run changed nothing, or its agent did not start, for example because somebody had committed before an automatic retry. The task is what it was before that run. |
| `✓ gates passed` | There is at least one gate, and all of them passed. The task can still need a review, for example because it deleted a test. `nook status` says why. |
| `! to review` | You have to look at the task, and not every gate passed, or it has none. |
| `✓ approved`, `✗ rejected` | You decided, with your reason. |
| `✗ no start` | Nook wanted to start the task by itself and could not. It [tries again](status-json/next-start.md). Or the agent did not start for a conversation, and only the gates run. |
| `‖ no resume` | You told Nook not to resume the task after the limit. |
| `‖ waits` | The changes of the tasks that it needs conflict, so it cannot start yet. |
| `✓ merged`, `✗ dropped`, `✓ cleaned` | The task was closed. |

Below a start, `told:` is what the agent got then that was new: the log of the gates that failed, why you rejected the task, or what you wrote, on one line. After 200 characters it is cut, and a `…` follows. Nook also describes the task to it, which is not named here. If you wrote nothing for a retry, it is `the first prompt`. There is no such line if there was nothing new, if Nook wrote the text of a fix, or if the agent does not count as one that got the text, for example because the setup failed or because Nook never heard of the agent. Nook gives what you wrote to a later agent then, and the start of that one shows it.

A retry that waited in the queue and that you [made your own](terminal-ui/stopped-retries.md#retrying-one-task) is shown as yours, with the time when you did.
