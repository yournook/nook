# When and why a task stopped

A task can stop and start again many times, on its own or because of you. `nook task history <task-id>` lists all of this in order, so you don't have to read the logs:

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

- **Each stop and each start has a line.** The first start has none, and neither do the steps of a run. `nook status <task-id>` shows the task's current state, and `nook task log <task-id>` shows what its steps printed.
- **Times are in the time zone of the machine where you run the command.** If the first entry isn't from today, a line with its date comes before it, and there is another one each time the day changes. The time shows when nook recorded the entry. nook records a start when it is decided, so the agent may still have to wait for a free slot. If the daemon or the machine stopped while a task was running, the next daemon records that when it starts.
- **Nothing is cut in a narrow terminal.** With up to 60 columns, the reason is on the next line.
- **You see the last 200 entries.** If there are more, the first line says how many older ones are left out.
- For a task that has none of these entries, the command prints `task 24 has never stopped`.

With `--json`, the command prints [the same entries as JSON](status-json/history.md). You can also see them in [a task's details in the terminal UI](terminal-ui/history.md).

## What the entries say

| Entry | What happened |
| --- | --- |
| `✗ stopped` | Something went wrong. If gates failed the task, the entry names each of them with its exit code, `did not finish in 45m`, or `ended by a signal`. Otherwise it gives the reason that nook recorded, such as a failed setup or a daemon that stopped unexpectedly. `and you stopped it` means that you stopped the task after this had already happened, for example while the next gate was running. nook then doesn't continue on its own. |
| `‖ stopped` | Nothing went wrong: the agent reached the limit of its plan, or you stopped the task or its project. After a limit, the entry also tells you if nook does [not resume the task by itself](terminal-ui/usage.md#a-task-that-waits-for-its-limit). |
| `? unreadable` | nook recorded something here that can't be read. `the reason is not known` stands for a stop, a start, or a decision. Otherwise the entry names what was recorded, such as `check_result`. Information from this record may be missing in the entries around it. |
| `↻ retried` | An agent started again: `by itself, 1 of 2` for [an automatic retry](resume.md#automatic-retries) or `by you`. |
| `↻ went on` | The agent continued its conversation, `by you` or because the limit is over. Or a task continued after the tasks it needs had been in conflict. |
| `↻ fixing` | You had the agent fix what the entry names. Or nook asked it to solve [a conflict with the base branch](task-model.md#a-conflict-with-the-base-branch) before the gates. |
| `✓ solved`, `! not solved` | The outcome of that request. If the conflict is not solved, the entry says how the agent ended and which files are in conflict. The gates run in both cases. |
| `↻ talked` | You started a conversation about the task. |
| `↻ rechecked` | Only the gates ran again: `by you`, with [the commits they took over](terminal-ui/by-hand.md) if there were any, or because the daemon had stopped while they were running. |
| `↻ updated` | The task got newer changes from the tasks it needs, and its gates ran again. |
| `↻ began anew` | The agent could not continue its conversation, so it started a new one in the same run. |
| `= as before` | The run changed nothing, or its agent did not start, for example because someone had committed before an automatic retry. The task is in the same state as before that run. |
| `✓ gates passed` | There is at least one gate, and all of them passed. The task may still need a review, for example because it deleted a test. `nook status` tells you why. |
| `! to review` | You have to look at the task. Either not every gate passed, or there are no gates. |
| `✓ approved`, `✗ rejected` | You decided, with your reason. |
| `✗ no start` | nook tried to start the task on its own and could not. It [tries again](status-json/next-start.md). Or the agent did not start for a conversation, and only the gates run. |
| `‖ no resume` | You told nook not to resume the task after the limit. |
| `‖ waits` | The changes of the tasks it needs conflict with each other, so it can't start yet. |
| `+ kept` | Something changed in the worktree while nook closed the task. nook [keeps it in a commit](task-model.md#what-changes-while-a-task-is-closed), which the entry names together with the command that shows it. |
| `✓ merged`, `✗ dropped`, `✓ cleaned` | The task was closed. |

Below a start, `told:` shows what new information the agent got: the log of the failed gates, why you rejected the task, or what you wrote. It is one line, cut after 200 characters with a `…`. nook also describes the task to the agent, but that isn't shown here. If you wrote nothing for a retry, the line says `the first prompt`.

The line is missing if there was nothing new or if nook wrote the text of a fix. It is also missing if nook doesn't count the agent as having received the text, for example because the setup failed or because nook never heard from the agent. In that case, a later agent gets what you wrote, and the line appears below that start.
