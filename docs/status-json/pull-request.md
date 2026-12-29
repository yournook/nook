# The pull request

These are fields of [one task](../status-json.md#one-task).

`pull_request`:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `url` | string | Its page on GitHub. |
| `title` | string | Its title when Nook last pushed to it. |
| `commit` | string | The commit that Nook pushed last. If it is not `commit` of the task, the pull request lacks the last commits. |

`pull_request_status`, which Nook updates about once a minute while the pull request is open:

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `open`, `merged`, or `closed`. `closed` is without a merge. |
| `commit` | string | The last commit of the pull request. If `state` is `open` and it is not `commit` of `pull_request`, somebody else pushed to the branch. While GitHub has not noticed a push of Nook yet, it is the commit that Nook pushed. |
| `base` | string | The branch that it is to be merged into, by its name as GitHub has it, which can have characters that would end a line. The terminal UI, `nook status`, and agents get it on one line. |
| `base_commit` | string or null | The last commit of that branch, or null if the branch is gone. |
| `mergeability` | object | Whether it can be merged. `state` is `clean`, `conflict`, or `unknown` while GitHub has not decided. A `conflict` also has `base_commit`, the commit of the base branch that it conflicts with, and `files`, the paths in conflict, or null if Nook could not find them out. |
| `checks` | array | Every check of the last commit that GitHub lists, also those that GitHub does not require, and then those that are kept. A check with the `outcome` `running_again` is one that did fail: a failure never moves to another job, and its `job`, `url`, `log`, and `job_end` are those of what failed. GitHub does not have to list it anymore: it stays, with `kept` true, while a check of its name and `source` runs. So a failed check and the new one that runs are two entries, each with its own `job`. The terminal UI, `nook status`, and agents get one entry for both, without the job in the name, if exactly one check of a name and `source` is kept and exactly one other is there, with the `outcome` `running`. The terminal UI shows it as `test runs again`. A kept check that you [had run again](../terminal-ui/rerun-ci.md) goes, because the new job stands for it. `kept` is left out for a check that GitHub lists. Each has a `name`, on one line without escape sequences and at most 200 characters long, or `(no name)` if nothing of it can be shown; `alike`, which is left out unless several checks of the commit have the same name on GitHub, as far as it is kept here, and is then that name, while `name` also says the job, such as `test (job 41)` or `test (no job)`, so that no two checks have the same `name`; `source`, who reports it, which is left out if GitHub does not say: its `kind` is `commit_status`, or `check_run` with the `app` that made it, the `workflow`, and the `event` that started the workflow, each a string or null; an `outcome`, as below; a `url` or null; `job`, the number of its job in GitHub Actions or null; `log`, the file with the end of the log of a job that did not succeed as plain text, without escape sequences, or null; and `job_end`, how that job ended, which is left out if it passed, if it is not known, or if the check is of another app. |
| `reviews` | array | The last opinion of every person who can write to the repository. Each has the `id` of the review, its `author`, a `verdict`, which is `approved` or `changes_requested`, and `is_answered`, whether Nook has pushed since. |
| `comments` | array | The comments of reviews that are not resolved, and those of the conversation. Each has an `author`, a `path` and a `line` or null, a `body`, and `by_member`, which is whether the author is the owner, a member, or a collaborator of the repository, and false if GitHub did not say so yet. |
| `has_more` | boolean | Whether GitHub has more checks, reviews, or comments than these. |
| `is_draft` | boolean | Whether it is a draft, which GitHub does not merge. |
| `auto_merge` | boolean | Whether GitHub merges it by itself once its checks have passed, because auto-merge is on or it is in the merge queue. Left out if GitHub has not said it about `commit`. |
| `rules` | string | What the rules of the repository say about a merge of `commit`, apart from the checks and conflicts: `met`; `needs_approval` if a required approval is missing; `behind` if the branch has to be up to date with `base` and is not; `blocked` for another rule, such as a required check that has not passed; or `unknown` while GitHub has not decided. |
| `checks_registered` | boolean | Whether GitHub has registered the checks of `commit`: it lists one, or two minutes have passed since Nook pushed the commit, or since GitHub first named it if somebody else pushed it. Until then, a commit without checks may only not have them yet. |

The pull request can be merged now if it is open, has `commit` of the task, has no check that runs, failed, or was cut off, no conflict, and no changes that are requested, if `checks_registered` is true, `is_draft` false, and `rules` is `met`. The terminal UI and `nook status` say this in words, such as `✓ ready to merge`, `✓ checks passed, draft`, or `has other commits, ✓ checks passed`. Nook does not merge the commits of somebody else, because no gate checked them.

The `outcome` of a check:

| Value | Meaning |
| --- | --- |
| `running` | It waits or runs. |
| `running_again` | It failed on this commit, and it runs again or a check runs that may be its rerun. |
| `asked_again` | The user had it [run again](../terminal-ui/rerun-ci.md), and GitHub does not show that yet. Two minutes after that, or after the last job of the commit ended, what it was before is there again. It is not while a job of the commit runs. |
| `passed` | It passed or was skipped. |
| `failed` | It failed, or nothing surer is known. |
| `cut_off` | It has no result: its machine was stopped or never came. For a check of another app, that it was cancelled or went stale. It does not say why. Older versions of Nook called it `cancelled`. |

`job_end`:

| Field | Type | Meaning |
| --- | --- | --- |
| `run` | number | The run on GitHub Actions that the job belongs to. |
| `how` | string | `failed`; `cut_off`; or `cancelled` if it was cancelled while a step ran, by somebody or at its time limit. The `outcome` is then `failed`. |
| `step` | string or null | The step that did not get to its end, or null if there is none. |
| `seconds` | number or null | How long the job ran, or null if it never got a machine. |
| `cut_off_before` | array | One item for each earlier attempt on this commit in which the same check was cut off: how many seconds it ran, or null. |

An item of `ci_reruns`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit that the checks ran on. |
| `by` | string | Who asked for it: `user`. Nook never does it on its own. |
| `checks` | array | The checks that had not succeeded. Each has its `name`, its `job`, the `run` on GitHub Actions, and `was_cut_off`, which is false if it had failed. |
| `asked_at_ms` | number | When, in milliseconds since 1970 in UTC. |
| `refused` | object or null | What GitHub refused: the `runs`, and `why` in its words. Null if it refused nothing. |

An item of `closing_rules`:

| Field | Type | Meaning |
| --- | --- | --- |
| `pull_request` | number | The pull request that was closed. |
| `rule` | string | `label` if it has the label `nook: wontfix`, `issue_not_planned` if the issue of the task was closed as not planned, or `retry` if somebody wrote `/nook retry` after the close. There can be more rules later. |
| `issue` | number | The issue. Only there for `issue_not_planned`. |
| `by` | string or null | The login of who set the label, closed the issue, or wrote the comment. Null if GitHub does not say it. |
| `comment` | object | The comment: its `id` and `url` on GitHub, and `reason`, what it says after the command, or null if it says nothing. Only there for `retry`, and not if Nook could not read all comments since the close. |
| `at_ms` | number | When Nook did what the rule says, or left it to a person, in milliseconds since 1970 in UTC. |
| `not_dropped` | string or null | Why Nook did not do what the rule says and left the task to a person, for people. That is so for `retry` too, although nothing would have been dropped. Null if Nook dropped the task, or had it done again for `retry`. |

An item of `drop_rules`:

| Field | Type | Meaning |
| --- | --- | --- |
| `rule` | string | `label` or `issue_not_planned`, as in `closing_rules`. |
| `issue` | number | The issue. Only there for `issue_not_planned`. |
| `refused` | boolean | Whether the drop for this rule was refused. Nook does not try it again, whoever sets the label or closes the issue again. |

`pull_request_unreachable`:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_answer_ms` | number | When GitHub answered last, in milliseconds since 1970 in UTC. |
| `detail` | string | Why there is no newer answer. |

`push_failed`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit of the task that its pull request lacks. |
| `detail` | string | The reason. It says so if the push is done and only the pull request is missing. |
| `in_update` | boolean | Whether it was the [update after the merge of an earlier task](../task-model.md#the-pull-request-of-a-later-task) that failed, before anything was pushed. |
