# When nook starts a task again

These fields describe what nook does by itself about a task that failed or stopped at a usage limit. [Automatic retries](../resume.md#automatic-retries) has the settings and rules for a retry, and [A task that waits for its limit](../terminal-ui/usage.md#a-task-that-waits-for-its-limit) those for a resume.

`auto_retries` is a field of every task, and null if its settings allow no automatic retry, or if it has not started yet:

| Field | Type | Meaning |
| --- | --- | --- |
| `had` | number | How many times nook has retried the task by itself, including a retry that is queued. Nothing resets this number. |
| `left` | number | How many more retries the settings of the task allow. None of them starts if `same_gate` is not null. The same is true after you had [commits of your own](../terminal-ui/by-hand.md#what-starts-by-itself) checked, until you start the agent again. |
| `same_gate` | string or null | The name of the gate that failed twice in a row, if that is why the task is no longer retried. |

`next_start` is a field of every task, and null if nook does not start the task by itself. It is also null after [its pull request was closed](../terminal-ui/pull-requests.md#a-pull-request-that-was-closed), until you decide, and while the branch has [commits from after the run](by-hand.md). While a task has a `next_start`, it is not waiting for anybody:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When it starts, or begins to wait for a slot, in milliseconds since 1970 in UTC. This time can be in the past, for example while the project is stopped. |
| `why` | string | `auto_retry` or `limit_over`. With `limit_over`, the agent stopped at a usage limit, and nook resumes the task one minute after the limit ends, or later if a resume failed before the agent started. More values can be added later. |

`start_failed` is a field of every task, and null unless such a start was due and did not happen. In that case, `next_start` is null, because the task may need you. nook still tries again about once a minute, and `start_failed` is null again once the task has started:

| Field | Type | Meaning |
| --- | --- | --- |
| `why` | string | As in `next_start`. |
| `detail` | string | What went wrong, for people. The wording can change. |

A task has the field `no_resume` only if its agent stopped at a usage limit, or a later resume failed before the agent started, and nook does not resume it by itself. The task then needs you. The field is a string:

| Value | Why |
| --- | --- |
| `time_unknown` | The agent did not say when the limit ends, or named a time that no clock reaches. |
| `same_limit` | nook had resumed the task after a limit, and its agent stopped at one that ends no later. |
| `no_progress` | nook had started the task 3 times in a row, and each time its agent stopped at another limit that ended soon, or did not even start. |
| `settings_changed` | The agent changed a protected Git setting. |
| `declined` | You turned the resume off, with `nook task no-resume` or `s`, or with `Ctrl-C` in `nook run --wait` just when the agent had stopped at the limit. |

More values can be added later.

A task has the field `queued_by` only if it is `queued` or `waiting` and nook began that run by itself. It has the same values as `why` in `next_start`.
