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

- Git must ignore `node_modules`. Otherwise it becomes a part of the change.
- Do not add `node_modules` to `shared`. A task that changes a dependency would change what the gates of the other tasks run.
- Each worktree gets a copy of `.env` and `.env.local`, if they exist when you run `nook init`.

## Gates

Each of the scripts `typecheck`, `lint`, `test`, and `build` in the `package.json` becomes a gate, such as `npm run lint`. A script that is missing gets none, and neither does the `test` that `npm init` writes. If there is a `tsconfig.json` and no script `typecheck`, the gate runs `tsc --noEmit`.

If your `tsconfig.json` has only `references`, `tsc --noEmit` checks no file. Add a script `typecheck` that runs `tsc --build`, and use it in the gate.

### In the sandbox of the agent

The agent runs in [a sandbox](../terminal-ui/agents.md#open-what-your-tools-need), and the `nook.toml` opens nothing more in it. The caches of the package managers are needed only for installing, which the setup does outside of it. If your tests start a server or need a database, set `sandbox_localhost = true`.

### Tests that watch the files

A gate has to end. The gate `test` sets `CI=true`, which makes programs such as Vitest and the one of Create React App run once.

A script with `--watch`, `--watchAll`, `watch`, or `nodemon` asks for watching itself. Its gate fails at once and says so, because no task should pass without its tests. Replace the command with one that ends, such as `npx --no-install jest`, and change the command in `args` as well.

Nook reads only the script itself, not the scripts that it starts or the settings of the test program. If a gate runs until its `timeout`, look for watching there.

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
| The settings of TypeScript, ESLint, Biome, Oxlint, Prettier, Jest, Vitest, Mocha, Next.js, and the package managers | Protected |
| `*.test.*`, `*.spec.*`, `*.snap`, `test.js`, `test.mjs`, `test.cjs`, `test.ts`, and everything in `__tests__`, `test`, and `tests` | Protected, but a task may add new ones |
| `package.json`, the lock files, `migrations`, and the settings of CI | High risk |

The `package.json` is a high risk because it has the scripts that the gates run. If the settings of your tests are in `vite.config.ts`, add that file to the first `[[protect]]`.
