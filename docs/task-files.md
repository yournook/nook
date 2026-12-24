# Several tasks from a file

`nook run --file plan.toml` creates every task that a TOML file describes. A test runs this example.

```toml
[[task]]
name = "table"
prompt = "Add the table for reminders"

[[task]]
name = "api"
prompt = "Use the table in the API"
after = ["table"]
priority = "urgent"
```

In a terminal, Nook shows the tasks first, in the order in which they will start and each with what it waits for, and asks. It does not ask without a terminal, with `--yes`, or with `--json`.

## What a task can have

Every task needs a `prompt`, an `issue`, or both. The rest is optional and means the same as the option of `nook run` with that name.

| Key | Type | Meaning |
|-----|------|---------|
| `name` | string | What the other tasks in the file call it. Nook does not keep it. |
| `prompt` | string | What the agent is asked to do. With an `issue`, it comes after the text of the issue. |
| `issue` | number | The issue on GitHub that the task starts from. |
| `after` | array | What has to be done before the task starts: the `name` of a task in the file, in quotes, or the number of a task that exists, without quotes. For example `["table", 12]`. The order in the file does not matter. |
| `priority` | string | `low`, `normal`, or `urgent`. |
| `agent` | string | The name of an agent. |
| `scope` | array | Patterns for the files that you expect the task to change. |
| `branch` | string | The name of the branch to create. |
| `title` | string | The title of the pull request and of the commits. |

## All or nothing

Nook checks the whole file before it creates a task, and prints every mistake with its line. If the file is not valid TOML, it prints only the mistakes in the syntax. The exit code is then 1, and there is no new task.

The tasks are recorded together, so there are all of them or none, also if the daemon stops meanwhile. None starts before all are recorded.

The numbers of the tasks can differ from the order in the file, because a task always gets a higher number than those that it needs.

## JSON

`nook run --file plan.toml --json` prints one object with `version`, `project`, and `project_name`, as [`nook status --json`](status-json.md) does, and `tasks`, in the order of the file. Each task has the fields of a task in that list, and these:

| Field | Type | Meaning |
|-------|------|---------|
| `name` | string or null | The `name` in the file. |
| `title` | string | The `title`, or else the first line of the prompt. |
| `is_issue_closed` | boolean | Whether the task is from an issue that is closed. |
