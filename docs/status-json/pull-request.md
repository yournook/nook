# The pull request

These are fields of [one task](../status-json.md#one-task).

`pull_request`:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | Its number in the repository. |
| `url` | string | Its page on GitHub. |
| `title` | string | Its title when nook last pushed to it. |
| `commit` | string | The commit that nook pushed last. If it differs from the task's `commit`, the pull request lacks the last commits. |

`pull_request_status`, which nook updates about once a minute while the pull request is open:

| Field | Type | Meaning |
| --- | --- | --- |
| `state` | string | `open`, `merged`, or `closed`, which means closed without a merge. |
| `commit` | string | The last commit of the pull request. If `state` is `open` and this differs from `commit` of `pull_request`, somebody else pushed to the branch. As long as GitHub has not noticed a push by nook, it is the commit that nook pushed. |
| `base` | string | The branch that the pull request is to be merged into, by its name on GitHub, which can contain characters that would end a line. The terminal UI, `nook status`, and agents get it on one line. |
| `base_commit` | string or null | The last commit of that branch, or null if the branch is gone. |
| `mergeability` | object | Whether the pull request can be merged. `state` is `clean`, `conflict`, or `unknown` while GitHub has not decided. A `conflict` also has `base_commit`, the commit of the base branch that it conflicts with, and `files`, the paths in conflict, or null until nook has found them. |
| `checks` | array | Every check that GitHub lists for the last commit, including those that GitHub does not require. Each has a `name`, on one line without escape sequences and at most 200 characters long, or `(no name)` if nothing of it can be shown; an `outcome`, as below; a `url` or null; `job`, the number of its job in GitHub Actions or null; `proves_nothing`, whether it ended without saying that anything is right, such as a skipped check; and `log`, the file with the end of the log of a job that did not succeed, as plain text without escape sequences, or null. |
| `reviews` | array | The last opinion of every person who can write to the repository. Each has the `id` of the review, its `author`, a `verdict`, which is `approved` or `changes_requested`, and `is_answered`, whether nook has pushed since. |
| `comments` | array | The unresolved comments of reviews, and those of the conversation. Each has an `author`, a `path` and a `line` or null, a `body`, and `by_member`, which says whether the author is the owner, a member, or a collaborator of the repository, and is false if GitHub has not said so yet. |
| `has_more` | boolean | Whether GitHub has more checks, reviews, or comments than these. |
| `is_draft` | boolean | Whether it is a draft, which GitHub does not merge. |
| `rules` | string | What the rules of the repository say about a merge of `commit`, apart from the checks and conflicts: `met`; `needs_approval` if a required approval is missing; `behind` if the branch has to be up to date with `base` and is not; `blocked` for another rule, such as a required check that has not passed; or `unknown` while GitHub has not decided. |
| `checks_registered` | boolean | Whether GitHub has registered the checks of `commit`. This is true once GitHub lists a check, or two minutes after nook pushed the commit, or, if somebody else pushed it, two minutes after GitHub first named it. Until then, a commit without checks may just not have them yet. |
| `had_time_for_checks` | boolean | Whether those two minutes are over. Until then, another check can still appear after the others have passed. |
| `has_checks_to_come` | boolean | Whether a check in `checks` belongs to a run of GitHub Actions that has not ended. GitHub lists a job that needs others only once those have ended. |
| `has_open_suite` | boolean | The same for the checks of any app. Some apps never tell GitHub that they have ended, so the pull request can be ready all the same. If nook may merge the pull request by itself, this is also true for a run of GitHub Actions that has no job yet. |
| `is_before_base_moved` | boolean | Whether `mergeability` or `rules` is from before `base` moved to `base_commit`, because GitHub has not decided again yet. |
| `base_now` | object or null | What `base` has on GitHub at `base_commit`: `checks`, which files that let checks run it has (`workflows` for GitHub Actions, `others` if there are only those of other services, or `none`), and `merge_base`, the newest commit that it has in common with the pull request, or null if there is not exactly one. GitHub merges what was changed since that commit. Null if nook has not looked, which it does only if it may [merge the pull request by itself](../task-model.md#what-nook-merges-by-itself). |
| `if_nook_merges` | object or null | What counts only if nook may merge the pull request by itself, and null otherwise. `not_passed` has the `workflow` of a run of GitHub Actions that did not end well and how it `ended`, in the words of GitHub. `workflow` is null if GitHub says that about all checks together. It is null if there is no such run. `default_branch` has the `name` and the last `commit` of the default branch on GitHub. `settings` has the `commit` from which the last run read its `nook.toml`, and `are_there`, whether the default branch has that commit. It is null until nook has looked. |
| `merge_queue` | object | The state of the pull request in the merge queue of `base`. `state` is `no_queue` if the branch has none, `not_queued`, `queued`, `taken_out` if GitHub took the pull request out of the queue, or `taken_out_by_person`. The last three have the `id` that GitHub gives the entry or the removal, and the `commit` that was queued. `taken_out` also has the `reason` from GitHub on one line, or null. |

The pull request can be merged now if all of this is true:

- It is open and has the task's `commit`.
- No check is running, is to come, or has failed, there is no conflict, and no changes are requested.
- `checks_registered` is true, `is_draft` is false, and `rules` is `met`. If `base` has a merge queue, `rules` can also be `behind`, but the pull request must not already be in the queue.

The terminal UI and `nook status` say this in words, such as `✓ ready to merge`, `✓ checks passed, draft`, or `has other commits, ✓ checks passed`. nook does not merge somebody else's commits, because no gate checked them.

The `outcome` of a check:

| Value | Meaning |
| --- | --- |
| `running` | It is waiting or running. |
| `passed` | It passed or was skipped. |
| `failed` | It failed, was canceled, or has no result, or nothing more certain is known. |

`pull_request_unreachable`:

| Field | Type | Meaning |
| --- | --- | --- |
| `last_answer_ms` | number | When GitHub last answered, in milliseconds since 1970 in UTC. |
| `detail` | string | Why there is no newer answer. |

`up_to_date`, for a pull request that [has to be up to date](../task-model.md#a-pull-request-that-has-to-be-up-to-date) with its base branch:

| Field | Type | Meaning |
| --- | --- | --- |
| `base` | string | The base branch, by its name on GitHub. |
| `times` | number | How often nook brought it in since an agent last worked on the task. |
| `turn` | object or null | Null if the pull request does not wait for the base branch, or waits for something else too. Otherwise, `kind` says what it waits for. |

The `kind` of a `turn`:

| `kind` | Meaning |
| --- | --- |
| `next` | nook brings the base branch in as soon as it can. |
| `now` | It is the turn of this task, and it does not wait for the base branch at the moment. `since_ms` says when the turn began. |
| `after` | The pull request of another `task` comes first. `since_ms` says when its turn began, or is null if it has not begun. |
| `broken` | A gate of another `task` did not pass with the last changes of the base branch. nook waits until the base branch moves or a person updates one of the tasks. |
| `by_person` | `take_in_base = false` leaves it to a person. |

`push_failed`:

| Field | Type | Meaning |
| --- | --- | --- |
| `commit` | string | The commit of the task that its pull request lacks. |
| `detail` | string | The reason. If the push succeeded and only the pull request is missing, it says so. |
| `in_update` | boolean | Whether it was the [update after the merge of an earlier task](../task-model.md#the-pull-request-of-a-later-task) that failed, or that with the base branch, before anything was pushed. |
| `base` | string | The base branch, if nook could not bring that in for a pull request that [has to be up to date](../task-model.md#a-pull-request-that-has-to-be-up-to-date). `commit` is the commit of the task then, which the pull request has. Missing otherwise. |
| `tries_again` | boolean | True if the only problem was a missing connection. nook then pushes the task again by itself once GitHub answers. Missing otherwise. |
