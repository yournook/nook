# What the setup made

If the setup of a task left files that Git doesn't ignore, the details of the task have a section `Made by the setup` under `More`. Its item shows the lines that make Git ignore them:

```
/shelf.egg-info/
  Left out, except for files that change later
/node_modules/
  Left out, with everything that changes in it
```

`nook status <task-id>` has the same list, and `nook status <task-id> --json` has it as [`made_by_setup`](../status-json/made-by-setup.md).

- **They are not part of the change.** nook doesn't commit them, they stop no gate, and they are removed with the worktree. The task passes or fails as it would without them, and doesn't need you because of them.
- **Add the lines to the `.gitignore`** in the root of the repository, and commit it. The next task then has no such section. Without the lines, `git add --all` still adds the files, even when the agent runs it.
- **`except for files that change later`** means that a file becomes part of the change once somebody changes it.
- **`with everything that changes in it`** means that the directory is too large to compare every file in it, or that it has its own repository. If the agent has to change something in there, [let it commit that itself](../task-model.md#what-the-setup-made).
