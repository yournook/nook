# Several accounts

If you have two accounts of Claude Code or of Codex, for example one of your company and one of your own, Nook can keep a login for each. You choose which one new agents use, for example when the other one is at its limit. Nook never switches by itself, because you decide which account pays.

The login that the agent has without Nook is the account `default`. It is always there, and Nook leaves it as it is. There is one choice for each kind of agent, and it holds for all projects on the machine.

`u`, or a click on the usage in the last row of the board, opens the dialog with the accounts:

![The dialog with the accounts: Claude Code has the accounts default, which is at its limit, and work, and Codex has the account default](../images/terminal-ui/accounts.svg)

`●` marks the account that new agents use, and `›` the row that has the keys. Below the accounts are [all limits](usage.md#all-limits) of the chosen one, and what a change does.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, a click | Chooses a row |
| `enter`, a second click | Lets new agents use the account, or adds one in the row `+ add an account` |
| `e` | Gives the account another name |
| `D` | Removes the account, after a question |
| `r` | Asks every account for its usage |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

With more than one account of a kind, the last row of the board has the name of the chosen one, and [the details](details.md#what-was-asked) of a task say which account each run used:

![The board, whose last row has the name of the account and its usage](../images/terminal-ui/accounts-board.svg)

In a window of 80 columns, [the dialog](../images/terminal-ui/accounts-80-columns.svg) covers most of the board, and [the last row](../images/terminal-ui/accounts-board-80-columns.svg) has only one limit.

## Add an account

1. Choose `+ add an account` below the agent, and press `enter`.
2. Type a name with at most 20 characters. You can change it later.
3. Sign in. The agent does this itself, with `claude auth login` or `codex login`, in a terminal inside the dialog. If no browser opens, for example over SSH, open the address that the agent prints on any machine. A drag over it copies it.
4. Press `enter` to let new agents use the account, or `esc` to leave the choice as it is.

Only the program `claude` or `codex` itself signs in and out. Nook takes the command of your first agent that has this name, also as an absolute path, with the `[env]` of its project. Otherwise it takes the one in the `PATH` of your login shell. If there is none, the sign-in fails. Nook never signs in or out through a command with another name, because a script can use another login than that of the account.

`ctrl+g` or a click on `✕` cancels the sign-in. If it is cancelled, fails, or if nothing happens for 15 minutes, no account is left behind. The daemon keeps the terminal, but leaving `nook` cancels the sign-in too.

## What a choice changes

- **Every agent that starts afterwards uses the account:** the one of a new task, a retry, a fix, and a new conversation. Nothing has to be started again.
- **An agent that runs keeps its account.**
- **A resume uses the account in which the conversation began,** because Claude Code does not go on with it in another one. So a task that stopped at a limit waits for its own account. `t` says so, and `T` starts a new conversation with the chosen account. An [automatic retry](../resume.md#automatic-retries) follows the same rule: in the conversation it keeps the account, and in a new one it uses the chosen one. If Nook cannot read the accounts, the retry waits and says why, so that the conversation is not lost.
- **A limit is that of one account.** While one is at its limit, agents of another one can work.

An agent without a [`kind`](agents.md#the-kind-of-an-agent) follows the choice only if its command is `claude` or `codex`, or an absolute path that ends like this. OpenCode has only the login that it finds by itself.

## If the choice has no effect

If your login shell or the `[env]` of a `nook.toml` says which login an agent uses, that wins, as it did before there were accounts. The dialog and `nook account list` then name the variable and where it is set. These variables are:

| Agent | Variables |
|---|---|
| Claude Code | `CLAUDE_CONFIG_DIR`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY` |
| Codex | `CODEX_HOME`, `CODEX_API_KEY`, `CODEX_ACCESS_TOKEN` |

The last row of the board then names `default`, because Nook gives the agents of the shown project no account of its own.

A project that sets such a variable of your login shell to an empty text in its `[env]` has the choice again. The dialog and the list name the login shell only for the projects where it counts.

If the command of an agent is a script of your own, that script can choose the login itself, for example by setting `CLAUDE_CONFIG_DIR`. The choice in Nook has no effect then. Nook does not look into a script, so the dialog and `nook account list` say only that such a command may choose the login itself, and in which projects. Every agent of a project counts for that. To let Nook choose, use `claude` or `codex` as the `command`.

A sentence names at most three projects and says how many more there are. The dialog has at most 6 rows for all of these sentences, so that the accounts have room. If that is not enough, the last row refers to `nook account list`, which has every sentence. `nook account list --json` also has [every project](../status-json/accounts.md).

A conversation that began in another account than `default` cannot be resumed while such a variable is set. Nook does not look into the settings of the agent itself, so it does not see a login there, such as an `apiKeyHelper` in the `settings.json` of Claude Code.

## Remove an account

`D` asks first. Then Nook lets the agent sign out, with `claude auth logout` or `codex logout`, and deletes the home of the account with the conversations in it. If the account was the chosen one, new agents use `default`.

- An account that a running agent uses cannot be removed, and `default` never can.
- If the agent cannot sign out, the account stays, and the dialog says why. `nook account remove --without-sign-out` deletes it all the same. The login may stay valid then, so end it on the website of the account.
- A task whose conversation began in the account cannot be resumed anymore. The dialog of `t` says so and offers a new conversation. No other account takes over the old one.
- An agent that needs the account while it is being removed waits until that is over, at most about 30 seconds. If the account stays, the agent starts with it.
- If the daemon is stopped while it adds or removes an account, the next one finishes that. If it cannot, for example because the agent does not sign out, the account stays in the list as `left over`. No agent uses it, and `D` deletes it, also if the agent cannot sign out. A resume that needs it fails until then and says why.

## What the accounts share

Each account has a directory of its own, its home, in `~/.nook/accounts/`. Nook gives its path to the agent as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`. For `default`, it sets nothing.

A home gets links to your own settings, so that an agent works the same with each account. If you add one of these files later, the next agent has it too.

| Agent | What is shared, from `~/.claude` or `~/.codex` |
|---|---|
| Claude Code | `settings.json`, `CLAUDE.md`, `rules`, `skills`, `commands`, `agents`, `output-styles`, `hooks`, `plugins`, `keybindings.json` |
| Codex | `config.toml`, `hooks.json`, `AGENTS.md`, `AGENTS.override.md`, `prompts`, `rules`, `skills`, `plugins` |

The login, the conversations, and the memory of the agent are never shared. The MCP servers that you added to Claude Code for yourself are not either, because they are in a file that also says whose account it is. Add them in a repository with `.mcp.json`, or again in the account: `CLAUDE_CONFIG_DIR=<home> claude mcp add`.

Do not move a home. On macOS, Claude Code finds the login by the path.

## With commands

```sh
nook account add claude-code work     # signs in on this terminal
nook account list                     # has a * at the accounts that new agents use
nook account use claude-code work
nook account rename claude-code work company
nook account remove claude-code company
```

`claude` is short for `claude-code`. If a sign-in fails, `nook account add` leaves the last screen of the agent on your terminal, because only the agent says why. If something else ended it, for example because you cancelled it, the daemon stopped, or nothing happened for 15 minutes, nothing of it stays, because a code on it may still be valid. `nook account list --json` prints [an object](../status-json/accounts.md). With [`nook --host`](another-machine.md), the accounts are those of the other machine, and so is the sign-in.

An agent can list the accounts, but [cannot change them](../security-model.md#what-nook-protects).
