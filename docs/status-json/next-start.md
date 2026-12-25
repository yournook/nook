# When Nook starts a task again

These fields say what Nook does by itself about a task that failed. [Automatic retries](../resume.md#automatic-retries) has the settings and the rules.

`auto_retries` is a field of every task, and null if its settings allow no automatic retry, or if it has not started yet:

| Field | Type | Meaning |
| --- | --- | --- |
| `had` | number | How many times Nook has retried the task by itself, counting one that is queued. Nothing sets it back. |
| `left` | number | How many more the settings of the task allow. None of them starts if `same_gate` is not null. |
| `same_gate` | string or null | The name of the gate that failed twice in a row, if that is why the task is not retried anymore. |

`next_start` is a field of every task, and null if Nook does not start it by itself. While a task has it, it waits for nobody:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When it starts, or begins to wait for a slot, in milliseconds since 1970 in UTC. It can be over, for example while the project is stopped. |
| `why` | string | `auto_retry`. There can be other values later. |

`start_failed` is a field of every task, and null unless such a start was due and did not come about. `next_start` is null then, because the task may need you. Nook still tries again about once a minute, and the field is null again once the task has started:

| Field | Type | Meaning |
| --- | --- | --- |
| `why` | string | As in `next_start`. |
| `detail` | string | What went wrong, for people. The wording can change. |
