# Notes on lines

These are fields of [one task](../status-json.md#one-task). `line_notes` has what you wrote [on lines of the changes](../task-model.md#notes-on-lines), also the notes that are settled.

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Names the note in this project. It stays when the text changes. |
| `path` | string | The file, relative to the repository root. |
| `line` | number | The line, counted from 1. |
| `side` | string | `new` for a line that the task has, and `old` for one that it removed, with its number from before. |
| `code` | string | What the line says, without spaces at its end and with at most 500 characters. |
| `commit` | string | The commit that has the line. For `old`, this is the commit that the changes are compared with. |
| `run` | number | The run of the task in which you wrote the note last. |
| `text` | string | The note. |
| `is_settled` | boolean | Whether you settled the note, so that it does not go along with a rejection. |
| `is_gone` | boolean | Whether the current changes no longer have the line. `path`, `line`, and `commit` are then those where it was last. |
