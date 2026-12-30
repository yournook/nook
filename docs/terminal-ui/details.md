# The details of a task

The details open over the board. The list has everything there is to look at, and the text beside or below it shows what is chosen. The most important thing is chosen first: if the task needs you, the first reason [to look at](#why-a-task-needs-you), and otherwise the pull request or the log that is being written.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Moves in the list, or scrolls the text if it has the keys |
| `l`, `right`, `enter` | Gives the keys to the text. On [another task or an issue](#what-a-task-depends-on) and on `more`, `enter` opens that, and on a check of GitHub its page in the browser |
| `enter` in the text | Goes to [the next reason to look at](#why-a-task-needs-you) |
| `h`, `left` | Gives the keys back to the list |
| `g`, `G`, `home`, `end` | Goes to the first or the last item or line |
| `ctrl+d`, `ctrl+u` | Scrolls the text by half of its height, also from the list |
| `/` | Finds something in the text, also from the list |
| `n`, `N` after `/` | Goes to the next or the previous line that has it, until `esc` ends the search |
| `n` | Starts a new task |
| `i` | [Talks with the agent](talking.md): goes on with the conversation, or starts one about a task that has stopped |
| `a`, `r`, `s`, `C`, `E`, `f`, `t`, `T`, `U`, `c`, `p`, `m`, `X`, `D` | [Does something with the task](actions.md) |
| `o` | Chooses [what was asked](#what-was-asked) in every run, with what Nook added |
| `O` | Opens the pull request of the task on GitHub, or its issue if it has no pull request or while what was asked is chosen |
| `e` | Shows the standard error of a log instead of its standard output, and back |
| `tab`, `shift+tab` | Opens the next or the previous task that needs you |
| `space`, `?`, `:` | As on the board |
| `q`, `esc` | Goes one step back: from the text to the list, and from the list to the task that you came from, or else to the board or the closed tasks |

A click on an item chooses it, and also opens it if it is another task, an issue, or `more`. A click on the text gives it the keys, and a click on `✕` or outside closes the details. The wheel moves what is under the pointer.

A drag over the text or over the reason above it [copies it](copying.md).

- After a recheck, a retry, or a conversation, the gates of the last run are shown first, and those of the earlier runs are under `more`. If no gate ran because a conversation [changed nothing](talking.md#a-conversation-about-a-task-that-has-stopped), the gates of the run before are first.
- `▸` in front of a line of the text marks the line that was found, or the one that the chosen signal is about.
- If a log has only a standard error, that is shown.
- The log of a step that runs is followed while its end is in view. Scroll up to stay at a place, and press `G` to follow it again.
- Of a patch over 64 MiB, only the beginning is shown.
- `more` stands for what is seldom needed. `enter` or a click shows it at the end of the list: [what the agent did](#what-the-agent-did) and said, your decision, [the history](history.md), [what it depends on](#what-a-task-depends-on) and where it started, [what still ran](left-running.md), what was pulled, [what the setup made](made-by-setup.md), the logs, and the gates of earlier runs. The log of a step that runs is always in the list.
- `pulled while it ran` lists the branches that moved forward to what GitHub has, such as a `main` that you pulled, each with its old and new commit. They are [no reason to look at the task](../security-model.md#what-nook-protects).
- `2 commits by you` lists [the commits that you added](by-hand.md) and that the gates have not seen. `in the worktree` says what is not committed, and what else is in the way.
- `history  stopped 2 times` has [every stop and start](history.md) of the task. It is missing if the task has never stopped.

## How far a task is

The top line has the number of the task, [its issue](issues.md), and how long it has been in its state: `task 18 · #52 · 12m`. If Nook made the task because of [the label of the issue](issues.md#tasks-from-a-label), it is `sync #52`. The heading of the gates says which run it is, if there was more than one. Each retry, each fix, each recheck, and each [conversation about a task that has stopped](talking.md#a-conversation-about-a-task-that-has-stopped) is a run.

The row below has the steps, such as `✓ agent ─ ✓ gates ─ ? you ─ · PR`:

| Mark | The step |
|---|---|
| `·` | Not yet |
| `⠹`, which turns | Runs now |
| `?` | Waits for you |
| `✓` | Done |
| `✗` | Did not pass, also after you approved it, or you rejected it |
| `!` | Stopped with an error |
| `-` | Not needed: no one had to decide, or there is no gate |

`PR` is `✓` once the [pull request](pull-requests.md) can be merged now, and after it was merged. It is a dim `·` if there is none with the last commit, and a yellow one if a rule of GitHub, such as a required approval, or [a push by somebody else](pull-requests.md#after-the-pull-request-is-open) stops the merge. `▸` is for checks that run, and `?` for a pull request that needs you.

## Why a task needs you

If a task needs you, `look at` lists the reasons, and [`then`](actions.md#what-helps-first) in the rows below says what helps. Both are the same as in [`nook status <task-id>`](../status-json/needs-you.md).

```text
│ look at  ━━────────  1 of 5                │ │  A login needs an email address and a password. │
│ ▸ protected file changed  Specs are appro… │ │                                                 │
│   docs/spec/auth.md:20                     │ │ -After 5 failed attempts the account is locked  │
│ ● protected file changed  Tests are not d… │ │▸+After 10 failed attempts in a minute, further  │
│   tests/legacy_login.rs                    │ │                                                 │
╰────────────────────────────────────────────╯ ╰─ next ● protected file changed  tests/legacy_l… ╯
```

- **What you have seen.** The bar has one part for each reason, thick for one that you have looked at and thin for one that you have not. If there are too many for the room, only the numbers are there. In the list, `●` marks a reason that you have not looked at and `○` one that you have. You have looked at a reason once the text has shown it.
- **The next one** is in the lower line of the text. While the text has the keys, `enter` goes there. A click on it goes there too. Once you have seen all, the line says `all looked at`, and what you can do then if there is room for it.
- **For how long.** Nook remembers what you have seen until you leave `nook`. After a new commit, a recheck, a retry, or a conversation, you have to look again, and also if something else was recorded about the reason, a check on GitHub failed again, or somebody asked for changes in another review.
- **What the text shows:** the log of the gate that failed, the change that a signal is about, the message of the agent, or the state of the pull request. What Nook cannot show here, such as a file or a worktree, is named with its path, and with the machine if the task is on another one. A click on the page of a check on GitHub in the list, or `enter` there, opens it in the browser.
- **A long reason** is cut off above a log or a pull request. `the whole reason` below it in the list has all of it.
- **While the details are open,** the list follows the task, and what helps also follows the tasks that this one needs. If the reason that you have chosen goes away, the next one is chosen. If you have to correct the settings of Nook first, it looks every few seconds whether you did.
- **If Nook does not know the cause,** it says so and names the log, and does not guess.

## What a task depends on

`Depends on` lists the tasks that have to be done before this one, and `Needed by` those that need this one, each with its number, its title, and its state. They are right after what was asked until the task starts, and under `more` afterwards.

- **Go to another task** with `enter` or a click. This also works for a task that is closed. `esc` goes back to the task before, with the same item chosen, through as many tasks as you opened. `✕` closes all of them, and `tab` goes to a task that needs you without a way back.
- **An issue that blocks the one of the task** and has no task is in `Depends on` as `issue #9`.
- **`where it started`** names the commit that the branch of the task started at and [the tasks whose changes that has](../task-model.md#where-a-task-starts). It is missing until the task has started.

## What the agent did

`what the agent did` is under `more`. Its heading says how many operations Nook refused and how many others there were, in all runs together, such as `what the agent did  2 refused, 148 others`. With `148+ others` there were more than the lists have, and with `? others` Nook does not know how many. If the agent ran more than once, each line says to which run it belongs.

- **What Nook refused comes first,** with `✗`, and with the rule and the reason below it. Choose one to read what the agent was told. Of each run, the last 20 are there. They stay when the logs are deleted.
- **`every operation` has the list of a run,** one line for each: `✗` if Nook refused it, its kind, and what it was about. Give it the keys with `l` to scroll, and find something in it with `/`. A line that is too long is cut off. `nook task log <id> --operations` prints the whole one, and how each operation ended.
- **It grows while the agent works,** and so does the number in the heading. The end is followed as that of a log.
- **It is what the agent says.** Nook cannot see what a script does that the agent started.
- **If there is no list, the line says why:** the agent has no [kind](agents.md#the-kind-of-an-agent), agents of its kind cannot tell what they do, its hooks did not run, or the logs were deleted. None of these means that the agent did nothing.

## What was asked

`o` shows the prompt that you wrote. If the agent ran more than once, the prompt of every run is there, the last one first, each with the number of its run and its agent. The first line says how many runs there are, such as `2 runs, last one first · Nook added text after the prompt`. Scroll down for the earlier ones.

- **In the order it was asked.** If you asked for more than one thing, the end of the text has one row for each part, the first one first: who wrote it, for which run, and its first line. The text of an issue is from `the issue`.
- **For the next run that Nook starts by itself,** a retry or a resume after a usage limit. What you [added for it](prompt.md) is above the runs, under `from the user, for the next run`. Once that run has started, it is with it.
- **The account.** If you have [several accounts](accounts.md) of an agent, or a run of the task used another one than `default`, each run says which one it used, such as `run 1  claude  account work`.
- **What Nook added.** An agent can get more than your prompt, because its `prompt` in `nook.toml` is [a text around it](agents.md), and because Nook tells an agent that works alone [how to leave a note](notes.md). What came before your prompt is above it, and what came after is below it, so you read both in the order in which the agent got them:

  ```text
  Nook added text after the prompt. See below.
  Nook added before the prompt: /pstack:poteto-mode

  Use the new logger in the mailer

  Nook added after the prompt:
  Nook, which started you, adds this: nobody can answer you while you work. …
  ```

  The first line says that there is a text after the prompt, because that can be out of view. If the task is from an issue, the issue comes first, so the line also says if there is a text before the prompt.
- **A long text before the prompt.** In the last run only its beginning is there, after `Nook added before the prompt, see the whole text:`, so that the start of your prompt stays in view. The next item in the list has the rest. The earlier runs have no such item, so nothing is cut there.
- **The whole text.** If the agent of the last run got more than the prompt, `the whole text for the agent` is the next item in the list. It shows that text as one piece, with the prompt in its place. `nook status <task-id>` prints the whole text of every run.
- **A retry with a text.** The agent also got what you asked for before: the first prompt, with the text of the issue if there is one, and then what you added in earlier retries. Each part is under a heading that says what it is, and what you wrote last is at the end. This counts as text that Nook added before the prompt, so the whole text has all of it.
- **A [resumed](resume.md) run** has the word `resumed` beside its agent. Before your text, Nook tells the agent how the task stands. For the last run, a line says so and the whole text has it. For an earlier run, it is there in full. If you wrote nothing, it says `It was resumed without a text from you.`, and what the agent got is below.
- **When the parts cannot be told apart.** If your prompt is not in the text as you wrote it, or is in there more than once, the first line says that the agent got another text, and the whole text is below the prompt.
- **The same prompt again.** If an earlier run had the same prompt as a later one, only the number of that run is there.
- **A fix.** The line above the prompt says what was to be fixed, such as `Nook wrote this prompt to fix: conflict with main`. You confirmed that prompt before the fix started, unless Nook asked the agent [before the gates](../task-model.md#a-conflict-with-the-base-branch). Then nobody did.
- **A conversation about a task that has stopped.** The prompt is the last one that you wrote. What Nook told the agent is before and after it.
- **A conversation that you started without a prompt** says `No prompt was recorded`.
