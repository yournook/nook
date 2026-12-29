# What a task was asked

This is a field of [one task](../status-json.md#one-task).

`asked` has each part of what the task was asked for, in the order in which it was added. Each item has:

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The text, as it was written. |
| `by` | string | Who wrote it: `user`, or `issue` if it is the text of the issue that the task was made from. If the user changed that text or added to it, it is `user`. It is `lead` for the prompt of a task that a [lead](../lead.md#making-a-task) made. |
| `run` | number or null | The run that it was added for, from 1. Null for a text that [the next automatic retry](../terminal-ui/prompt.md) gets, or the run that comes before it. |

- `run` stays, also if that run ended before its agent got the text and a later one gets it.
- A run without a text of its own has no item. What Nook tells an agent is not in `asked`, but in the `agent_prompt` of [the run](agent-runs.md).
- If the text of a task was changed before the task started, `asked` has only the new one.
