# What the agent tells you

Nobody can answer an agent that works alone, so it reports what it found out in its last message. The details have that message for every run, the last one first, in `More` under `What the agent said`. `nook task message <task-id>` prints it, and `--run 1` prints that of the first run.

If the agent has something that needs a person, it can leave a **note** in that message: something that it found outside its task, or a decision that it couldn't make. The task then needs you, even if every gate passed. The card says `Note:` with the first line of the note, and the details show all of it.

- **`a` says that you have read it.** The task is then Passed, and nook pushes it and opens its [pull request](pull-requests.md), as it would without the note. Nothing is pushed before that. The note itself isn't in the pull request.
- **Other answers.** `r` rejects the task, so that the agent can do it again. `i` in the details starts [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped), in which nook gives the agent the note.
- **A note stays until you decide.** `c` and another run don't remove it. If a gate did not pass, the task is Failed as always, the card has `Note` in front of the reason, and the note is in the details.
- **The agent wrote it,** and it can be wrong. It never makes a task pass.
- **How the agent knows.** nook adds a short text at the end of what it gives every agent that works alone. You can see it under [What was asked](details.md#what-was-asked). It tells the agent to end its last message with this if it has something for you, and to leave it out otherwise:

  ```text
  <nook-note>
  A retry can hang in the mailer.
  </nook-note>
  ```

- **An agent that [solved a conflict](../task-model.md#a-conflict-with-the-base-branch)** in the same run writes another last message. If that one has a note, only that note counts. If it has none, the earlier one counts.
- **In a conversation,** nook adds no such text and looks for no note, because the agent can ask you directly.
- **If the agent gets the format wrong,** for example by leaving out the last line, nook still shows what is there as a note and says that it is a guess.
- **What counts as the last message** is the end of what the agent printed, at most 16 KiB. `claude --print` prints nothing else. If an agent prints everything that it does, you see the end of that, and the log has the rest. nook looks for a note only in what counts as the last message, and not in a prompt that the agent printed. It keeps at most 4 KiB of a note. If something was cut, the details say so.

You can't turn off or change the text, because nook reads exactly this format.

## When everything is done

An agent that was told that [its time was nearly over](agents.md#the-time-limit) ends because nook asked it to. nook then asks it, and each one after it, to end its last message with this line once everything is done:

```text
<nook-done/>
```

- **It counts only as the last line, alone.** It can follow a note about something else. In a sentence, or with something after it, it says nothing.
- **Without it, the work counts as unfinished.** nook goes on with the task or asks you to look at it, as [the time limit](agents.md#the-time-limit) describes. What is missing belongs in the rest of the message, and not in a note: a note stays until you decide, also if the next run finishes the work.
- **It never makes a task pass.** The gates and everything else that nook looks at still decide. A note still needs you, also if it is from a run before the work was done.
- **Nobody else is asked for it.** In a run whose agent was not told, and where no work is unfinished, the line has no meaning.

## An issue from a note

A note is often about something that needs its own issue. `I` opens one on GitHub from the note that is chosen in the details, or else from the last note of the task that has no issue yet. `:issue` does the same.

- **nook fills in the title and the text.** The title is the first line of the note. The text is the whole note, followed by a line that says which task and which run it comes from, its branch, and its pull request if it has one in the same repository. If the note was cut, the text says so. You can change both, and `tab` goes from one to the other.
- **You see what is sent.** The dialog shows the repository, and that anyone who can read it can read the issue. The title and the text are sent as the dialog shows them, without the spaces around the title. `up` and `down` in the text go through all of it.
- **Paths on your machine.** If the title or the text names a path in your home folder, such as `/Users/mika/app/log.txt`, the dialog says so in a line that begins with `!`, while you type. You can still send it.
- **Nothing is sent before `enter`.** nook never opens an issue on its own. `esc` closes the dialog, and nothing is sent.
- **Once for each note.** The details show `Issue #61` beside the note, and the number and the address above its text. `I` then says that the issue was already opened, and so does the daemon, even for a request from another window.
- **Not while the agent is still working.** While it solves a conflict, it can replace its note. So nook opens an issue from a note of the current run only once the agent has ended.
- **If it doesn't work,** the dialog stays open with what you wrote, and says why: `gh` is missing or not logged in, the repository doesn't allow issues, or it has no remote on GitHub. `enter` tries again.
- **No labels and no milestone.** Add them on GitHub. If you may not triage the repository, you can't set them, and GitHub leaves them out without saying so.
