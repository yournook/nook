// nook wrote this plugin for one run of OpenCode 2. It asks nook before each operation, and an
// operation that nook refuses, or cannot be asked about, does not happen.
import { spawn } from "node:child_process";
import { appendFileSync } from "node:fs";

const NOOK = {nook};
const WORKTREE = {worktree};
// The database for commands if the agent has an account of its own: that of the user, or `null` if
// `OPENCODE_DB` is not set for them. Without such an account, it is `undefined`.
const DATABASE = {database};
// OpenCode waits for a plugin without a limit. `nook hook` gives up earlier by itself.
const LIMIT_MS = 10_000;
// nook reads in this file what the agent and its subagents used.
const TOKENS = {tokens};
const ABOUT_TOKENS = new Set([
  "session.created",
  "session.renamed",
  "session.step.started",
  "session.step.ended",
  "session.step.failed",
  "session.usage.updated",
]);

// Gives the message to `nook hook`, and throws unless nook has nothing against it. Returns what nook
// has to tell the agent, which is mostly nothing.
const tell = (message) =>
  new Promise((resolve, reject) => {
    const hook = spawn(NOOK, ["hook", "opencode"], { stdio: ["pipe", "pipe", "pipe"] });
    const fail = (why) =>
      reject(
        new Error(
          `nook could not be asked whether this is allowed: ${why}. Do not look for a way ` +
            "around it. Stop, and say what happened.",
        ),
      );
    const timer = setTimeout(() => {
      hook.kill("SIGKILL");
      fail("it did not answer in time");
    }, LIMIT_MS);
    let said = "";
    hook.stderr.setEncoding("utf8");
    hook.stderr.on("data", (text) => {
      said += text;
    });
    let news = "";
    hook.stdout.setEncoding("utf8");
    hook.stdout.on("data", (text) => {
      news += text;
    });
    // If it ends without reading everything, its exit code says enough.
    hook.stdin.on("error", () => {});
    hook.stdin.end(JSON.stringify(message));
    hook.on("error", (error) => {
      clearTimeout(timer);
      fail(error.message);
    });
    hook.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(news);
      else if (said) reject(new Error(said));
      else fail(`it ended with ${code}`);
    });
  });

const keep = (line) => appendFileSync(TOKENS, JSON.stringify(line) + "\n");

const keepTokens = async (events) => {
  for await (const { type, data } of events) {
    if (!ABOUT_TOKENS.has(type)) continue;
    const { sessionID, assistantMessageID, cost, tokens } = data;
    keep({ type, data: { sessionID, assistantMessageID, cost, tokens } });
  }
};

export default {
  id: "nook",
  setup: async (ctx) => {
    // The first session is the one of the agent. Those of its subagents come later.
    let session;
    let news = "";
    await ctx.tool.hook("execute.before", async ({ sessionID, id, tool, input }) => {
      session ??= sessionID;
      const is_main = sessionID === session;
      const call = { cwd: WORKTREE, id, tool, input };
      const told = await tell({ event: "execute.before", session, is_main, ...call });
      // Other operations can have gone on meanwhile.
      news += told;
    });
    // OpenCode goes on without a plugin whose setup throws, so nothing from here on may do that.
    try {
      if (DATABASE !== undefined) {
        // A command that starts OpenCode, and with it perhaps the server in the background, must
        // not do so in the account. An empty variable would keep OpenCode from starting.
        await ctx.shell.hook("create.before", async ({ env }) => {
          if (DATABASE === null) delete env.OPENCODE_DB;
          else env.OPENCODE_DB = DATABASE;
        });
      }
      // A plugin can tell the agent something only with the result of an operation. One that failed
      // has none, so the news wait for the next one.
      await ctx.tool.hook("execute.after", ({ sessionID, result }) => {
        if (!news || sessionID !== session || !Array.isArray(result?.content)) return;
        result.content = [...result.content, { type: "text", text: news }];
        news = "";
      });
    } catch {}
    try {
      // It goes on until OpenCode ends, so nothing waits for it.
      keepTokens(ctx.event.subscribe()).catch(() => keep({ type: "nook.lost" })).catch(() => {});
    } catch {}
    await tell({ event: "started" }).catch(() => {});
  },
};
