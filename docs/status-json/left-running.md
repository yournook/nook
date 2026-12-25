# What a step left running

These are fields of [one task](../status-json.md#one-task).

Each item of `left_running` is a step that had ended while something that it started still ran. Nook [did not stop it](../terminal-ui/left-running.md), and the state of the task does not depend on it. Nook looks once, at the end of the step, so a process can have ended since.

| Field | Type | Meaning |
| --- | --- | --- |
| `step` | string | The step, as in an item of `logs`, such as `setup`, `agent`, `check-1`, or `run-2/check-1` in the second run. A check that a stop of the daemon interrupted is still here after the checks ran again, but no longer in `logs`. |
| `run` | number | The run that the step belongs to, from 1. |
| `name` | string | The name of the gate for a check, and `setup`, `agent`, or `teardown` otherwise. |
| `processes` | array | The processes. Empty if Nook could not find out which ones, for example because they run as another user. |

Each item of `processes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `pid` | number | The ID of the process. After it has ended, another process can get the same ID, so compare `command` before you stop it. |
| `command` | string | Its program and its arguments. After 500 characters it is cut off and ends with `…`. It can have control characters in it. |
