# Why a task needs you and what helps

`needs_you` is a field of every task in `nook status --json`. It is null if the task goes on by itself, waits only for its turn, or is closed. In the answer of any other command, such as `nook task pr --json`, it is always null, because only `nook status` looks at what helps.

`nook status <task-id>` prints the same under `why it needs you` and `what you can do, with what helps best first`. The list of `nook status` adds the first cause to the line of a task if the reason of the task does not say it, and how many more there are.

| Field | Type | Meaning |
| --- | --- | --- |
| `causes` | array | What happened, with what matters most first. Never empty. |
| `actions` | array | What you can do, with what helps best first. Nook names a command only if it would accept it, as far as that is known without asking Git or GitHub. Empty if Nook could not read the history of the task. |

Each item of `causes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What it is. The values are below. |
| `text` | string | The same in a few words, for people. The wording can change. |
| `detail` | string or null | What was recorded about it. It can have text from an agent, Git, GitHub, or a log, also with control characters, so clean it before you print it. |
| `over_at_ms` | number or null | When it is over by itself, in milliseconds since 1970 in UTC. Only a usage limit has it, and only if the agent said when. |
| `look_at` | array | Where you can see it, the best place first. Empty if the `detail` says all there is. |

There can be other values of `kind` later:

| Value | What happened |
| --- | --- |
| `review` | [Signals](../security-model.md) need your decision. |
| `note_left` | The only signals are [notes of the agent](../terminal-ui/notes.md). |
| `nothing_changed` | The agent changed nothing. |
| `result_changed` | A gate had another result on the same commit before. `look_at` has both logs. |
| `rejected` | A person rejected the changes. |
| `gate_failed` | A gate did not pass. |
| `gate_timed_out` | Each gate that did not pass ran out of time. |
| `conversation_gone` | The agent could not go on in its conversation, for example because another account has it. |
| `limit_reached` | The agent reached a limit of its plan, and Nook does not resume the task by itself. |
| `preparation_failed` | The worktree could not be made, or its setup failed. |
| `agent_failed` | The run failed before its gates. The agent could not start or ended with an error, or Nook could not go on. The `detail` says which. |
| `agent_timed_out` | The agent ran out of time. |
| `stopped_by_person` | A person stopped the task. |
| `daemon_stopped` | The daemon ended while the task ran. |
| `git_settings_changed` | A Git setting or a branch changed while the task ran. |
| `commit_failed` | The changes could not be committed. |
| `gate_not_run` | The gates came to no result, for example because one could not start. The `detail` says why. |
| `unknown` | Something stopped the task, and Nook does not know for sure what. This is so for a task that an older Nook recorded. The `look_at` has the last log. |
| `start_failed` | Nook could not start the task again by itself. It comes after the cause for which it was to start. |
| `answer` | The agent of a conversation waits for your answer. |
| `stuck_behind` | A task that this one waits for was dropped or cleaned. |
| `start_conflict` | The changes that the task starts with conflict with each other. |
| `not_planned` | An issue that blocks the issue of the task was closed as not planned. |
| `earlier_changed` | A task that this one started from has other changes now. |
| `update_conflict` | Those changes conflict with the changes of this task. |
| `update_failed` | Nook could not bring those changes in. |
| `pull_request_closed` | The pull request was closed without a merge. |
| `pull_request_merged` | The pull request was merged, and the task is still open. |
| `not_closed` | The pull request was merged, and closing the task failed at least twice. Nook [tries again](../terminal-ui/pull-requests.md#a-merged-task-that-stays-open). The `detail` says what is in the way. |
| `pull_request_conflict` | The pull request conflicts with its base branch. |
| `changes_requested` | Somebody requested changes on the pull request. |
| `ci_failed` | Checks of the pull request failed. |
| `ci_cut_off` | Checks of the pull request were cut off and have no result. |
| `push_failed` | Nook could not push the task or open its pull request. The task stays `passed`, and nothing else is wrong with it. |

Each item of `look_at` has a `type`, which says what else it has. There can be other types later:

| `type` | Fields | What it is |
| --- | --- | --- |
| `log` | `name`, `run`, `files` | The log of a step, with the name that people know, the run from 1, and the paths of its files. A check on GitHub has the `run` null and one file. |
| `file` | `path`, `line` | A changed file, relative to the root of the repository. `line` is null if it is not about one line. |
| `message` | `run` | The last message of the agent in that run, with its note. `nook task message <task-id> --run <run>` prints it. |
| `diff` | | What the task changed. `nook task diff <task-id>` prints it. |
| `page` | `url` | The page of the pull request, or of a check that has no log here. |
| `worktree` | `path` | The worktree of the task. |
| `from_lead` | `label`, `text` | What [a lead](../lead.md#small-things) found out before it left the task to you, with the name of its project or group. An agent wrote the `text`, also with control characters, so clean it before you print it. It is the first item of the first cause, and gone once the task goes on, has other causes, or something else is wrong with its pull request. |

Each item of `actions`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What it is. The values are below. |
| `command` | string or null | The command to type. `TEXT` stands for words of yours. Null if you do it outside of Nook, or in another task. |
| `does` | string | What it does, for people. The wording can change. It can have the text of an error, so clean it before you print it. |
| `goes_on` | boolean | Whether it takes the task on. That is the first action, and `approve` or `reject` if they come right after it. The others can be done instead. |

| Value | Command |
| --- | --- |
| `approve` | `nook task approve` |
| `reject` | `nook task reject` |
| `fix` | `nook task fix` |
| `resume` | `nook task resume` |
| `retry` | `nook task retry` |
| `recheck` | `nook task recheck` |
| `more_time` | `nook task recheck --more-time` |
| `update` | `nook task update` |
| `rerun_ci` | `nook task rerun-ci` |
| `open_pull_request` | `nook task pr` |
| `change` | `nook task change`, with what the task no longer waits for |
| `behind` | `nook task behind`, for the task that was given up |
| `attach` | `nook task attach` |
| `clean` | `nook task clean` |
| `drop` | `nook task drop`, always the last one. For `not_closed`, it is left out if the `detail` names something about the worktree or the branch, because that is in its way too. It is there if the `detail` is about what was merged: Nook cannot tell whether the commit of the task was, or the pull request had a commit that the task does not have anymore. Nook looks at the worktree only after that, so a drop can still be refused because of it. |
| `correct_other` | None. Another task has to change, or to pass first. |
| `correct_settings` | None. Nook cannot read its settings, they do not have the agent of the task anymore, or that agent cannot run the task as they are: it cannot talk to you although the task was created for that, or it cannot be given the other projects that the task reads. `does` says which. The commands that Nook refuses for that are left out until it is corrected. |
| `wait` | None. Something holds back a command that would help, for example because every slot is in use or the project is stopped. `does` names the command and what holds it back. |
| `on_github` | None. You change something on GitHub. |

A command can still be refused for a reason that only Git, GitHub, or the disk knows when you type it. The branch can have moved since Nook looked, the worktree can be gone, or GitHub can refuse. The command then says so, and nothing has changed.
