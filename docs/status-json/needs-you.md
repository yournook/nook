# Why a task needs you and what helps

`needs_you` is a field of every task in `nook status --json`. It is null if the task continues by itself, is only waiting for its turn, or is closed. In the output of any other command, such as `nook task pr --json`, it is always null, because only `nook status` works out what helps.

`nook status <task-id>` prints the same information under `why it needs you` and `what you can do, with what helps best first`. The list of `nook status` adds the first cause to the line of a task if the task's reason does not say it, and the number of further causes.

| Field | Type | Meaning |
| --- | --- | --- |
| `causes` | array | What happened, the most important first. Never empty. |
| `actions` | array | What you can do, the most helpful first. nook names a command only if it would accept it, as far as it can tell without asking Git or GitHub. Empty if nook could not read the history of the task. |

Each item of `causes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What it is. The values are below. |
| `text` | string | The same in a few words, for people. The wording can change. |
| `detail` | string or null | What was recorded about it. It can contain text from an agent, Git, GitHub, or a log, including control characters, so clean it before you print it. |
| `over_at_ms` | number or null | When it ends by itself, in milliseconds since 1970 in UTC. Only a usage limit has this, and only if the agent said when. |
| `look_at` | array | Where you can see it, the best place first. Empty if the `detail` says all there is. |

More values of `kind` can be added later:

| Value | What happened |
| --- | --- |
| `review` | [Signals](../security-model.md) need your decision. |
| `note_left` | The only signals are [notes of the agent](../terminal-ui/notes.md). |
| `nothing_changed` | The agent changed nothing. |
| `result_changed` | A gate had another result on the same commit before. `look_at` has both logs. |
| `rejected` | A person rejected the changes. |
| `gate_failed` | A gate did not pass. |
| `gate_timed_out` | Every gate that did not pass ran out of time. |
| `conversation_gone` | The agent could not continue its conversation, for example because another account has it. |
| `limit_reached` | The agent reached a limit of its plan, and nook does not resume the task by itself. |
| `preparation_failed` | The worktree could not be made, or its setup failed. |
| `agent_failed` | The run failed before its gates. The agent could not start or ended with an error, or nook could not continue. The `detail` says which. |
| `agent_timed_out` | The agent ran out of time. The `detail` also names [the last operations](../terminal-ui/agents.md#the-time-limit) that it told nook of. Or it ended because its time was nearly over, without saying that everything is done, and `[retry]` lets nook go on with it. The `detail` says which. |
| `stopped_by_person` | A person stopped the task. |
| `daemon_stopped` | The daemon ended while the task ran. |
| `git_settings_changed` | A Git setting or a branch changed while the task ran. |
| `commit_failed` | The changes could not be committed. |
| `gate_not_run` | The gates produced no result, for example because one could not start. The `detail` says why. |
| `unknown` | Something stopped the task, and nook does not know for sure what. The `look_at` has the last log. |
| `start_failed` | nook could not start the task again by itself. This follows the cause that the restart was for. |
| `answer` | The agent of a conversation is waiting for your answer. |
| `stuck_behind` | A task that this one waits for was dropped or cleaned. |
| `start_conflict` | The changes that the task starts with conflict with each other. |
| `not_planned` | An issue that blocks the issue of the task was closed as not planned. |
| `earlier_changed` | A task that this one started from now has other changes. |
| `update_conflict` | Those changes conflict with the changes of this task. |
| `update_failed` | nook could not bring in those changes. |
| `pull_request_closed` | The pull request was closed without a merge. |
| `pull_request_merged` | The pull request was merged, and the task is still open. |
| `not_closed` | The pull request was merged, and closing the task failed at least twice. nook [tries again](../terminal-ui/pull-requests.md#a-merged-task-that-stays-open). The `detail` says what is in the way. |
| `pull_request_conflict` | The pull request conflicts with its base branch. |
| `changes_requested` | Somebody requested changes on the pull request. |
| `ci_failed` | Checks of the pull request failed. |
| `taken_out_of_queue` | GitHub took the pull request out of the merge queue. The `detail` is the reason it gave. |
| `you_merge` | The pull request is ready, the settings let nook merge by itself, and nook leaves this one to you. The `detail` has [every reason](merger.md), and `look_at` first the files that a reason names, as far as the task changed them. |
| `push_failed` | nook could not push the task or open its pull request, and does not try again. The task stays `passed`, and nothing else is wrong with it. |

Each item of `look_at` has a `type`, which determines its other fields. More types can be added later:

| `type` | Fields | What it is |
| --- | --- | --- |
| `log` | `name`, `run`, `files` | The log of a step, with the name that people know, the run, counted from 1, and the paths of its files. For a check on GitHub, `run` is null and there is one file. |
| `file` | `path`, `line` | A changed file, relative to the root of the repository. `line` is null if it is not about one line. |
| `message` | `run` | The last message of the agent in that run, with its note. `nook task message <task-id> --run <run>` prints it. |
| `diff` | | What the task changed. `nook task diff <task-id>` prints it. |
| `page` | `url` | The page of the pull request, or of a check that has no log here. |
| `worktree` | `path` | The worktree of the task. |

Each item of `actions`:

| Field | Type | Meaning |
| --- | --- | --- |
| `kind` | string | What it is. The values are below. |
| `command` | string or null | The command to type. `TEXT` stands for your own words. Null if you do it outside of nook, or in another task. |
| `does` | string | What it does, for people. The wording can change. It can contain the text of an error, so clean it before you print it. |
| `goes_on` | boolean | Whether it moves the task forward. This is true for the first action, and for `approve` or `reject` if they come right after it. The others are alternatives. |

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
| `open_pull_request` | `nook task pr` |
| `merge` | `nook task merge`. For `taken_out_of_queue`, it puts the same commit into the merge queue again |
| `let_nook_merge` | `nook task hold-merge <id> --release`, which [lets nook merge it](../terminal-ui/pull-requests.md#let-nook-merge). In a script, it needs the numbers from [`merge_holds`](merger.md#merge_holds) |
| `change` | `nook task change`, with what the task no longer waits for |
| `attach` | `nook task attach` |
| `clean` | `nook task clean` |
| `drop` | `nook task drop`, always the last one. For `not_closed`, it is left out if the `detail` names something about the worktree or the branch, because that blocks a drop too. It is included if the `detail` is about what was merged: nook cannot tell whether the commit of the task was merged, or the pull request had a commit that the task no longer has. nook looks at the worktree only after that, so it can still refuse the drop because of the worktree. |
| `correct_other` | None. Another task has to change, or has to pass first. |
| `correct_settings` | None. There are three possible reasons, and `does` says which one it is: nook cannot read its settings, they no longer have the agent of the task, or with these settings that agent cannot talk to you although the task was created for that, so it cannot run the task. The commands that nook refuses for this reason are left out until it is corrected. |
| `wait` | None. Something holds back a command that would help, for example because every slot is in use or the project is stopped. `does` names the command and what holds it back. |
| `on_github` | None. You change something on GitHub. |

nook can still refuse a command when you type it, for a reason that only Git, GitHub, or the disk knows. The branch may have moved since nook looked, the worktree may be gone, or GitHub may refuse. The command then says so, and nothing has changed.
