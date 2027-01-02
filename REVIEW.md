# Review of `show-a-conversation-as-a-chat` (debedf58, `crates/` and `docs/`)

**Verdict: not as it is. It can go in after corrections 1 to 4.** The base is sound, but a text can press Enter in an open permission dialog, and a gate counts as a person.

"Ran" means a small test of mine with the fake agent or its parts. I had no real Claude Code; that Enter picks "Yes" in its dialog is what the author's own test says.

## Findings, worst first

**1. A text can answer a permission with yes.** `docs/security-model.md:302` says "never". nook types text and Enter whenever it knows of no open question, but a dialog can be open all the same:

- *Same question twice* (`talk/asking.rs:155`). The agent asks for `make` twice at once. The person allows the first. Its `call-started` line also "proves" the second, so nook closes it and says `Working`. **Ran.**
- *After an answer* (`asking.rs:50`). The turn is `Working` for up to 5 s before any proof. If the hook does not deliver a "No", and the person then sends "Do X instead", text and Enter go into that dialog: no becomes yes. **Ran.**
- *A question that nook cannot take.* For one over 1 MiB (a large `Write`), or one that `operation_of` rejects (`claude_code/chat.rs:107`, such as `Glob` with `path: null`), the hook fails and the daemon hears nothing. **Ran.**
- *Dialogs without a hook*, such as the sandbox asking for a host. `Working` becomes `Unclear` only after 10 s of silence (`records/turn.rs:11`). Read.
- *Menus.* For 1 s after `/model` in the terminal, the turn is still `Ready` (`talk.rs:297`). **Ran.**

Proposal: `Unclear` from the answer until the proof; one `Begins` closes one question; an unreadable or too long question is sent as `Unclear`, without its content; while the agent works, type only if its screen moved a moment ago.

**2. A gate counts as a person** (`run/agent.rs:1027`, `service/peer.rs:135`). Only agents are registered, so what a gate starts is "elsewhere". An agent writes a test, and nook runs it as a gate. Mine sent the lead a text, read its question with `follow_chat`, and answered yes. The command ran in the person's clone. **Ran.** The gap is older, but now it gives permissions, and line 296 does not say so. Proposal: register gates, setup, and teardown as `Role::Task`, at least for `ToPersons`.

**3. The same text is sent twice after a restart** (`terminal.rs:186`). The IDs live with one program. Send a text, stop the daemon, start `nook lead`, which resumes the conversation, and repeat the request with the same ID. The record has the text twice. **Ran.** IDs are also forgotten after 16 texts. Proposal: the request names its recording, and another one refuses it.

**4. "Yes, for this conversation" can cover more than is shown** (`claude_code/chat.rs:165`, `:238`). **Ran.**

- A rule for the whole tool is shown as `Bash`, which looks like a command, and allows every command.
- Unknown fields of a suggestion or a rule are passed on, and not shown.
- Unknown fields of the request itself (`:47`), such as `blocked_path`, are dropped, and the buttons stay. Line 299 promises the opposite. An input that is no object is not shown either (`:144`).

Proposal: build the rule anew from the two known fields, name a whole tool in words, and offer no buttons for anything unknown.

**5. `Taken` is said of an answer that lost** (`asking.rs:58`). Press Yes in the chat while somebody says No in the terminal. The record says `reject`, and the client gets `Taken`. **Ran.** Proposal: compare the decision with the reply.

**6. `exit` and `quit` are sent as texts** (`hand_over.rs:86`). `is_farewell` in `nook-protocol` already says that they end the agent. A control character before ` /clear` also gets past the test for commands, because `trim` comes before the filter (`:195`). Ran on the side of nook only. Proposal: filter, then trim, then check both.

**7. Two questions with the same text** (`claude_code/chat.rs:227`). The agent gets only the second answer. **Ran.** Make it `Unclear`.

**8. Enter together with a focus report** (`terminal.rs:667`). `ESC [ I` and Enter in one message count as no key, so the question stays answerable in the chat. **Ran.**

**9. Stop** (`terminal.rs:241`). After three prompts and two ends of turns, the turn is `Ready` while the third runs, so stopping does nothing. **Ran** for the state. Esc is also not checked again when it is typed, and can refuse a new question. Read.

**10. Questions of subagents.** Their lines are hidden, so the proof may never come, and an answer would end as `NotTaken`. The documents call this untried. Read.

## What the changed rights break

A lead's `nook run --interactive` still creates and starts the task, and only then fails with "only a person can do this". **Ran.** `nook lead -g` from a lead starts that lead first in the same way. Read. Refuse both before the start.

## `hand_over.rs` between agents

**Not fit yet.** Besides 1, 3, and 6: the agent takes the text for its person's. "Taken" needs only a prompt that *contains* the text, so another prompt can prove "ok". Nobody watches when a dialog gets the Enter. It needs a visible sender, a mark in the prompt, and lasting IDs.

## Checked and found right

- The tests of `talk`, `terminal`, `peer`, and the chat pass. Two tests of leads fail here because I am root, which ignores file modes.
- I took out four protections (the check before Enter, "only new lines prove", `destination: session`, `ToPersons`), and a test failed for each.
- An ID answers one question once. Agents and leads are refused.
- The secret does not reach other tasks: their environment comes from the login shell. A run without a person gets no new hook and cannot ask.
- The record: links, paths outside, and huge lines are handled. Only a directory swapped for a link after the check is followed. Read.
- If the daemon stops, the hook ends with code 1, which leaves the dialog. If it hangs, each report holds the agent up to 5 s. Read.

## Not looked at

`gui/`, also how it shows control characters and changes of direction, which the daemon passes on raw; macOS; the translations; earlier commits.
