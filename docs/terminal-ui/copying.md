# Copying text

Drag over a text with the mouse and let go: the text is in your clipboard. This works in the text of [the details](details.md), including those of a closed task, on the screen of the agent, and in the changes beside it.

- **More than one screen.** Hold the button beyond the upper or the lower edge, or turn the wheel, and the text scrolls. The further away the pointer is, the faster it scrolls.
- **A word, a line.** Click twice for a word, and three times for a line. Both are copied too. A path counts as one word.
- **What is copied** is only the text, without borders and marks, and without a line break where nook only wrapped a long line. Escape sequences and other control characters are removed. If an agent breaks its lines itself, you get them with those breaks.
- **What you see stays.** While you hold the button, the text stands still, even if the log grows or the agent prints. `esc` ends the selection and copies nothing.
- **An agent that asks for the mouse** gets the drag, and selects on its own. What it writes to the clipboard within a second after you let go of the button is passed on, once. Everything else that an agent writes there is dropped, even after a key, and it can never read your clipboard.
- **The selection of your terminal** still works. In most terminals, hold `shift` while you drag. It takes everything in its way, including the borders.

Copying is on by default. You can turn it off in [`~/.nook/ui.toml`](settings.md). The change applies at once:

```toml
[clipboard]
copy = false
```

Then nook selects nothing and never writes the clipboard, not even for an agent. Like the notifications, this is a personal setting, so the `nook.toml` of a repository can't have it.

In the app, `cmd+c` copies what you have selected, whatever this setting is. With `copy = false`, an agent there can't write the clipboard either.

nook asks your terminal to write the clipboard (`OSC 52`), so it also works over SSH. No terminal answers, so [the message](board.md#messages) says that the text was sent, not that it arrived. If it didn't arrive, the clipboard has what it had before.

| Terminal | What to turn on | The longest text |
|---|---|---|
| Ghostty | Nothing. `clipboard-write` is `allow` unless you changed it | 64 MiB, according to its configuration |
| Orca | The setting that lets programs write the clipboard | |
| tmux | `set -g allow-passthrough on` | Less than 1 MB |
| herdr | Nothing | Less than 200 KB |

[platform-behavior.md](../platform-behavior.md#15-writing-the-clipboard-through-the-terminal-168) has what was measured.
