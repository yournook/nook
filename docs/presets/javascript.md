# JavaScript and TypeScript

If the top directory of a repository has a `package.json`, `nook init` writes a `nook.toml` for JavaScript or TypeScript. `nook init --preset javascript` does so without asking. Nook looks only at the top directory, not at the packages below it.

## Setup

The lock file decides which package manager prepares each worktree and runs the scripts. If there are several, the first one in this table counts.

| Lock file | Setup |
|---|---|
| `pnpm-lock.yaml` | `pnpm install --frozen-lockfile` |
| `yarn.lock` | `yarn install` |
| `bun.lock`, `bun.lockb` | `bun install --frozen-lockfile` |
| `package-lock.json`, `npm-shrinkwrap.json` | `npm ci` |
| None | `npm install --no-package-lock` |

- Let Git ignore `node_modules`. The one that the setup makes [is left out of the change](../task-model.md#what-the-setup-made) in any case, and the details of the task name the line for the `.gitignore`. But an agent that runs `git add --all` would commit it.
- Do not add `node_modules` to `shared`. A task that changes a dependency would change what the gates of the other tasks run.
- Each worktree gets a copy of `.env` and `.env.local`, if they exist when you run `nook init`.
- `reclaim` has `dist` and `node_modules`, so Nook [removes them](../security-model.md#what-nook-protects) from the worktree of a task that nobody has gone on with for a while. The setup runs again before the next run.

## Gates

Each of the scripts `typecheck`, `lint`, `test`, and `build` in the `package.json` becomes a gate, such as `npm run lint`. A script that is missing gets none, and neither does the `test` that `npm init` writes. If there is a `tsconfig.json` and no script `typecheck`, the gate runs `tsc --noEmit`.

If your `tsconfig.json` has only `references`, `tsc --noEmit` checks no file. Add a script `typecheck` that runs `tsc --build`, and use it in the gate.

### In the sandbox of the agent

The agent runs in [a sandbox](../terminal-ui/agents.md#open-what-your-tools-need), and the `nook.toml` opens nothing more in it. The caches of the package managers are needed only for installing, which the setup does outside of it. If your tests start a server or need a database, set `sandbox_localhost = true`. Codex does not start with that key, so there the agent cannot run such tests.

### Tests that watch the files

A gate has to end. The gate `test` sets `CI=true`, which makes programs such as Vitest and the one of Create React App run once.

A script with `--watch`, `--watchAll`, `watch`, or `nodemon` asks for watching itself. Its gate fails at once and says so, because no task should pass without its tests. Replace the command with one that ends, such as `npx --no-install jest`, and change the command in `args` as well.

Nook reads only the script itself, not the scripts that it starts or the settings of the test program. If a gate runs until its `timeout`, look for watching there.

### Faster tools

Each task runs the gates in a worktree of its own without a warm cache, so a slow check adds to every task. The gates run the scripts of your project. The `nook.toml` also has these faster gates as a comment:

| Tool | In place of |
|---|---|
| Oxfmt | Prettier |
| Oxlint | The slow rules of ESLint |
| TypeScript 7 | An earlier version of TypeScript |
| Vitest with `--no-isolate` | Vitest with a new environment for each file |

Their results are not always the same as those of the tools that you use, so compare them on your default branch first. To use one, add it to the `devDependencies`, remove the `#` signs, and take away the gate that it replaces. The commands start with `npx --no-install`. Change that if you use another package manager.

With `--no-isolate`, tests that share state can fail at random. If a gate has another result on the same commit, Nook [marks it as flaky](../security-model.md#what-nook-protects), and a person has to look at the task.

### Mutation testing

A gate with [StrykerJS](https://stryker-mutator.io) is in the file as a comment. It changes the code in the files of the task and tells whether a test notices. To use it:

1. Install StrykerJS, and set `thresholds.break` in its settings. Without it, the gate always passes.
2. Add `.stryker-tmp/` and `reports/` to the `.gitignore`.
3. Remove the `#` signs.

It changes no tests, no settings, and no declarations (`*.d.ts`). StrykerJS reads the names of the files as patterns, so it leaves out a file with brackets in its name, such as `[id].tsx`.

## Next.js

If `next` is a dependency, there are two differences:

- Without a script `build`, the gate runs `next build`.
- Without a script `typecheck`, there is no gate for `tsc`. The build checks the types, and `tsc` needs `next-env.d.ts`, which a new worktree does not have before the first build.

`next build` writes files. A gate that runs after it does not start if Git sees a change, so prepare the repository once:

1. Add `.next/`, `out/`, and `next-env.d.ts` to the `.gitignore`.
2. Run `next build`. It can change the `tsconfig.json`.
3. Commit the `tsconfig.json` if it changed.

## Files that need a person

| Files | Rule |
|---|---|
| The settings of TypeScript, ESLint, Biome, Oxlint, Oxfmt, Prettier, Jest, Vitest, Mocha, Playwright, Cypress, StrykerJS, Next.js, and the package managers | Protected |
| `*.snap`, and everything in `__snapshots__`, `__fixtures__`, and `fixtures` | Protected, but a task may add new ones |
| `package.json`, the lock files, `migrations`, and the settings of CI | High risk |

The test files are not protected, because Nook compares the tests in them. A task that [weakens or focuses a test](../security-model.md#what-nook-protects) needs a person, and one that only adds or renames tests does not. [What this does not see](../security-model.md#what-nook-does-not-protect-against) is listed under weak tests. To see every changed test file, add a `[[protect]]` rule for `**/*.test.*` with `added = false`.

The `package.json` is a high risk because it has the scripts that the gates run. If the settings of your tests are in `vite.config.ts`, add that file to the first `[[protect]]`.
