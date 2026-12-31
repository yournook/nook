# What the setup made

If the setup of a task left files that Git does not ignore, the details of the task have a section `Made by the setup` under `More`. Its item shows the lines that make Git ignore them:

```
/shelf.egg-info/
  Left out, except for files that change later
/node_modules/
  Left out, with everything that changes in it
```

`nook status <task-id>` has the same list, and `nook status <task-id> --json` has it as [`made_by_setup`](../status-json/made-by-setup.md).

- **They are no part of the change.** nook does not commit them, they stop no gate, and they are removed with the worktree. The task passes or fails as it would without them, and does not need you because of them.
- **Add the lines to the `.gitignore`** in the root of the repository, and commit it. The next task then has no such section. Without it, `git add --all` still adds the files, also when the agent runs it.
- **`except for files that change later`** means that a file is a part of the change once somebody changes it.
- **`with everything that changes in it`** is said of a directory that is too large to compare every file in it, or that has a repository of its own. If the agent has to change something in there, [let it commit that itself](../task-model.md#what-the-setup-made).
