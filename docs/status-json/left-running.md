# What a step left running

These are fields of [one task](../status-json.md#one-task).

Each item of `left_running` is a step that had ended while something that it started still ran. A step has one item, also if its command ran twice, as [a setup can](../security-model.md#what-nook-protects). Nook [does not stop it before the worktree goes](../terminal-ui/left-running.md), and the state of the task does not depend on it. Nook looks once, at the end of the step, so a process can have ended since.

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step, as in an item of `logs`, such as `setup`, `agent`, `check-1`, or `run-2/check-1` in the second run. A check that a stop of the daemon interrupted is still here after the checks ran again, but no longer in `logs`. A gate that ran [before the agent ended](../terminal-ui/gates.md#gates-before-the-agent-ends) is a step such as `during-1/check-1`, which is never in `logs`. |
| `run` | number | The run that the step belongs to, from 1. |
| `name` | string | The name of the gate for a check or a gate before the end of the agent, and `setup`, `agent`, or `teardown` otherwise. |
| `processes` | array | The processes. Empty if Nook could not find out which ones, for example because they run as another user. |

Each item of `processes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `pid` | number | The ID of the process. After it has ended, another process can get the same ID, so compare `command` and `started` before you stop it. |
| `command` | string | Its program and its arguments. After 500 characters it is cut off and ends with `…`. It can have control characters in it. |
| `started` | string | When it started, in the words of the system: on macOS the date and time in UTC, as `TZ=UTC0 ps -o lstart` prints it, on Linux the ID of the last start of the system and the ticks since then. The field is missing if Nook could not tell after a crash of the daemon whether the process is of the step, or if an older version of Nook recorded it. It may be another program then, and Nook stops it with the worktree only if its environment names the task. |
