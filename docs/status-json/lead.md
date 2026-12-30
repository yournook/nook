# The leads

`nook lead status --json` prints how [the leads](../lead.md) of all projects and groups stand, as one JSON object. With `--group shop`, it has only that one. Its `version` is [that of the other output](../status-json.md#version). A test in `crates/nook-cli/tests/lead.rs` compares the example with the real output.

```json
{
  "version": 2,
  "leads": [
    {
      "lead": "app",
      "label": "app",
      "kind": "project",
      "state": "answered",
      "reads": [
        "app"
      ],
      "conversation": 2,
      "agent": "claude",
      "branch": "main",
      "commit": "9fceb02d0ae598e95dc970b74767f19372d61af8",
      "copies": [
        {
          "project": "app",
          "label": "app",
          "branch": "main",
          "commit": "9fceb02d0ae598e95dc970b74767f19372d61af8",
          "why": null
        }
      ],
      "is_running": true,
      "still_runs": null,
      "said": [],
      "changes": [
        {
          "number": 1,
          "label": "app",
          "paths": [
            "stray"
          ],
          "more_paths": 0,
          "not_compared": null,
          "repositories": [
            ".git.kept"
          ],
          "problems": [],
          "more_problems": 0,
          "files": "/home/me/.nook/leads/projects/app/conversations/2/changes/1/files"
        }
      ],
      "tasks": [
        {
          "task": 1,
          "project": "app",
          "label": "app",
          "title": "Retry failed uploads",
          "state": "queued"
        }
      ],
      "did": [],
      "cleared": [
        1
      ],
      "error": null
    }
  ]
}
```

There is one item for each project, sorted by `lead`, and after them one for each group, also if nobody has talked with its lead.

| Field | Type | Meaning |
| --- | --- | --- |
| `lead` | string | The internal name of the project, or the ID of the group, such as `group-k3x9`. A new name of the group changes only `label`. |
| `label` | string | The name that is shown for the project or the group. A project and a group can have the same one. |
| `kind` | string | `project` or `group`. Other kinds can come later. |
| `state` | string or null | `working`, `asking` if it needs a person for a permission or a choice, `answered` if it has ended a turn and nobody has looked at it since, or `waiting`, also if there is no conversation. It can be wrong for a while. Null if `error` is not. |
| `reads` | array | The internal names of the projects that it is given to read, as its next talk begins. It [can read more](../lead.md#what-it-reads) than that. |
| `conversation` | number or null | The number of the conversation, from 1. Null if there is none, and then `agent`, `branch`, and `commit` are null too. |
| `agent` | string or null | The name of the agent in `nook.toml`. |
| `branch` | string or null | The branch whose files the lead of a project is given. Null for a group, which has one for each of the `copies`. |
| `commit` | string or null | The commit of that branch that its copy has. Also null while the copy is not complete, which the next talk repairs. Null for a group. |
| `copies` | array | What the lead was given in this conversation: one item for a project, and one for each project of a group. Empty without a conversation. |
| `is_running` | boolean | Whether its program runs. The next talk starts it if not. |
| `still_runs` | string or null | What may still run of an earlier program that Nook could not stop, such as `its process group 4711 may still run`. Null as soon as it has ended. The wording can change. |
| `said` | array | Sentences for a person, such as why a copy is not up to date, how the program ended, which [plan](../lead.md#a-plan-of-several-tasks) waits for them, or which [tasks from issues](../lead.md#tasks-from-issues) they can choose. A plan is named also without a conversation, and so is what keeps Nook from beginning one by itself. Their wording can change. |
| `changes` | array | What it changed in its copies in this conversation, and what Nook took away, the oldest first. |
| `tasks` | array | The tasks that it has [made](../lead.md#making-a-task) in this conversation, as they are now, the oldest first. Without those that their project does not have anymore. If Nook cannot read those of a project, they are missing here and `said` has a sentence about that. |
| `did` | array | What it did [without being asked](../lead.md#what-it-may-do-without-being-asked) in this conversation, the oldest first, and before that what nobody has seen yet of the earlier ones. Nook keeps the last 200 of each lead. |
| `cleared` | array | The numbers of the earlier conversations, which `nook lead log <number>` prints. |
| `error` | string or null | Why nobody can tell how this lead stands. The other leads are not affected. |

Each item of `copies`:

| Field | Type | Meaning |
| --- | --- | --- |
| `project` | string | The internal name of the project. |
| `label` | string | The name that is shown for that project. |
| `branch` | string | The branch whose files the copy has. Empty if Nook could not find that out yet. |
| `commit` | string or null | The commit of that branch that the copy has. Null while the lead cannot read the project. |
| `why` | string or null | A sentence for a person about why the lead cannot read the project, or why the copy may not have the last commit. Null if nothing is wrong. The wording can change. |

Each item of `changes`:

| Field | Type | Meaning |
| --- | --- | --- |
| `number` | number | The number of the change in this conversation, from 1. |
| `label` | string or null | The name that is shown for the project in whose copy it was. Null if the lead of a group wrote it beside the copies. |
| `paths` | array | What is different, at most 50 paths. A new directory ends with `/`, and `.git` is the Git directory of the copy. A path can have control characters in it. |
| `more_paths` | number | How many paths there are besides those. |
| `not_compared` | string or null | Why nobody can tell what is different. Then `paths` is empty, and everything that was in the copy is in `files`. |
| `repositories` | array | The repositories in `files`, at most 50, by the names under which [Git does not find them](../lead.md#it-changes-nothing). A path can have control characters in it. |
| `problems` | array | Sentences for a person, at most 50, about what Nook [could not move, open, or rename](../lead.md#it-changes-nothing) as usual. Their wording can change. They can have control characters in them. |
| `more_problems` | number | How many problems there are besides those. |
| `files` | string | The directory on the machine of the daemon with everything that was in the copy then, also the files that did not change. For something beside the copies, only that. |

Each item of `tasks`:

| Field | Type | Meaning |
| --- | --- | --- |
| `task` | number | The ID of the task in its project. |
| `project` | string | The internal name of that project. |
| `label` | string | The name that is shown for that project. |
| `title` | string | The title of the task, which the lead wrote. |
| `state` | string | The [state](../status-json.md) of the task. |

Each item of `did`:

| Field | Type | Meaning |
| --- | --- | --- |
| `at_ms` | number | When the lead did it, in milliseconds since 1970 in UTC. |
| `text` | string | What it did and why, for a person, such as `left out #53: it does not say when it is done`. The lead wrote parts of it. The wording can change. |
| `is_new` | boolean | Whether nobody has gone to the conversation since. |

## The task of a lead

`by_lead` is a field of [one task](../status-json.md#one-task), and null for a task that no lead has made. It stays as it was when the task was made, also if the conversation is over or the project or the group gets another name. It has either `project` or `group`:

| Field | Type | Meaning |
| --- | --- | --- |
| `project` | string | The internal name of the project whose lead made the task. |
| `group` | string | The ID of the group whose lead made the task. |
| `label` | string | The name that was shown for that project or group. |
| `conversation` | number | The number of the conversation in which the lead made it. |
| `call` | string | The ID of the call with which the agent asked for it. One call makes at most one task. |
| `by_itself` | boolean | True if nobody has asked for the task or chosen it, because the lead [may add tasks](../lead.md#what-it-may-do-without-being-asked). Missing otherwise. |
| `reason` | string | Why the lead added it by itself, in its own words. Missing if nothing is known of that. |
