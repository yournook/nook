# Several accounts

If you have two accounts of Claude Code, of Codex, or of a provider that you use with [OpenCode](#opencode), for example one of your company and one of your own, Nook can keep a login for each. You choose which one new agents use, for example when the other one is at its limit. Nook never switches by itself, because you decide which account pays.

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

With more than one account of a kind, the last row of the board has the name of the chosen one (not for [OpenCode](#opencode)), and [the details](details.md#what-was-asked) of a task say which account each run used:

![The board, whose last row has the name of the account and its usage](../images/terminal-ui/accounts-board.svg)

In a window of 80 columns, [the dialog](../images/terminal-ui/accounts-80-columns.svg) covers most of the board, and [the last row](../images/terminal-ui/accounts-board-80-columns.svg) has only one limit.

## Add an account

1. Choose `+ add an account` below the agent, and press `enter`.
2. Type a name with at most 20 characters. You can change it later.
3. Sign in. The agent does this itself, with `claude auth login`, `codex login`, or `opencode auth login`, in a terminal inside the dialog. If no browser opens, for example over SSH, open the address that the agent prints on any machine. A drag over it copies it.
4. Press `enter` to let new agents use the account, or `esc` to leave the choice as it is.

Only the program `claude`, `codex`, or `opencode` itself signs in and out. Nook takes the command of your first agent that has this name, also as an absolute path, with the `[env]` of its project. Otherwise it takes the one in the `PATH` of your login shell. If there is none, the sign-in fails. Nook never signs in or out through a command with another name, because a script can use another login than that of the account.

`ctrl+g` or a click on `✕` cancels the sign-in. If it is cancelled, fails, or if nothing happens for 15 minutes, no account is left behind, unless a [server of OpenCode](#opencode) does not end. The daemon keeps the terminal, but leaving `nook` cancels the sign-in too.

## What a choice changes

- **Every agent that starts afterwards uses the account:** the one of a new task, a retry, a fix, and a new conversation. Nothing has to be started again.
- **An agent that runs keeps its account.**
- **A resume uses the account in which the conversation began,** because Claude Code does not go on with it in another one. So a task that stopped at a limit waits for its own account. `t` says so, and `T` starts a new conversation with the chosen account. An [automatic retry](../resume.md#automatic-retries) follows the same rule: in the conversation it keeps the account, and in a new one it uses the chosen one. If Nook cannot read the accounts, the retry waits and says why, so that the conversation is not lost.
- **A limit is that of one account.** While one is at its limit, agents of another one can work.

An agent without a [`kind`](agents.md#the-kind-of-an-agent) follows the choice only if its command is `claude`, `codex`, or `opencode`, or an absolute path that ends like this.

## If the choice has no effect

If your login shell or the `[env]` of a `nook.toml` says which login an agent uses, that wins, as it did before there were accounts. The dialog and `nook account list` then name the variable and where it is set. These variables are:

| Agent | Variables |
|---|---|
| Claude Code | `CLAUDE_CONFIG_DIR`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY` |
| Codex | `CODEX_HOME`, `CODEX_API_KEY`, `CODEX_ACCESS_TOKEN` |
| OpenCode | `OPENCODE_DB` |

A key such as `ANTHROPIC_API_KEY` is not among those of OpenCode, because it takes a saved login first. For a provider without a login in the account, it can still use the key.

The last row of the board then names `default`, because Nook gives the agents of the shown project no account of its own.

A project that sets such a variable of your login shell to an empty text in its `[env]` has the choice again. The dialog and the list name the login shell only for the projects where it counts.

If the command of an agent is a script of your own, that script can choose the login itself, for example by setting `CLAUDE_CONFIG_DIR`. The choice in Nook has no effect then. Nook does not look into a script, so the dialog and `nook account list` say only that such a command may choose the login itself, and in which projects. Every agent of a project counts for that. To let Nook choose, use `claude`, `codex`, or `opencode` as the `command`.

A sentence names at most three projects and says how many more there are. The dialog has at most 6 rows for all of these sentences, so that the accounts have room. If that is not enough, the last row refers to `nook account list`, which has every sentence. `nook account list --json` also has [every project](../status-json/accounts.md).

A conversation that began in another account than `default` cannot be resumed while such a variable is set. Nook does not look into the settings of the agent itself, so it does not see a login there, such as an `apiKeyHelper` in the `settings.json` of Claude Code.

## Remove an account

`D` asks first. Then Nook lets the agent sign out, with `claude auth logout` or `codex logout`, and deletes the home of the account with the conversations in it. If the account was the chosen one, new agents use `default`. [OpenCode](#opencode) cannot sign out like this, so its logins are only deleted here.

- An account that a running agent uses cannot be removed, and `default` never can.
- If the agent cannot sign out, the account stays, and the dialog says why. `nook account remove --without-sign-out` deletes it all the same. The login may stay valid then, so end it on the website of the account.
- A task whose conversation began in the account cannot be resumed anymore. The dialog of `t` says so and offers a new conversation. No other account takes over the old one.
- An agent that needs the account while it is being removed waits until that is over, at most about 30 seconds. If the account stays, the agent starts with it.
- If the daemon is stopped while it adds or removes an account, the next one finishes that. If it cannot, for example because the agent does not sign out, the account stays in the list as `left over`. No agent uses it, and `D` deletes it, also if the agent cannot sign out. Only a [server of OpenCode](#opencode) that does not end keeps it there. A resume that needs it fails until then and says why.

## What the accounts share

Each account has a directory of its own, its home, in `~/.nook/accounts/`. Nook gives its path to the agent as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, and to OpenCode the path of a database in it as `OPENCODE_DB`. For `default`, it sets nothing.

A home gets links to your own settings, so that an agent works the same with each account. If you add one of these files later, the next agent has it too.

| Agent | What is shared, from `~/.claude` or `~/.codex` |
|---|---|
| Claude Code | `settings.json`, `CLAUDE.md`, `rules`, `skills`, `commands`, `agents`, `output-styles`, `hooks`, `plugins`, `keybindings.json` |
| Codex | `config.toml`, `hooks.json`, `AGENTS.md`, `AGENTS.override.md`, `prompts`, `rules`, `skills`, `plugins` |

OpenCode needs no links: only its logins and conversations are in the database, and it finds everything else where it always is.

The login, the conversations, and the memory of the agent are never shared. The MCP servers that you added to Claude Code for yourself are not either, because they are in a file that also says whose account it is. Add them in a repository with `.mcp.json`, or again in the account: `CLAUDE_CONFIG_DIR=<home> claude mcp add`.

Do not move a home. On macOS, Claude Code finds the login by the path.

## OpenCode

**Not tried with real logins.** Nook was tested with a program that behaves as [these findings](../agent-behavior.md#410-more-than-one-login) say, and with made-up logins. Whether the sign-in of the real OpenCode keeps to the account was not tried either. So look at `opencode auth list` in your own terminal after you added the first account: nothing new may be there.

- **An account is a set of logins.** OpenCode can have a login for each of several providers, and an account of Nook has all of those that you add in it. One sign-in adds one login. For another provider in the same account, run `OPENCODE_DB=<home>/opencode.db XDG_STATE_HOME=<home>/state opencode auth login`, where `<home>` is the directory of the account in `~/.nook/accounts/`.
- **Your own `opencode` stays as it is.** Nook does not use `opencode auth switch`, because that also changes which login OpenCode uses in your terminal.
- **It has to be OpenCode 2.** OpenCode 1 does not know the variable, so a sign-in would replace your own login. Nook asks the program `opencode` for its version before each sign-in, and before each run with an account that you added. If that is not version 2, or if there is no answer within 30 seconds, nothing is started, and Nook says why. With `default`, nothing is asked. A command with another name, such as a script or `opencode2`, is not asked either, so make sure yourself that it starts OpenCode 2. The dialog names it, like every script.
- **An agent needs `--standalone` in its `args`,** also without a `kind`, if it is to work with an account that you added. Without it, a server in the background could run the agent with your own login.
- **Nook does not know its usage.** The dialog lists the accounts without numbers and says so. The last row of the board does not name OpenCode at all.
- **Its conversations stay in the account in which they began.** Nook [cannot resume them](agents.md#opencode) yet. A run from before you had several accounts belongs to `default`.
- **Removing an account deletes its logins and conversations.** OpenCode signs out only of one login at a time, which it has to be told. So the logins may stay valid. End them on the websites of the providers. A sign-in can leave a server of OpenCode running that has the login. Nook ends it after the sign-in, and tries again before it removes the account, with `opencode service stop`. If that fails, the account stays, and the dialog says why. After a sign-in that you cancelled or that failed, it stays as `left over`. `nook account remove --without-sign-out` deletes it all the same, and then the server can run until you restart the machine. If you cancel a sign-in in its first moments, its server may still be starting, and Nook does not know of it.
- **A command of the agent that starts `opencode` itself** gets `OPENCODE_DB` too, so it uses the account of the agent. If it starts the server in the background, for example with `opencode service start`, your own `opencode` finds that server as well, and works with the logins of the account until you run `opencode service stop`.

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
