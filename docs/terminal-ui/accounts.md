# Several accounts

If you have two accounts of Claude Code, of Codex, or of a provider that you use with [OpenCode](#opencode), for example a company account and your own, nook can keep a login for each. You choose which one new agents use, for example when the other one is at its limit. nook never switches by itself, because you decide which account pays.

The login that the agent has without nook is the account `default`. It is always there, and nook doesn't change it. You make one choice for each kind of agent, and it applies to all projects on the machine.

Press `u`, or click the usage in the last row of the board, to open the dialog with the accounts.

`●` marks the account that new agents use, and `›` the selected row. Below the accounts are [all limits](usage.md#all-limits) of the chosen one, and what a change does.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up`, a click | Chooses a row |
| `enter`, a second click | Lets new agents use the account, or adds one in the row `+ Add an account` |
| `e` | Gives the account another name |
| `D` | Removes the account, after a question |
| `r` | Asks every account for its usage |
| `u`, `q`, `esc`, a click on `✕` or outside | Closes the dialog |

If you have more than one account of a kind, the last row of the board shows the name of the chosen one (not for [OpenCode](#opencode)), and [the details](details.md#what-was-asked) of a task say which account each run used.

In a window of 80 columns, the dialog covers most of the board, and the last row has only one limit.

## Add an account

1. Choose `+ Add an account` below the agent, and press `enter`.
2. Type a name with at most 20 characters. You can change it later.
3. Sign in. The agent does this itself, with `claude auth login`, `codex login`, or `opencode auth login --standalone`, in a terminal inside the dialog. If no browser opens, for example over SSH, open the address that the agent prints on any machine. Drag over the address to copy it.
4. Press `enter` to let new agents use the account, or `esc` to leave the choice as it is.

Only the program `claude`, `codex`, or `opencode` itself signs in and out. If one of your agents has this command, or an absolute path to it, nook uses the first such command, with the `[env]` of its project. Otherwise it uses the program in the `PATH` of your login shell. If there is none, the sign-in fails. nook never signs in or out through a command with another name, because a script can use a different login than that of the account.

To cancel the sign-in, press `ctrl+g` or click `✕`. If the sign-in is canceled or fails, or if nothing happens for 15 minutes, no account is left behind. The daemon keeps the terminal, but leaving `nook` cancels the sign-in too.

## What a choice changes

- **Every agent that starts afterwards uses the account:** that of a new task, a retry, a fix, or a new conversation. You don't have to restart anything.
- **An agent that is already running keeps its account.**
- **A resume uses the account in which the conversation began,** because Claude Code doesn't continue it in another one. So a task that stopped at a limit waits for its own account. `t` tells you so, and `T` starts a new conversation with the chosen account. An [automatic retry](../resume.md#automatic-retries) follows the same rule: it keeps the account if it continues the conversation, and uses the chosen one if it starts a new one. If nook can't read the accounts, the retry waits and says why, so that the conversation isn't lost.
- **A limit applies to one account.** While one is at its limit, agents of another one can work.

An agent without a [`kind`](agents.md#the-kind-of-an-agent) follows the choice only if its command is `claude`, `codex`, or `opencode`, or an absolute path that ends like this.

## If the choice has no effect

If your login shell or the `[env]` of a `nook.toml` determines which login an agent uses, that wins, as it did before there were accounts. The dialog and `nook account list` then name the variable and where it is set. These variables are:

| Agent | Variables |
|---|---|
| Claude Code | `CLAUDE_CONFIG_DIR`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY` |
| Codex | `CODEX_HOME`, `CODEX_API_KEY`, `CODEX_ACCESS_TOKEN` |
| OpenCode | `OPENCODE_DB` |

A key such as `ANTHROPIC_API_KEY` is not in the list for OpenCode, because OpenCode uses a saved login first. If the account has no login for a provider, OpenCode can still use the key.

The last row of the board then names `default`, because nook gives the agents of the shown project no account of its own.

If a project sets such a variable of your login shell to an empty text in its `[env]`, it follows the choice again. With an empty `OPENCODE_DB`, choose an account that you added: OpenCode doesn't start with an empty one, and for `default` nook leaves the variable as it is. The dialog and the list name the login shell only for the projects where it counts.

If the command of an agent is a script of your own, that script can choose the login itself, for example by setting `CLAUDE_CONFIG_DIR`. The choice in nook then has no effect. nook doesn't look into a script, so the dialog and `nook account list` say only that such a command may choose the login itself, and in which projects. This covers every agent of a project. To let nook choose, use `claude`, `codex`, or `opencode` as the `command`.

A sentence names at most three projects and says how many more there are. The dialog has at most 6 rows for all of these sentences, so that there is room for the accounts. If that isn't enough, the last row refers to `nook account list`, which has every sentence. `nook account list --json` also has [every project](../status-json/accounts.md).

While such a variable is set, you can't resume a conversation that began in an account other than `default`. nook doesn't look into the settings of the agent itself, so it doesn't notice a login there, such as an `apiKeyHelper` in the `settings.json` of Claude Code.

## Remove an account

`D` asks first. Then nook lets the agent sign out, with `claude auth logout` or `codex logout`, and deletes the home of the account with the conversations in it. If the account was the chosen one, new agents use `default`. [OpenCode](#opencode) can't sign out like this, so its logins are only deleted here.

- You can't remove an account that a running agent uses, and you can never remove `default`.
- If the agent can't sign out, the account stays, and the dialog says why. `nook account remove --without-sign-out` deletes it anyway. The login may stay valid then, so end it on the website of the account.
- If the conversation of a task began in the account, you can't resume that task anymore. The dialog of `t` says so and offers a new conversation. No other account takes over the old one.
- If an agent needs the account while it is being removed, the agent waits until that is over, at most about 30 seconds. If the account stays, the agent starts with it.
- If the daemon is stopped while it adds or removes an account, the next daemon finishes that. If it can't, for example because the agent doesn't sign out, the account stays in the list as `Left over`. No agent uses it, and `D` deletes it even if the agent can't sign out. Until then, a resume that needs the account fails and says why.

## What the accounts share

Each account has its own directory, its home, in `~/.nook/accounts/`. nook passes the path to the agent as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`. OpenCode gets the path of a database in the home as `OPENCODE_DB`. For `default`, nook sets nothing.

A home gets links to your own settings, so that an agent works the same with each account. If you add one of these files later, the next agent has it too.

| Agent | What is shared, from `~/.claude` or `~/.codex` |
|---|---|
| Claude Code | `settings.json`, `CLAUDE.md`, `rules`, `skills`, `commands`, `agents`, `output-styles`, `hooks`, `plugins`, `keybindings.json` |
| Codex | `config.toml`, `hooks.json`, `AGENTS.md`, `AGENTS.override.md`, `prompts`, `rules`, `skills`, `plugins` |

OpenCode needs no links: only its logins and conversations are in the database, and it finds everything else in the usual places.

The login, the conversations, and the memory of the agent are never shared. Neither are the MCP servers that you added to Claude Code for yourself, because they are in a file that also says whose account it is. Add them in a repository with `.mcp.json`, or again in the account: `CLAUDE_CONFIG_DIR=<home> claude mcp add`.

Don't move a home. On macOS, Claude Code finds the login by the path.

## OpenCode

**Not tried with real logins.** nook was tested with a program that behaves as [these findings](../agent-behavior.md#410-more-than-one-login) say. The sign-in of the real OpenCode 2.6.7 was tried only with a made-up key, on macOS, and only touched the database of the account.

- **An account is a set of logins.** OpenCode can have a login for each of several providers, and an account of nook has all of those that you add in it. One sign-in adds one login. For another provider in the same account, run `OPENCODE_DB=<home>/opencode.db XDG_DATA_HOME=<home>/data XDG_STATE_HOME=<home>/state opencode auth login --standalone`, where `<home>` is the directory of the account in `~/.nook/accounts/`. An account doesn't get the logins that you have from OpenCode 1.
- **Your own `opencode` stays as it is.** nook doesn't use `opencode auth switch`, because that also changes which login OpenCode uses in your terminal.
- **It has to be OpenCode 2.** OpenCode 1 doesn't know the variable, so a sign-in would replace your own login. nook asks the program `opencode` for its version before each sign-in, and before each run with an account that you added. If that isn't version 2, or if there is no answer within 30 seconds, nook starts nothing and says why. With `default`, it doesn't ask. It doesn't ask a command with another name either, such as a script or `opencode2`, so make sure yourself that it starts OpenCode 2. The dialog names it, like every script.
- **An agent needs `--standalone` in its `args`** to work with an account that you added, even without a `kind`. Otherwise, a server in the background could run the agent with your own login.
- **nook doesn't know its usage.** The dialog lists the accounts without numbers and says so. The last row of the board doesn't name OpenCode at all.
- **Its conversations stay in the account in which they began.** nook [can't resume them](agents.md#opencode) yet. A run from before you had several accounts belongs to `default`.
- **Removing an account deletes its logins and conversations.** OpenCode signs out of only one login at a time, and has to be told which one. So the logins may stay valid. End them on the websites of the providers.
- **A command of the agent that starts `opencode` itself** uses your own logins, not those of the account. The plugin of nook takes `OPENCODE_DB` away from the commands, or gives them the value that your login shell sets. An agent without `kind = "opencode"` has no plugin, so its commands work in the account. If one of them starts the server in the background there, your own `opencode` uses that server too, until you run `opencode service stop`. So give the agent the kind.

## With commands

```sh
nook account add claude-code work     # signs in on this terminal
nook account list                     # has a * at the accounts that new agents use
nook account use claude-code work
nook account rename claude-code work company
nook account remove claude-code company
```

`claude` is short for `claude-code`. If a sign-in fails, `nook account add` leaves the last screen of the agent on your terminal, because only the agent says why. If something else ended it, for example because you canceled it, the daemon stopped, or nothing happened for 15 minutes, that screen is cleared, because a code on it may still be valid. `nook account list --json` prints [an object](../status-json/accounts.md). With [`nook --host`](another-machine.md), the accounts are those of the other machine, and so is the sign-in.

An agent can list the accounts, but [can't change them](../security-model.md#what-nook-protects).
