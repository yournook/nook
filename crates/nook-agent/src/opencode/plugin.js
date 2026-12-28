// Nook wrote this plugin for one run of OpenCode 2. It asks Nook before each operation, and an
// operation that Nook refuses, or cannot be asked about, does not happen.
import { spawn } from "node:child_process";

const NOOK = {nook};
const WORKTREE = {worktree};
// The database for commands if the agent has an account of its own: that of the user, or `null` if
// `OPENCODE_DB` is not set for them. Without such an account, it is `undefined`.
const DATABASE = {database};
// OpenCode waits for a plugin without a limit. `nook hook` gives up earlier by itself.
const LIMIT_MS = 10_000;

// Gives the message to `nook hook`, and throws unless Nook has nothing against it.
const tell = (message) =>
  new Promise((resolve, reject) => {
    const hook = spawn(NOOK, ["hook", "opencode"], { stdio: ["pipe", "ignore", "pipe"] });
    const fail = (why) =>
      reject(
        new Error(
          `Nook could not be asked whether this is allowed: ${why}. Do not look for a way ` +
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
    // If it ends without reading everything, its exit code says enough.
    hook.stdin.on("error", () => {});
    hook.stdin.end(JSON.stringify(message));
    hook.on("error", (error) => {
      clearTimeout(timer);
      fail(error.message);
    });
    hook.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve();
      else if (said) reject(new Error(said));
      else fail(`it ended with ${code}`);
    });
  });

export default {
  id: "nook",
  setup: async (ctx) => {
    // The first session is the one of the agent. Those of its subagents come later.
    let session;
    await ctx.tool.hook("execute.before", async ({ sessionID, id, tool, input }) => {
      session ??= sessionID;
      await tell({ event: "execute.before", session, cwd: WORKTREE, id, tool, input });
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
    } catch {}
    await tell({ event: "started" }).catch(() => {});
  },
};
