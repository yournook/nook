# Stopped retries

With [`[retry]`](../resume.md#automatic-retries) in a `nook.toml`, Nook runs the agent again by itself after a failure. If something outside the tasks is broken, such as a service that every gate needs, each task would use up its retries for nothing. So when 5 automatic retries fail in a row in one project, whatever the task, Nook stops the automatic retries of that project. The number is fixed.

Only the automatic retries stop. Other tasks start, gates run, a task still [resumes after a usage limit](usage.md#a-task-that-waits-for-its-limit), and you can do everything as before. Other projects are not affected. The stop also holds after a restart of the daemon, and Nook never ends it by itself.

| Where | What says so |
|---|---|
| The list of projects | `□` after the name of the project. `■` is [a stopped project](projects.md#stopping), and a project can have both |
| The board | A row under the first one, with the task whose retry failed last and the keys. If the project is stopped too, that has the row above |
| Each task that would be retried | `retries stopped` on its card, and what you can do in its details |
| [A notification](notifications.md) | Once, when it happens |
| `nook status` and `nook status 1` | The same in words, also with [`--host`](another-machine.md). With `--json`, it is [`retry_stop`](../status-json/next-start.md) |
| `nook project history` | Each time that they were stopped and allowed again, [with the stops of the project](../project-history.md) |

## Allowing them again

Look at why the tasks failed, and repair what is broken. Then:

| In the list of projects | On the command line |
|---|---|
| `r`, and `enter` in the dialog | `nook project allow-retries` |

The count begins anew. Each task that would have been retried is retried once, if it has retries left, as soon as [a slot is free](../task-model.md#which-task-is-next). If the project is stopped too, that happens once you also start it. In [a group](groups.md), choose the project first.

Only a person can allow them. Nook refuses it to an agent.

## Retrying one task

`T` or `nook task retry 1` retries one task while the automatic retries stay stopped. That is a way to try whether everything works again. For a task that has ended, `t`, `f`, and a [conversation](talking.md) work as always too.

A task whose automatic retry was already in the queue stays there, and lets the tasks behind it go first. What you can do with it:

| What you want | How |
|---|---|
| Let it run now | `T` makes that retry your own. It starts when it is its turn, and it does not count as an automatic one anymore. Its agent goes on in its conversation if it can, and also gets what you write, also if you asked for the same before |
| Another agent | `nook task retry 1 --agent name`. It begins a new conversation and is told everything that was asked |
| Only if its agent remembers | `nook task resume 1`. It is the same run, and it is refused if the agent cannot go on, or if Nook had already planned a new conversation for it. If the conversation is gone by the time the agent starts, the task fails and asks you. With `--or-retry`, the agent begins a new conversation instead, and the command says so |
| Add to what it is asked, and let it wait | [`E`](prompt.md) or `nook task prompt 1 "..."` |
| Another place in the queue, or none | [Its priority](../task-model.md#which-task-is-next) and dropping it work as for each task in the queue |

Whatever refuses a retry or a resume of a task that has ended refuses these too, for example an agent that is not in the `nook.toml` anymore, and the retry then waits as before. The agent works alone in that run, also if you started the task with `--interactive`, so it needs `{prompt}` in its `args` then. A conversation, a fix, and a recheck need a task that has ended, as always.

## What counts

Only a run that Nook began by itself because of `[retry]` counts. A run that you began never does, nor does the first run of a task, a resume after a usage limit, a fix, a recheck, or a retry that you ask for in a comment on GitHub.

| How the automatic retry ended | What it says about the cause | The count |
|---|---|---|
| The task passed | What the tasks need works | Begins anew |
| A required gate failed or timed out, or could not start | It can be outside the tasks | One more |
| The agent failed or ran out of time | The same: the agent may not reach its service | One more |
| The setup failed, or the changes could not be committed | The same, for example a registry that does not answer | One more |
| The task needs review | The gates ran, and a person has to judge the result. What you decide then changes nothing either | Stays |
| You stopped the task, or the project with `--now` | Nobody knows how it would have ended. If it had failed before that, it still counts, and only once | Stays |
| The daemon was stopped, crashed, or was killed, or the computer was shut down | The same | Stays |
| The agent stopped at a usage limit | The cause is known, and Nook waits for its end | Stays |
| A protected Git setting changed | A person has to look at that, whatever else failed | Stays |
| The retry could not start, or you dropped the task while it was in the queue | There was no run. [The task says why](../resume.md#automatic-retries) | Stays |

- **It is about all tasks of the project together.** Several failures of one task count as well as one each of several. But [the same gate twice in a row](../resume.md#automatic-retries) ends the retries of a task, so 5 failures are usually those of several tasks.
- **Runs that end while the retries are stopped change nothing.** A retry that had begun before goes on. If it passes, the retries stay stopped until you allow them.
- **A failure is told apart from a shutdown.** When the computer shuts down, the system stops the agents, the gates, and the daemon at the same time. So after something failed in an automatic retry, whatever it was, Nook waits 5 seconds before it records that. If the daemon is stopped or killed in that time, the failure does not count. A run that was stopped with the daemon ends like any other that [you stopped with it](../resume.md#after-the-daemon-stopped-unexpectedly). In these seconds, the task still looks as if the agent or the gate runs, and keeps its slot. If you stop the task or the project with `--now`, Nook does not wait any longer, and the failure counts. No other run waits.
- **Only what this version of Nook recorded counts.** In a project from before, the count begins at 0.
