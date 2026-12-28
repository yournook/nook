# The history of a project

`nook project history --json` prints [when and why a project was stopped and started](../project-history.md) as one JSON object. Its `version` is [that of the other output](../status-json.md#version). Whether the project is stopped now is `stop` in [the output of `nook status`](../status-json.md). A test in `crates/nook-cli/tests/project_history.rs` compares the example with the real output.

```json
{
  "version": 2,
  "project": "app",
  "project_name": "app",
  "left_out": 0,
  "entries": [
    {
      "at_ms": 1800000000000,
      "what": "stopped",
      "by": "user",
      "reason": "by you: the disk is full",
      "task": null
    },
    {
      "at_ms": 1800000060000,
      "what": "started",
      "by": "user",
      "reason": "by you",
      "task": null
    },
    {
      "at_ms": 1800000120000,
      "what": "stopped",
      "by": "user",
      "reason": "by you",
      "task": null
    }
  ]
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | The version of the shape. |
| `project` | string | The internal name of the project. |
| `project_name` | string | The name that is shown for the project. |
| `left_out` | number | How many older entries were left out, because only the last 200 are here. |
| `entries` | array | The entries, the oldest first. Empty if no stop is known. |

Each item of `entries`:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When it happened, in milliseconds since 1970 in UTC. For `unreadable`, when that stop was over. |
| `what` | string | What happened, as below. |
| `by` | string or null | Who did it: `user`, or `nook` by itself. Null if that is not known, as for `unreadable`. |
| `reason` | string or null | Who did it and why, on one line, without escape sequences, and at most 500 characters long. A `…` follows if it was longer. It is what the command prints, and its wording can change. |
| `task` | number or null | For `retries_stopped`, the task whose automatic retry failed last. Null for the others. |

`what` has one of these values. There can be other values later.

| Value | In the text |
| --- | --- |
| `stopped` | `‖ stopped`, or `✗ stopped` if Nook stopped the project by itself |
| `started` | `↻ started` |
| `retries_stopped` | `✗ retries`, stopped |
| `retries_allowed` | `↻ retries`, allowed again |
| `unreadable` | `? unreadable`, a stop that was recorded and cannot be read |
