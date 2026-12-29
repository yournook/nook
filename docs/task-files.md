# Several tasks from a file

`nook run --file plan.toml` creates every task that a TOML file describes. If you change the file and [give it again](#giving-a-file-again), Nook changes the tasks that have not started. A test runs this example.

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

[The lead](lead.md#a-plan-of-several-tasks) of the project can write such a file for you: tell it what you want done, and `nook lead plan` shows its plan and asks you.

## What a task can have

Every task needs a `prompt`, an `issue`, or both. The rest is optional and means the same as the option of `nook run` with that name.

| Key | Type | Meaning |
|-----|------|---------|
| `name` | string | What the other tasks in the file call it. Nook also finds the task again by it when you [give the file again](#giving-a-file-again). |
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

## Giving a file again

When the plan changes, change the file and give it again. Nook shows what is different, asks once, and applies all of it to the tasks that have not started:

```console
$ nook run --file plan.toml
keeps task 1 "table" as it is, because it has started: Add the table for reminders
  prompt: Add the table for reminders -> Add the table for reminders and tags
changes task 2 "api": Use the table in the API
  priority: urgent -> normal
creates a task "docs": Write the guide
drops task 3 "ui", which is not in the file anymore: Show the reminders
This creates 1 task and changes 1 task and drops 1 task. Go on? [y/N]
```

- **A task is found again by its `name`**, and only among the tasks from the same file. The file is the same if it has the same path in the repository, also in another worktree, and wherever you call Nook. A link counts by its own path, not by where it leads. With another name, it is another task: the old one is dropped, and a new one is created.
- **A task without a `name` is found only if nothing in its entry has changed.** Nothing else says which one it is, and Nook does not guess. If you change such an entry, the old task is dropped and a new one is created. So give a name to each task that you may want to change.
- **A task that has started is never changed.** That is every task of which a run has begun, also if it failed and waits to run again. A task that you dropped and then retried counts as started too, because you have decided about it yourself. One that went back to Waiting because [the changes that it needs conflict](task-model.md#where-a-task-starts) has not started. Nook only lists a started task, each time that the file says something else about it or does not have it. The same is true for a task that is closed, except that nobody has to know if the file does not have that one anymore.
- **Only what the file says anew is changed.** What you have changed with `nook task change`, `nook task prompt`, or [`E`](terminal-ui/prompt.md) stays, unless the file has another value for the same key than before. If the prompt changes and the issue does not, the text of the issue stays as the task got it.
- **A text that you wrote for a task is replaced as a whole** if the file has a new `prompt` for it, or another `issue`, because the agent would otherwise not hear of that. The difference shows your text under `prompt` before you answer, even if only the issue is another one.
- **With another issue, the task starts from the text of that one.** If it is closed, Nook warns you before it asks. If Nook [writes to issues](terminal-ui/issues.md#the-state-of-a-task-on-its-issue), the earlier one says that the task has left it.
- **Nook changes everything, or nothing.** Every mistake is told with its line, as for a new file. If something has changed by the time of your answer, for example because a task has started, nothing is changed, and Nook shows the new difference.
- **No task gets stuck.** Dropping a task would leave those that wait for it behind. The file says what its own tasks wait for now. If another task still waits for the dropped one, Nook refuses the file and names the command that takes the dependency away. It also refuses a file with which a task would begin to wait for one that was dropped or cleaned, or in which tasks would wait for each other in a circle, also through tasks outside of the file. If a mistake hides which task an entry is about, such as a wrong `name`, correct that first: Nook tells only then which tasks would get stuck.

Without a terminal, nothing is changed unless you add `--yes`, and the exit code is 1. If nothing is to be done, Nook says so, and the exit code is 0.

**To create all tasks once more**, for example because they are all closed, use `--again`. The earlier tasks stay as they are, and the file is about the new ones from then on.

Nook does not know a file again if it is outside of the repository, as a file in `/tmp` or `/dev/stdin` is, or if you gave it only to a Nook that did not record the files yet. The same is true with `--host`, unless you call it in a copy of the repository on your machine and the file is in there. In all these cases, Nook creates every task, as for a new file.

If there is a `.git` in or above the current directory, but Git fails there, Nook cannot tell whether the file was given before. The same is true if the file is in a worktree of the repository whose `.git` is broken. Nook then creates nothing, also with `--host`, and says why. Repair it, or use `--again` if you want all tasks as new ones. Nook then warns you that it will not know the file again.

Git also fails for a moment while a worktree of the repository is made or removed, for example because a task starts. So Nook looks again for about a second before it gives up, and it can help to try again in a moment.

## JSON

`nook run --file plan.toml --json` prints one object with `version`, `project`, and `project_name`, as [`nook status --json`](status-json.md) does, and `tasks`, the tasks that it created, in the order of the file. Each task has the fields of a task in that list, and these:

| Field | Type | Meaning |
|-------|------|---------|
| `name` | string or null | The `name` in the file. |
| `title` | string | The `title`, or else the first line of the prompt. |
| `is_issue_closed` | boolean | Whether the task is from an issue that is closed. |

For a file that was given before, the object also has these. Without `--yes`, nothing is changed, and the exit code is 1 if something is to be done:

| Field | Type | Meaning |
|-------|------|---------|
| `is_applied` | boolean | Whether the tasks were changed. |
| `difference` | array | What is different, in the order of the file, and then the tasks that it does not have anymore. Empty if nothing is. |

Each item of `difference`:

| Field | Type | Meaning |
|-------|------|---------|
| `what` | string | `create`, `change`, `drop`, `keep_started`, or `keep_closed`. The last two stay as they are. |
| `task` | number or null | The ID of the task, or null for one that is created. |
| `name` | string or null | The `name` in the file. |
| `title` | string | What the task is about. |
| `fields` | array | The keys with another value. Each has the `key`, the value `from` before, and the value `to` that the file has now, as text or null. For `after`, `priority`, and `agent`, `from` is what the task has now, and so it is for `prompt` if a person wrote the text of the task. Empty if the task is created or not in the file. |
