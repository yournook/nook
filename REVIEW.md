# Review of the tokens of each run (#607)

Early version, more follows. Verdict so far: it can go in after corrections.

1. A file that the agent names is read whole, without a limit, before its task leaves Running, and by the next daemon before it answers anybody. A sparse transcript of 60 GiB stops a starting daemon for 20 seconds, and one of 16 TiB would for more than an hour. Ran it.
2. An agent that ended on a SIGTERM counts as one that ended by itself. Claude Code 2.1.358 then gives "exactly 0 tokens". Ran it.
3. Codex: an answer that broke off and was tried again is missing from a sum that is called exact. Ran it.
