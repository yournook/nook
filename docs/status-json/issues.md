# The issues that Nook reads

`issues` is a field of [all tasks](../status-json.md#all-tasks). It says how far Nook has read [the issues with the label](../terminal-ui/issues.md#issues-that-nook-keeps-reading) of the project, and does not have the issues themselves:

| Field | Type | Meaning |
| --- | --- | --- |
| `repository` | string or null | The repository on GitHub that the issues are from, as `owner/name`, or null if Nook has not found it yet. |
| `label` | string | The label that the issues have. |
| `last_read_ms` | number or null | When Nook last read the whole list, in milliseconds since 1970 in UTC, or null if it has not yet. |
| `problem` | string or null | Why Nook could not read all it asked for the last time, or null if it could. The wording can change. |
