// Stands in for OpenCode 2, see `Cli::OpenCode` in src/cli.rs. What it does with plugins and
// processes is what docs/agent-behavior.md describes in 4.1 to 4.5.
import { spawn } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  readFileSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const [dir, ...args] = process.argv.slice(2);

// With a file `hurry`, no time limit takes any time, so that a test need not wait for one.
const { setTimeout: wait } = globalThis;
globalThis.setTimeout = (done, ms) => wait(done, existsSync(join(dir, "hurry")) ? 0 : ms);

// The helper that runs a command in a process group of its own, and ends it once the server,
// which holds the other end of the input, is gone.
if (args[0] === "pty") {
  const command = spawn("/bin/sh", ["-c", args[1]], { detached: true, stdio: "ignore" });
  command.on("exit", (code) => process.exit(code ?? 1));
  process.stdin.on("end", () => {
    process.kill(-command.pid, "SIGKILL");
    process.exit();
  });
  process.stdin.resume();
} else if (args[0] === "--version") {
  const version = join(dir, "version");
  console.log(existsSync(version) ? readFileSync(version, "utf8") : "opencode v2.6.7");
} else if (args[0] === "auth") {
  signIn();
} else {
  await run();
}

function note(name, line) {
  appendFileSync(join(dir, name), `${line}\n`);
}

function data() {
  return join(process.env.XDG_DATA_HOME || join(process.env.HOME, ".local/share"), "opencode");
}

// A new database takes over the logins of version 1.
function open(database) {
  const old = join(data(), "auth.json");
  if (!existsSync(database)) writeFileSync(database, existsSync(old) ? readFileSync(old) : "");
}

function signIn() {
  const { OPENCODE_DB: database } = process.env;
  // The server in the background has the database of the user.
  if (!database || !isStandalone()) throw new Error("it would change the login of the user");
  open(database);
  process.stdout.write("Visit https://example.com/login?code=secret-code\nPaste code here > ");
  createInterface({ input: process.stdin }).once("line", (code) => {
    console.log("secret-answer");
    // It can have stored something before it fails.
    appendFileSync(database, "secret-login\n");
    process.exit(code.startsWith("yes") ? 0 : 1);
  });
}

// The settings are for a server of its own. The one in the background is that of the user.
function isStandalone() {
  const options = args.includes("--") ? args.slice(0, args.indexOf("--")) : args;
  return options.includes("--standalone");
}

// The conversations are in the database with the logins. Without one of the user, it keeps none.
function converse() {
  const own = isStandalone() && process.env.OPENCODE_DB;
  note("homes", own || "default");
  if (own) open(own);
  const database = own || join(data(), "opencode.db");
  if (existsSync(database)) appendFileSync(database, `said ${args.at(-1)}\n`);
}

async function shell(command, hooks) {
  const call = { command, cwd: process.cwd(), shell: "/bin/sh", env: { ...process.env } };
  for (const hook of hooks) await hook(call);
  let helper;
  try {
    helper = spawn(process.execPath, [process.argv[1], dir, "pty", call.command], {
      detached: true,
      env: call.env,
      stdio: ["pipe", "ignore", "ignore"],
    });
  } catch (error) {
    // Linux starts no program with an argument of 128 KiB or more. The call has failed then,
    // and the agent goes on.
    if (error.code === "E2BIG") return;
    throw error;
  }
  await new Promise((resolve) => helper.on("exit", resolve));
}

// The directories of plugins in the settings of the user, and then in those for this run. The
// server in the background would not know the latter.
function plugins() {
  const user = join(process.env.XDG_CONFIG_HOME || join(process.env.HOME, ".config"), "opencode");
  const file = join(user, "opencode.json");
  const settings = [existsSync(file) ? readFileSync(file, "utf8") : "{}"];
  if (isStandalone()) settings.push(process.env.OPENCODE_CONFIG_CONTENT || "{}");
  return settings.flatMap((text) => JSON.parse(text).plugins ?? []);
}

// As in `Calls` in nook-fakes.
function* calls() {
  const all = JSON.parse(readFileSync(join(dir, "calls.json"), "utf8"));
  yield* all;
  const file = join(dir, "told");
  const told = () => (existsSync(file) ? readFileSync(file, "utf8").length : 0);
  const before = told();
  if (!existsSync(join(dir, "works-until-told"))) return;
  for (let more = 3; more > 0; ) {
    if (told() > before) more -= 1;
    yield all.at(-1);
  }
}

async function run() {
  converse();
  const hooks = [];
  const shellHooks = [];
  const uses = join(dir, "uses.jsonl");
  const after = [];
  const ctx = {
    event: {
      subscribe: async function* () {
        const lines = existsSync(uses) ? readFileSync(uses, "utf8").split("\n") : [];
        for (const line of lines) if (line) yield JSON.parse(line);
      },
    },
    tool: {
      hook: async (name, hook) => {
        if (name === "execute.before") hooks.push(hook);
        if (name === "execute.after") after.push(hook);
      },
    },
    shell: {
      hook: async (name, hook) => {
        if (existsSync(join(dir, "has-no-shell-hook"))) throw new Error("it is not there");
        if (name === "create.before") shellHooks.push(hook);
      },
    },
  };
  for (const plugin of existsSync(join(dir, "loads-no-plugin")) ? [] : plugins()) {
    // A path to a file is skipped, and a plugin that fails is only named in the log.
    if (!statSync(plugin, { throwIfNoEntry: false })?.isDirectory()) continue;
    try {
      const { default: loaded } = await import(pathToFileURL(join(plugin, "index.js")));
      await loaded.setup(ctx);
    } catch {}
  }
  const results = [];
  for (const [name, input] of calls()) {
    const tool = name === "Bash" ? "shell" : name;
    const id = `call-${results.length + 1}`;
    let refusal = null;
    const call = { tool, codemode: false, sessionID: "fake", agent: "build", id, input };
    try {
      for (const hook of hooks) await hook(call);
    } catch (error) {
      refusal = error.message;
    }
    results.push([name, refusal]);
    if (refusal !== null) continue;
    if (tool === "shell") await shell(input.command, shellHooks);
    // A subagent that works meanwhile has a conversation of its own, and a call can fail as a whole.
    // Neither gives the agent anything.
    const printed = { type: "text", text: "what the tool printed" };
    const give = async (sessionID, result) => {
      for (const hook of after) await hook({ ...call, sessionID, ...result });
      return result.result?.content.slice(1).map(({ text }) => text) ?? [];
    };
    const completed = () => ({ status: "completed", result: { content: [printed] } });
    const lost = await give("fake-subagent", completed());
    if (lost.length > 0) throw new Error("a subagent got what is for the agent");
    await give("fake", { status: "error", error: new Error("it failed") });
    for (const text of await give("fake", completed())) note("told", text);
  }
  const says = join(dir, "says");
  if (existsSync(says)) console.log(readFileSync(says, "utf8"));
  // The file gets its name once it is whole, because a test may read it at any moment.
  const file = join(dir, "results.json");
  writeFileSync(`${file}.${process.pid}`, JSON.stringify(results));
  renameSync(`${file}.${process.pid}`, file);
  if (existsSync(join(dir, "failure"))) {
    console.log(readFileSync(join(dir, "failure"), "utf8"));
    process.exitCode = 1;
  }
}
