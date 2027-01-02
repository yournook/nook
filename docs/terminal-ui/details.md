# The details of a task

A task that waits for you opens with [its review](review.md), and `w` shows all details. This page is about those.

The details open over the board. The list has everything you can look at, and the text beside or below it shows the chosen item. The most important item is chosen first: if the task needs you, the first reason [to look at](#why-a-task-needs-you), and otherwise the pull request or the log that is being written.

| Key | What it does |
|---|---|
| `j`, `k`, `down`, `up` | Moves in the list, or scrolls the text if the text has the keys |
| `l`, `right`, `enter` | Gives the keys to the text. On [another task or an issue](#what-a-task-depends-on) and on `More`, `enter` opens that. On a check of GitHub, it opens its page in the browser |
| `enter` in the text | Goes to [the next reason to look at](#why-a-task-needs-you) |
| `h`, `left` | Gives the keys back to the list |
| `g`, `G`, `home`, `end` | Goes to the first or the last item or line |
| `ctrl+d`, `ctrl+u` | Scrolls the text by half of its height, even from the list |
| `/`, `ctrl+f` | Finds something in the text, even from the list |
| `n`, `N` after `/` | Goes to the next or the previous line that has it, until `esc` ends the search |
| `n`, `N` in the text | If [several reasons](#why-a-task-needs-you) are about lines of this file, goes to the line of the next or the previous one |
| `n` | Starts a new task |
| `L` | Chooses a line of the changes for [a note](review.md#notes-on-lines) |
| `x` | Settles the chosen note on a line, or opens it again |
| `w` | Shows [the review](review.md) of a task that waits for you, and back |
| `i` | [Talks with the agent](talking.md): continues the conversation, or starts one about a task that has stopped |
| `a`, `r`, `s`, `C`, `E`, `f`, `t`, `T`, `U`, `c`, `p`, `m`, `X`, `D` | [Does something with the task](actions.md) |
| `o` | Chooses [what was asked](#what-was-asked) in every run, with what nook added |
| `O` | Opens the pull request of the task on GitHub, or its issue if it has no pull request or while what was asked is chosen |
| `e` | Shows the standard error of a log instead of its standard output, and back |
| `tab`, `shift+tab` | Opens the next or the previous task that needs you |
| `space`, `?`, `:` | As on the board |
| `q`, `esc` | Goes one step back: from the text to the list, and from the list to the task that you came from, or else to the board or the closed tasks |

Click an item to choose it. If it is another task, an issue, or `More`, the click opens it too. A click on the text gives it the keys, and a click on `✕` or outside closes the details. The wheel moves what is under the pointer.

Drag over the text or over the reason above it to [copy it](copying.md).

- After a recheck, a retry, or a conversation, the gates of the last run are shown first, and those of the earlier runs are under `More`. If no gate ran because a conversation [changed nothing](talking.md#a-conversation-about-a-task-that-has-stopped), the gates of the run before are first.
- `▸` in front of a line of the text marks the line that was found, or the one that the chosen signal is about.
- If a log has only a standard error, you see that.
- While a step runs, the text follows the end of its log as long as the end is in view. Scroll up to stay at a place, and press `G` to follow the log again.
- Of a patch over 64 MiB, only the beginning is shown.
- `More` stands for what you seldom need. `enter` or a click shows it at the end of the list: [what the agent did](#what-the-agent-did) and said, your decision, [the history](history.md), [what the task depends on](#what-a-task-depends-on) and where it started, [what still ran](left-running.md), what was pulled, [what the setup made](made-by-setup.md), the logs, and the gates of earlier runs. The log of a step that is running is always in the list.
- `Pulled while it ran` lists the branches that moved forward to what GitHub has, such as a `main` that you pulled, each with its old and new commit. They are [no reason to look at the task](../security-model.md#what-nook-protects).
- `2 commits by you` lists [the commits that you added](by-hand.md) and that the gates haven't seen. `In the worktree` says what isn't committed, and what else is in the way.
- `History  stopped 2 times` has [every stop and start](history.md) of the task. It is missing if the task has never stopped.

## Why a task needs you

If a task needs you, `Look at` lists [what there is to look at](../task-model.md#what-there-is-to-look-at), with all reasons for it, and [`Then`](actions.md#what-helps-first) in the rows below says what helps. Both are the same as in [`nook status <task-id>`](../status-json/needs-you.md).

```text
│ Look at  ━━────────  1 of 5                │ │  A login needs an email address and a password. │
│ ▸ Protected file changed  Specs are appro… │ │                                                 │
│   docs/spec/auth.md:20                     │ │ -After 5 failed attempts the account is locked  │
│ ● Protected file changed  Tests are not d… │ │▸+After 10 failed attempts in a minute, further  │
│   tests/legacy_login.rs                    │ │                                                 │
╰────────────────────────────────────────────╯ ╰─ Next ● Protected file changed  tests/legacy_l… ╯
```

- **What you have seen.** The bar has one part for each thing, thick for one that you have looked at and thin for one that you haven't. If there are too many for the room, only the numbers are there. In the list, `●` marks one that you haven't looked at and `○` one that you have. It counts as looked at once the text has shown it.
- **The next one** is in the lower line of the text. While the text has the keys, `enter` goes there, and so does a click on it. Once you have seen all of them, the line says `All looked at`, and what you can do then if there is room for it.
- **For how long.** The daemon [keeps what you have seen](../task-model.md#what-was-seen), also for your other devices. After a recheck, a retry, or a conversation, you have to look again. The same applies if something else was recorded about the reason, a check on GitHub failed again, or somebody asked for changes in another review.
- **What the text shows:** the log of the gate that failed, the change that a signal is about, the message of the agent, or the state of the pull request. If nook can't show something here, such as a file or a worktree, it names the path, and the machine if the task is on another one. To open the page of a check on GitHub in the browser, click it in the list or press `enter` there.
- **A long reason** is cut off above a log or a pull request. `The whole reason` below it in the list has all of it.
- **While the details are open,** the list follows the task, and what helps also follows the tasks that this one needs. If the reason that you have chosen goes away, the next one is chosen. If you have to correct the settings of nook first, nook checks every few seconds whether you did.
- **If nook doesn't know the cause,** it says so and names the log, and doesn't guess.

## What a task depends on

`Depends on` lists the tasks that have to be done before this one, and `Needed by` those that need this one, each with its number, its title, and its state. Until the task starts, they come right after what was asked. Afterwards they are under `More`.

- **Go to another task** with `enter` or a click. This also works for a closed task. `esc` goes back to the task before, with the same item chosen, through as many tasks as you opened. `✕` closes all of them, and `tab` goes to a task that needs you without a way back.
- **An issue that blocks the task's issue** and has no task is in `Depends on` as `Issue #9`.
- **`Where it started`** names the commit that the branch of the task started at and [the tasks whose changes that commit has](../task-model.md#where-a-task-starts). It is missing until the task has started.

## What the agent did

`What the agent did` is under `More`. Its heading says how many operations nook refused and how many others there were, in all runs together, such as `What the agent did  2 refused, 148 others`. `148+ others` means that there were more than the lists have, and `? others` that nook doesn't know how many. If the agent ran more than once, each line says to which run it belongs.

- **What nook refused comes first,** with `✗`, and with the rule and the reason below it. Choose one to read what the agent was told. You see the last 20 of each run. They stay when the logs are deleted.
- **`Every operation` has the list of a run,** one line for each: `✗` if nook refused it, its kind, and what it was about. Give it the keys with `l` to scroll, and find something in it with `/`. A line that is too long is cut off. `nook task log <id> --operations` prints the whole line, and how each operation ended.
- **It grows while the agent works,** and so does the number in the heading. The text follows the end, as it does for a log.
- **It is only what the agent says.** If the agent started a script, nook can't see what that script does.
- **If there is no list, the line says why:** the agent has no [kind](agents.md#the-kind-of-an-agent), agents of its kind can't tell what they do, its hooks didn't run, or the logs were deleted. None of these means that the agent did nothing.

## What was asked

`o` shows the prompt that you wrote. If the agent ran more than once, you see the prompt of every run, the last one first, each with the number of its run and its agent. The first line says how many runs there are, such as `2 runs, last one first · nook added text after the prompt`. Scroll down for the earlier ones.

- **In the order it was asked.** If you asked for more than one thing, the end of the text has one row for each part, the first one first: who wrote it, for which run, and its first line. The text of an issue is from `the issue`.
- **For the next run that nook starts by itself,** which is a retry or a resume after a usage limit, you can [add something](prompt.md). It is above the runs, under `From the user, for the next run`. Once that run has started, it is with that run.
- **The account.** If you have [several accounts](accounts.md) of an agent, or a run of the task used another one than `default`, each run says which one it used, such as `Run 1  claude  account work`.
- **What nook added.** An agent can get more than your prompt, because its `prompt` in `nook.toml` is [a text around it](agents.md), and because nook tells an agent that works alone [how to leave a note](notes.md). You read everything in the order in which the agent got it: what came before your prompt is above it, and what came after is below it:

  ```text
  nook added text after the prompt. See below.
  nook added before the prompt: /pstack:poteto-mode

  Use the new logger in the mailer

  nook added after the prompt:
  nook, which started you, adds this: nobody can answer you while you work. …
  ```

  The first line says that there is a text after the prompt, because that can be out of view. If the task is from an issue, the issue comes first, so the line also says if there is a text before the prompt.
- **A long text before the prompt.** In the last run, you see only its beginning, after `nook added before the prompt, see the whole text:`, so that the start of your prompt stays in view. The next item in the list has the rest. The earlier runs have no such item, so nothing is cut there.
- **The whole text.** If the agent of the last run got more than the prompt, `The whole text for the agent` is the next item in the list. It shows that text in one piece, with the prompt in its place. `nook status <task-id>` prints the whole text of every run.
- **A retry with a text.** The agent also got what you asked for before: the first prompt, with the text of the issue if there is one, and then what you added in earlier retries. Each part is under a heading that says what it is, and what you wrote last is at the end. The earlier parts count as text that nook added before the prompt, so the whole text has all of it.
- **A [resumed](resume.md) run** has the word `resumed` beside its agent. Before your text, nook tells the agent how the task stands. For the last run, a line mentions that, and the whole text has it. For an earlier run, you see it in full. If you wrote nothing, it says `It was resumed without a text from you.`, and what the agent got is below.
- **When nook can't tell the parts apart.** If your prompt isn't in the text as you wrote it, or is in there more than once, the first line says that the agent got another text, and the whole text is below the prompt.
- **The same prompt again.** If an earlier run had the same prompt as a later one, you see only the number of that run.
- **A fix.** The line above the prompt says what was to be fixed, such as `nook wrote this prompt to fix: conflict with main`. You confirmed that prompt before the fix started, unless nook asked the agent [before the gates](../task-model.md#a-conflict-with-the-base-branch). In that case, nobody confirmed it.
- **A conversation about a task that has stopped.** The prompt is the last one that you wrote. What nook told the agent is before and after it.
- **A conversation that you started without a prompt** says `No prompt was recorded`.
