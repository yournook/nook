# What a step left running

These are fields of [one task](../status-json.md#one-task).

Each item of `left_running` is a step that ended while something that it had started was still running. A step has one item, even if its command ran twice, as [a setup can](../security-model.md#what-nook-protects). nook [does not stop what is left before the worktree goes](../terminal-ui/left-running.md), and the state of the task does not depend on it. nook looks once, at the end of the step, so a process can have ended since.

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step, as in an item of `logs`, such as `setup`, `agent`, `check-1`, or `run-2/check-1` in the second run. A check that was interrupted when the daemon stopped is still here after the checks ran again, but no longer in `logs`. |
| `run` | number | The run that the step belongs to, counted from 1. |
| `name` | string | The name of the gate for a check or a gate before the end of the agent, and `setup`, `agent`, or `teardown` otherwise. |
| `processes` | array | The processes. Empty if nook could not find out which ones, for example because they run as another user. |

Each item of `processes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `pid` | number | The ID of the process. After it has ended, another process can get the same ID, so compare `command` and `started` before you stop it. |
| `command` | string | Its program and its arguments. After 500 characters it is cut off and ends with `…`. It can contain control characters. |
| `started` | string | When it started, in the format of the system. On macOS, this is the date and time in UTC, as `TZ=UTC0 ps -o lstart` prints it. On Linux, it is the ID of the last start of the system and the ticks since then. The field is missing if, after a crash of the daemon, nook could not tell whether the process belongs to the step, or if an older version of nook recorded it. In these cases it may be another program, and nook stops it with the worktree only if its environment names the task. |
