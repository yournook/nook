# When Nook starts a task again

These fields say what Nook does by itself about a task that failed or stopped at a usage limit. [Automatic retries](../resume.md#automatic-retries) has the settings and the rules of a retry, and [A task that waits for its limit](../terminal-ui/usage.md#a-task-that-waits-for-its-limit) those of a resume.

`auto_retries` is a field of every task, and null if its settings allow no automatic retry, or if it has not started yet:

| Field | Type | Meaning |
| --- | --- | --- |
| `had` | number | How many times Nook has retried the task by itself, counting one that is queued. Nothing sets it back, but a queued one [that you make your own](../terminal-ui/stopped-retries.md#retrying-one-task) does not count anymore. |
| `left` | number | How many more the settings of the task allow. None of them starts if `same_gate` is not null, nor after you had [commits of your own](../terminal-ui/by-hand.md#what-starts-by-itself) checked, until you start the agent again. |
| `same_gate` | string or null | The name of the gate that failed twice in a row, if that is why the task is not retried anymore. |

`next_start` is a field of every task, and null if Nook does not start it by itself. That is so too after Nook had to leave [the drop by a rule](../terminal-ui/closed-pull-requests.md#what-only-you-can-solve) to you, and while the branch has [commits from after the run](by-hand.md). While a task has it, it waits for nobody:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When it starts, or begins to wait for a slot, in milliseconds since 1970 in UTC. It can be over, for example while the project is stopped, while Nook waits to hear from GitHub whether a rule about its closed pull request asks for its drop, or while Nook [puts that drop off](../terminal-ui/closed-pull-requests.md#when-nook-does-not-drop-the-task). |
| `why` | string | `auto_retry`, or `limit_over` if the agent stopped at a usage limit and Nook resumes the task one minute after its end, or later if a resume failed before the agent started. There can be other values later. |

`start_failed` is a field of every task, and null unless such a start was due and did not come about. `next_start` is null then, because the task may need you. Nook still tries again about once a minute, and the field is null again once the task has started:

| Field | Type | Meaning |
| --- | --- | --- |
| `why` | string | As in `next_start`. |
| `detail` | string | What went wrong, for people. The wording can change. |

A task has the field `no_resume` only if its agent stopped at a usage limit, or a resume after that failed before the agent started, and Nook does not resume it by itself. It then needs you. The field is a string:

| Value | Why |
| --- | --- |
| `time_unknown` | The agent did not say when the limit ends, or named a time that no clock gets to. |
| `same_limit` | Nook had resumed the task after a limit, and its agent stopped at one that ends no later. |
| `no_progress` | Nook had started the task 3 times in a row, and each time its agent stopped at another limit that ended soon, or did not even start. |
| `settings_changed` | The agent changed a protected Git setting. |
| `declined` | You turned it off, with `nook task no-resume` or `s`, or with `Ctrl-C` in `nook run --wait` just when the agent had stopped there. |

There can be other values later.

`retry_stop` is about the [stop of the automatic retries](../terminal-ui/stopped-retries.md) of the project. Next to `tasks`, it is null if they are not stopped. A task has the field only if its next start is an automatic retry and the stop holds that back, also if it is `queued` already. `next_start` stays as it was then, and the retry starts once you allow the retries again:

| Field | Type | Meaning |
| --- | --- | --- |
| `task` | number | The ID of the task whose automatic retry failed last, which stopped them. |
| `at_ms` | number | When that was, in milliseconds since 1970 in UTC. |

A task has the field `queued_by` only if it is `queued` or `waiting` and Nook began that run by itself. It has the same values as `why` in `next_start`.
