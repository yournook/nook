# What the agent tells you

Nobody can answer an agent that works alone, so what it found out is in its last message. The details have that message for every run, the last one first, under `what the agent said`. `nook task message <task-id>` prints it, and `--run 1` that of the first run.

If the agent has something that needs a person, it can leave a **note** in that message: something that it found outside its task, or a decision that it could not make. The task then needs you, also if every gate passed. The card says `note:` with the first line of the note, and the details show all of it.

- **`a` says that you have read it.** The task is then Passed, and Nook pushes it and opens its [pull request](pull-requests.md) as without the note. Nothing is pushed before that. The note itself is not in the pull request.
- **Other answers.** `r` rejects the task, so that the agent can do it again, and `i` in the details starts [a conversation](talking.md#a-conversation-about-a-task-that-has-stopped), in which Nook gives the agent the note.
- **A note stays until you decide.** `c` and another run do not take it away. If a gate did not pass, the task is Failed as always, the card has `note` in front of the reason, and the note is in the details.
- **The agent wrote it,** and it can be wrong. It never makes a task pass.
- **How the agent knows.** Nook adds a short text at the end of what every agent gets that works alone. [What was asked](details.md#what-was-asked) shows it. It tells the agent to end its last message with this if it has something for you, and to leave it out otherwise:

  ```text
  <nook-note>
  A retry can hang in the mailer.
  </nook-note>
  ```

- **An agent that was sent back** by [a gate before its end](gates.md#gates-before-the-agent-ends) writes another last message. If that one has a note, only that note counts. If it has none, the last note from before counts, and the details say that the agent left it before Nook sent it back. Its log does not have that message.
- **In a conversation** Nook adds no such text and looks for no note, because the agent can ask you directly.
- **If the agent gets the form wrong,** for example without the last line, Nook still shows what is there as a note and says that it is a guess.
- **What counts as the last message** is the end of what the agent printed, at most 16 KiB. `claude --print` prints nothing else. Of an agent that prints all that it does, you see the end of that, and the log has the rest. Nook looks for a note only there, and not in a prompt that the agent printed. It keeps at most 4 KiB of a note. If something was cut, the details say so.

The text cannot be turned off or changed, because Nook reads exactly this form.

## An issue from a note

A note is often about something that needs an issue of its own. `I` opens one on GitHub from the note that is chosen in the details, or else from the last note of the task that has no issue yet. `:issue` does the same.

- **Nook fills in the title and the text.** The title is the first line of the note. The text is the whole note, then a line that says which task and which run it comes from, its branch, and its pull request if it has one in the same repository. If the note was cut, the text says so. You can change both, and `tab` goes from one to the other.
- **You see what is sent.** The dialog shows the repository, and that anyone who can read it can read the issue. The title and the text are sent as the dialog shows them. Only the spaces around the title go. `up` and `down` in the text go through all of it.
- **Paths of your machine.** If the title or the text names a path in your home folder, such as `/Users/mika/app/log.txt`, the dialog says so in a line that begins with `!`, while you type. It does not stop you from sending it.
- **Nothing is sent before `enter`.** Nook never opens an issue on its own. `esc` closes the dialog, and nothing is sent.
- **Once for each note.** The details show `issue #61` beside the note, and the number and the address above its text. `I` then says that it was opened already, and so does the daemon, also for a request from another window.
- **Not while the agent still works.** After it was sent back, it can replace its note. So Nook opens an issue from a note of the current run only once the agent has ended.
- **If it does not work,** the dialog stays open with what you wrote, and says why: `gh` is missing or not logged in, the repository does not allow issues, or it has no remote on GitHub. `enter` tries again.
- **No labels and no milestone.** Give them on GitHub. Who may not triage the repository cannot set them, and GitHub leaves them out without saying so.
