# The runs of the agent

This is a field of [one task](../status-json.md#one-task).

Each item of `agent_runs`:

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | number | The run of the task, from 1. |
| `agent`, `prompt`, `agent_prompt` | string or null | As the fields of `task` with the same names, for this run. |
| `added` | object | What Nook [added to the start of the agent](../terminal-ui/agents.md#the-kind-of-an-agent) because of its kind: `args`, the arguments in order, and `variables`, the names of the variables without their values. Both are arrays of strings, and empty if it added nothing or the agent has not started yet. |
| `fix` | array | What the agent was to fix, if the user let it fix something in the terminal UI, and empty otherwise. `prompt` is then the one that the user confirmed. Each item has a `kind`: `gate_not_passed` or `check_failed` with the `name` of the gate or the check, `conflict` with the `base` branch, `changes_requested` with `by`, the people who request them, or `closed`. |
| `last_message` | object or null | The end of what the agent printed. Null before it has ended, if it printed nothing, after `nook task delete-logs`, and for a run in which the user talked to it. |
| `note` | object or null | What the agent [left for the user](../terminal-ui/notes.md) in its last message, or null if it left nothing. It stays when the logs are deleted. |
| `issue` | object or null | The issue that the user [opened on GitHub from the note](../terminal-ui/notes.md#an-issue-from-a-note), with its `number` and `url`, or null if they did not. Nook opens at most one for each note. |

`last_message` and `note` hold what the agent wrote, which can be wrong. Escape sequences and control characters other than line breaks are removed, but characters that change the direction of text are not. Both have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The text, at most 16 KiB of a last message and 4 KiB of a note. |
| `is_cut` | boolean | Whether there was more: before a last message, or after the text of a note. |
| `is_complete` | boolean | Only of a note: whether the agent marked its beginning and its end. If not, what is in `text` is a guess. |
