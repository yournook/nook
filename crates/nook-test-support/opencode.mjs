// Stands in for OpenCode 2, see `Cli::OpenCode` in src/cli.rs. What it does with plugins and
// processes is what docs/agent-behavior.md describes in 4.1 to 4.5.
import { spawn } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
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
  console.log(existsSync(version) ? readFileSync(version, "utf8") : "2.6.7");
} else if (args[0] === "auth") {
  signIn();
} else if (args[0] === "service") {
  note("services", `${args[1]} ${process.env.XDG_STATE_HOME ?? "default"}`);
  rmSync(server());
} else {
  await run();
}

function note(name, line) {
  appendFileSync(join(dir, name), `${line}\n`);
}

// A client finds the server in the background through this file.
function server() {
  return join(process.env.XDG_STATE_HOME, "opencode/service.json");
}

function signIn() {
  const { OPENCODE_DB: database, XDG_STATE_HOME: state } = process.env;
  // Without the state, it would ask the server in the background, which has that of the user.
  if (!database || !state) throw new Error("it would change the login of the user");
  mkdirSync(join(state, "opencode"), { recursive: true });
  writeFileSync(server(), "{}\n");
  process.stdout.write("Visit https://example.com/login?code=secret-code\nPaste code here > ");
  createInterface({ input: process.stdin }).once("line", (code) => {
    console.log("secret-answer");
    // It can have stored something before it fails.
    writeFileSync(database, "secret-login\n");
    process.exit(code.startsWith("yes") ? 0 : 1);
  });
}

// The settings are for a server of its own. The one in the background is that of the user.
function isStandalone() {
  const options = args.includes("--") ? args.slice(0, args.indexOf("--")) : args;
  return options.includes("--standalone");
}

// The conversations are in the database with the logins. Without one, it keeps none.
function converse() {
  const own = isStandalone() && process.env.OPENCODE_DB;
  note("homes", own || "default");
  const data = process.env.XDG_DATA_HOME || join(process.env.HOME, ".local/share");
  const database = own || join(data, "opencode/opencode.db");
  if (existsSync(database)) appendFileSync(database, `said ${args.at(-1)}\n`);
}

async function shell(command) {
  let helper;
  try {
    helper = spawn(process.execPath, [process.argv[1], dir, "pty", command], {
      detached: true,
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

async function run() {
  converse();
  const hooks = [];
  const ctx = {
    tool: {
      hook: async (name, hook) => {
        if (name === "execute.before") hooks.push(hook);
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
  for (const [name, input] of JSON.parse(readFileSync(join(dir, "calls.json"), "utf8"))) {
    const tool = name === "Bash" ? "shell" : name;
    const id = `call-${results.length + 1}`;
    let refusal = null;
    try {
      const call = { tool, codemode: false, sessionID: "fake", agent: "build", id, input };
      for (const hook of hooks) await hook(call);
    } catch (error) {
      refusal = error.message;
    }
    results.push([name, refusal]);
    if (refusal === null && tool === "shell") await shell(input.command);
  }
  // The file gets its name once it is whole, because a test may read it at any moment.
  const file = join(dir, "results.json");
  writeFileSync(`${file}.${process.pid}`, JSON.stringify(results));
  renameSync(`${file}.${process.pid}`, file);
  if (existsSync(join(dir, "failure"))) {
    console.log(readFileSync(join(dir, "failure"), "utf8"));
    process.exitCode = 1;
  }
}
