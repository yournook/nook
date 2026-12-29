# The history of a task

`nook task history <task-id> --json` prints [when and why a task stopped and started again](../task-history.md) as one JSON object. Its `version` is [that of the other output](../status-json.md#version). A test in `crates/nook-cli/tests/history.rs` compares the example with the real output.

```json
{
  "version": 2,
  "project": "app",
  "project_name": "app",
  "task": 1,
  "stops": 1,
  "left_out": 0,
  "entries": [
    {
      "at_ms": 1800000000000,
      "run": 1,
      "what": "stopped",
      "by": null,
      "reason": "test: exit code 101",
      "told": null
    },
    {
      "at_ms": 1800000060000,
      "run": 2,
      "what": "retried",
      "by": "nook",
      "reason": "by itself, 1 of 1",
      "told": "the log of the gate"
    },
    {
      "at_ms": 1800000120000,
      "run": 2,
      "what": "gates_passed",
      "by": null,
      "reason": null,
      "told": null
    }
  ]
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | number | The version of the shape. |
| `project` | string | The internal name of the project. |
| `project_name` | string | The name that is shown for the project. |
| `task` | number | The ID of the task. |
| `stops` | number | How many times the task stopped: the entries `stopped` and `paused`, also those that were left out. A stop that cannot be read is not counted. |
| `left_out` | number | How many older entries were left out, because only the last 200 are here. |
| `entries` | array | The entries, the oldest first. Empty if the task has none yet. |

Each item of `entries`:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When Nook recorded it, in milliseconds since 1970 in UTC. |
| `run` | number | The run of the task that it belongs to, from 1. A start begins a new one. |
| `what` | string | What happened, as below. |
| `by` | string or null | Who did it: `user`, `nook` by itself, `comment` for whoever wrote a comment on the closed pull request of the task, or `lead` for the lead by itself, which [adds tasks](../lead.md#what-it-may-do-without-being-asked) and [deals with small things](../lead.md#small-things). Null if nobody did, as for a gate that failed, or if only `reason` says it, as for `updated`. |
| `reason` | string or null | Why, on one line, without escape sequences, and at most 500 characters long. It is what the command prints, and its wording can change. Null if there is nothing to say. |
| `told` | string or null | For a start, what the agent was told then that was new, on one line, without escape sequences, and at most 200 characters long. Null if that is nothing, if the agent does not count as one that got it, or if an `unreadable` entry of that run stands for it. |

A `reason` or `told` that was longer is cut there, and a `…` follows.

`what` has one of these values. [What the entries say](../task-history.md#what-the-entries-say) explains each one. There can be other values later.

| Value | In the text |
| --- | --- |
| `added` | `+ added`, by a lead that nobody had asked |
| `stopped` | `✗ stopped`, because something went wrong |
| `paused` | `‖ stopped`, although nothing went wrong |
| `unreadable` | `? unreadable`, something that was recorded and cannot be read |
| `retried` | `↻ retried` |
| `went_on` | `↻ went on` |
| `fixing` | `↻ fixing` |
| `solved` | `✓ solved` |
| `not_solved` | `! not solved` |
| `talked` | `↻ talked` |
| `rechecked` | `↻ rechecked` |
| `updated` | `↻ updated` |
| `began_anew` | `↻ began anew` |
| `as_before` | `= as before` |
| `waits` | `‖ waits` |
| `gates_passed` | `✓ gates passed` |
| `to_review` | `! to review` |
| `approved` | `✓ approved` |
| `rejected` | `✗ rejected` |
| `no_start` | `✗ no start` |
| `no_resume` | `‖ no resume` |
| `merged` | `✓ merged` |
| `dropped` | `✗ dropped` |
| `cleaned` | `✓ cleaned` |
