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
| `mergeability` | object | Whether it can be merged. `state` is `clean`, `conflict`, or `unknown` while GitHub has not decided. A `conflict` also has `base_commit`, the commit of the base branch that it conflicts with, and `files`, the paths in conflict, or null as long as Nook has not found them out. |
| `checks` | array | Every check of the last commit that GitHub lists, also those that GitHub does not require. Each has a `name`, on one line without escape sequences and at most 200 characters long, or `(no name)` if nothing of it can be shown; an `outcome`, as below; a `url` or null; `job`, the number of its job in GitHub Actions or null; and `log`, the file with the end of the log of a job that did not succeed as plain text, without escape sequences, or null. |
| `reviews` | array | The last opinion of every person who can write to the repository. Each has the `id` of the review, its `author`, a `verdict`, which is `approved` or `changes_requested`, and `is_answered`, whether Nook has pushed since. |
| `comments` | array | The comments of reviews that are not resolved, and those of the conversation. Each has an `author`, a `path` and a `line` or null, a `body`, and `by_member`, which is whether the author is the owner, a member, or a collaborator of the repository, and false if GitHub did not say so yet. |
| `has_more` | boolean | Whether GitHub has more checks, reviews, or comments than these. |
| `is_draft` | boolean | Whether it is a draft, which GitHub does not merge. |
| `rules` | string | What the rules of the repository say about a merge of `commit`, apart from the checks and conflicts: `met`; `needs_approval` if a required approval is missing; `behind` if the branch has to be up to date with `base` and is not; `blocked` for another rule, such as a required check that has not passed; or `unknown` while GitHub has not decided. |
| `checks_registered` | boolean | Whether GitHub has registered the checks of `commit`: it lists one, or two minutes have passed since Nook pushed the commit, or since GitHub first named it if somebody else pushed it. Until then, a commit without checks may only not have them yet. |
| `merge_queue` | object | What the merge queue of `base` has to do with it. `state` is `no_queue` if the branch has none, `not_queued`, `queued`, or `taken_out` if GitHub took it out of the queue, but not if a person did. The last two have the `id` that GitHub gives the entry or the removal, and the `commit` that was queued. `taken_out` also has the `reason` of GitHub on one line, or null. |

The pull request can be merged now if it is open, has `commit` of the task, has no check that runs or failed, no conflict, and no changes that are requested, if `checks_registered` is true, `is_draft` false, and `rules` is `met`. If `base` has a merge queue, `rules` can also be `behind`, and it must not be in the queue already. The terminal UI and `nook status` say this in words, such as `✓ ready to merge`, `✓ checks passed, draft`, or `has other commits, ✓ checks passed`. Nook does not merge the commits of somebody else, because no gate checked them.

The `outcome` of a check:

| Value | Meaning |
| --- | --- |
| `running` | It waits or runs. |
| `passed` | It passed or was skipped. |
| `failed` | It failed, was cancelled, or has no result, or nothing surer is known. |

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
| `tries_again` | boolean | True if there was only no connection, and Nook pushes the task again by itself once GitHub answers. Not there otherwise. |
