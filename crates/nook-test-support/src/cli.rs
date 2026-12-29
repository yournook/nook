//! Scripts that run hooks as the agents do that Nook supervises.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use nook_agent::{Conversation, Kind, StartContext};
use serde_json::{Value, json};

use crate::agent::{quote, write_executable};

/// An agent that runs hooks. A test that gets one says what holds for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    /// It runs the hooks of its last `--settings`, unless `disableAllHooks` is in there:
    /// `SessionStart`, and for each of its calls `PreToolUse` and, if that blocked nothing,
    /// `PostToolUse` or `PostToolUseFailure`. Unless it fails, it runs `Stop` before it ends, and
    /// again after it was sent back.
    ClaudeCode,
    /// It runs the hooks of its `-c` and of `config.toml` that the user trusts, and skips the
    /// others without a word: `SessionStart`, and for each of its calls `PreToolUse` and, if
    /// that blocked nothing, `PostToolUse`. It chooses the ID of its conversation, which it prints
    /// with `--json`, and keeps the conversation in `~/.codex/sessions`.
    Codex,
    /// It loads the plugins in the `opencode.json` of the user and, only with `--standalone`,
    /// those in `OPENCODE_CONFIG_CONTENT`, and says nothing about one that fails. They get each
    /// of its calls before it happens. A command runs in a process group of its own, which ends
    /// after the agent. The tool of a `Bash` is called `shell`.
    OpenCode,
}

impl Cli {
    /// What Nook knows about it.
    ///
    /// # Panics
    ///
    /// Panics if Nook does not know it.
    #[must_use]
    pub fn kind(self) -> Kind {
        let name = match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        };
        name.parse().expect("Nook knows the kind")
    }

    /// The call that writes the file `path`.
    #[must_use]
    pub fn write(self, path: &str) -> (&'static str, Value) {
        match self {
            Self::ClaudeCode => ("Write", json!({ "file_path": path, "content": "new text" })),
            Self::Codex => {
                let adds =
                    format!("*** Begin Patch\n*** Add File: {path}\n+new text\n*** End Patch");
                ("apply_patch", json!({ "command": adds }))
            }
            Self::OpenCode => ("write", json!({ "path": path, "content": "new text" })),
        }
    }
}

/// A fake [`Cli`]. Its calls are `call-1`, `call-2`, and so on. It runs the command of a `Bash`
/// that no hook blocks, and nothing else.
#[derive(Debug)]
pub struct FakeCli {
    cli: Cli,
    dir: PathBuf,
}

impl FakeCli {
    /// Writes the script into `dir`, which is created.
    ///
    /// # Panics
    ///
    /// Panics if that fails.
    #[must_use]
    pub fn write_to(dir: &Path, cli: Cli) -> Self {
        fs::create_dir_all(dir).expect("the directory should be created");
        let script = match cli {
            Cli::ClaudeCode => concat!(env!("CARGO_MANIFEST_DIR"), "/claude.pl"),
            Cli::Codex => concat!(env!("CARGO_MANIFEST_DIR"), "/codex.pl"),
            Cli::OpenCode => concat!(env!("CARGO_MANIFEST_DIR"), "/opencode.mjs"),
        };
        let start = match cli {
            Cli::ClaudeCode | Cli::Codex => "exec perl".to_owned(),
            // `scripts/mutants.sh` limits the memory, and `node` reserves more than that when
            // it starts.
            Cli::OpenCode => format!(
                "ulimit -S -v unlimited 2>/dev/null\nexec {}",
                quote(&node().to_string_lossy())
            ),
        };
        let fake = Self {
            cli,
            dir: dir.to_owned(),
        };
        let text = format!(
            "#!/bin/sh\n{start} {} {} \"$@\"\n",
            quote(script),
            quote(&dir.to_string_lossy())
        );
        write_executable(&fake.path(), &text);
        fake
    }

    /// The executable.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join("agent.sh")
    }

    /// Makes the next run call these tools with these inputs, and forgets the last one.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_call(&self, calls: &[(&str, Value)]) {
        let _ = fs::remove_file(self.dir.join("results.json"));
        let calls = serde_json::to_string(calls).expect("the calls are JSON");
        fs::write(self.dir.join("calls.json"), calls).expect("the calls should be written");
    }

    /// Makes every later run make the first of these lists of calls when it is sent back for the
    /// first time, the next one after that, and so on, and none once there is no list left. Only
    /// [`Cli::ClaudeCode`] can be sent back.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_go_on_with(&self, calls: &[&[(&str, Value)]]) {
        let calls = serde_json::to_string(calls).expect("the calls are JSON");
        fs::write(self.dir.join("goes-on.json"), calls).expect("the calls should be written");
    }

    /// What the last run was told each time when it was sent back, also while it runs.
    ///
    /// # Panics
    ///
    /// Panics if no run was about to end.
    #[must_use]
    pub fn sent_back(&self) -> Vec<String> {
        let told = fs::read(self.dir.join("sent-back.json")).expect("the agent was about to end");
        serde_json::from_slice(&told).expect("the script writes texts")
    }

    /// Makes `said` the last message of every later run, as JSON if the agent is to print that.
    /// Only [`Cli::Codex`] can do so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_say(&self, said: &str) {
        fs::write(self.dir.join("says"), said).expect("the file should be written");
    }

    /// Makes every later run talk with the person on its terminal, one line for each message. It says
    /// at which commit Nook says its copy is, does what follows `run `, asks the MCP server in its
    /// arguments for a task with the title after `task `, and prints `answer to <the message>`. Only
    /// [`Cli::Codex`] can do so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_talk(&self) {
        fs::write(self.dir.join("talks"), "").expect("the file should be written");
    }

    /// Makes the first of `messages` the last message of every later run when it is about to end for
    /// the first time, the next one after it was sent back, and so on. Its `Stop` hook gets each,
    /// and it prints the one with which it ends. `None` is a message that the hook does not get and
    /// that is not printed. Only [`Cli::ClaudeCode`] does so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_say_each(&self, messages: &[Option<&str>]) {
        let messages = serde_json::to_string(messages).expect("the messages are JSON");
        fs::write(self.dir.join("messages.json"), messages).expect("the file should be written");
    }

    /// Makes every later run print `said` and exit with code 1 after its calls, with
    /// `transcript` in the file of its conversation.
    ///
    /// # Panics
    ///
    /// Panics if a file cannot be written.
    pub fn will_fail(&self, said: &str, transcript: &str) {
        let files = [("transcript.jsonl", transcript), ("failure", said)];
        for (name, text) in files {
            fs::write(self.dir.join(name), text).expect("the file should be written");
        }
    }

    /// Makes later runs end well again, after [`FakeCli::will_fail`].
    ///
    /// # Panics
    ///
    /// Panics if no run was to fail.
    pub fn will_succeed(&self) {
        fs::remove_file(self.dir.join("failure")).expect("a run was to fail");
    }

    /// Makes every later run that is to go on in a conversation say that there is none, although
    /// its record is there. [`Cli::OpenCode`] cannot go on in one.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_forget(&self) {
        fs::write(self.dir.join("forgets"), "").expect("the file should be written");
    }

    /// Makes later runs find their conversations again, after [`FakeCli::will_forget`].
    ///
    /// # Panics
    ///
    /// Panics if no run was to forget.
    pub fn will_remember(&self) {
        fs::remove_file(self.dir.join("forgets")).expect("a run was to forget");
    }

    /// Makes only the next run exit with code 1 before it runs a hook or writes anything into the
    /// file of its conversation. [`Cli::OpenCode`] cannot do so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_refuse(&self) {
        self.will_refuse_after("");
    }

    /// Like [`FakeCli::will_refuse`], after it has run the shell `command`, which no hook tells.
    /// Only [`Cli::Codex`] does so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_refuse_after(&self, command: &str) {
        fs::write(self.dir.join("refuses"), command).expect("the file should be written");
    }

    /// Makes it refuse every hook of a plugin for the environment of commands. Only
    /// [`Cli::OpenCode`] has one.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_take_no_shell_hook(&self) {
        fs::write(self.dir.join("has-no-shell-hook"), "").expect("the file should be written");
    }

    /// Makes it print `version` when it is asked for that. Only [`Cli::OpenCode`] does so.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_be_version(&self, version: &str) {
        fs::write(self.dir.join("version"), version).expect("the file should be written");
    }

    /// Makes every later sign-out fail. Only [`Cli::ClaudeCode`] can sign out.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_not_sign_out(&self) {
        fs::write(self.dir.join("cannot-sign-out"), "").expect("the file should be written");
    }

    /// The home of each run that was to work, in order. It is `default` for a run that got none.
    /// That of [`Cli::OpenCode`] is a file, and [`Cli::Codex`] does not note it.
    #[must_use]
    pub fn homes(&self) -> Vec<String> {
        self.noted("homes")
    }

    /// The same for each question about the usage.
    #[must_use]
    pub fn asked_homes(&self) -> Vec<String> {
        self.noted("asked-homes")
    }

    /// The homes in which it was to sign out, in order.
    #[must_use]
    pub fn signed_out(&self) -> Vec<String> {
        self.noted("signed-out")
    }

    fn noted(&self, name: &str) -> Vec<String> {
        let lines = fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        lines.lines().map(str::to_owned).collect()
    }

    /// Everything that was said to the agent in the conversation of its last run, also in
    /// earlier runs. [`Cli::OpenCode`] does not remember it.
    ///
    /// # Panics
    ///
    /// Panics if no run has got so far.
    #[must_use]
    pub fn remembered(&self) -> Vec<String> {
        let said = fs::read(self.dir.join("remembered.json")).expect("the agent has run");
        serde_json::from_slice(&said).expect("the script writes texts")
    }

    /// Each call of the last run, with what the agent was told if a hook blocked it. An error
    /// if no run has got to its end since [`FakeCli::will_call`].
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read.
    ///
    /// # Panics
    ///
    /// Panics if the file is not what the script writes.
    pub fn results(&self) -> std::io::Result<Vec<(String, Option<String>)>> {
        let results = fs::read(self.dir.join("results.json"))?;
        Ok(serde_json::from_slice(&results).expect("the results are JSON"))
    }

    /// Gives the user, whose home directory is `home`, a hook of their own that runs `command`
    /// before each command of the agent, and returns the options that the agent needs for it.
    /// If `runs_hooks` is false, the agent runs no hook at all, neither this one nor another.
    ///
    /// The hooks of `nook` run only if the user trusts them, where the agent asks for that.
    ///
    /// # Panics
    ///
    /// Panics if a file cannot be written.
    pub fn configure(
        &self,
        home: &Path,
        command: &str,
        nook: &Path,
        runs_hooks: bool,
    ) -> Vec<String> {
        if self.cli == Cli::ClaudeCode {
            let own = json!({ "disableAllHooks": !runs_hooks, "hooks": { "PreToolUse": [{
                "matcher": "Bash",
                "hooks": [{ "type": "command", "command": command }],
            }] } });
            return vec!["--settings".to_owned(), own.to_string()];
        }
        if self.cli == Cli::OpenCode {
            self.configure_opencode(home, command, runs_hooks);
            return vec!["--standalone".to_owned()];
        }
        let dir = home.join(".codex");
        fs::create_dir_all(&dir).expect("the directory should be created");
        let config = dir.join("config.toml");
        let own = format!(
            "hooks.PreToolUse = [{{matcher = \"^Bash$\", hooks = [{{type = \"command\", command = \
             {}}}]}}]\n",
            json!(command)
        );
        fs::write(&config, own).expect("the configuration should be written");
        if runs_hooks {
            let mut trust = Command::new(self.path());
            trust.env("HOME", home).env_remove("CODEX_HOME");
            let trusted = trust.arg("trust").status();
            assert!(trusted.expect("the script should run").success());
            // As the user does, who adds the lines that Nook names.
            let start = self.cli.kind().start(&StartContext {
                args: &[],
                sandbox: None,
                environment: &BTreeMap::new(),
                of_user: None,
                temporary: None,
                worktree: home,
                reads: &[],
                files: home,
                nook,
                conversation: Conversation::New("new"),
                before_end: None,
                is_lead: false,
            });
            let [(_, lines)] = &start.expect("the agent can start").files[..] else {
                panic!("not one file");
            };
            let own = fs::read_to_string(&config).expect("the configuration should be read");
            fs::write(&config, own + lines).expect("the configuration should be written");
        }
        ["--sandbox", "workspace-write"].map(str::to_owned).to_vec()
    }

    /// The hook of the user is a plugin of their own.
    fn configure_opencode(&self, home: &Path, command: &str, runs_hooks: bool) {
        let (settings, plugin) = (home.join(".config/opencode"), home.join("own-plugin"));
        let own = OWN_PLUGIN.replace("{command}", &json!(command).to_string());
        let plugins = json!({ "plugins": [&plugin] }).to_string();
        for (dir, name, text) in [
            (&settings, "opencode.json", plugins),
            (&plugin, "index.js", own),
        ] {
            fs::create_dir_all(dir).expect("the directory should be created");
            fs::write(dir.join(name), text).expect("the file should be written");
        }
        if !runs_hooks {
            fs::write(self.dir.join("loads-no-plugin"), "").expect("the file should be written");
        }
    }
}

/// A plugin that runs a command before each command of the agent.
const OWN_PLUGIN: &str = r#"import { spawnSync } from "node:child_process";
export default {
  id: "own",
  setup: (ctx) =>
    ctx.tool.hook("execute.before", async (e) => {
      // It does not throw if the command fails or does not read its input.
      if (e.tool === "shell") spawnSync({command}, { shell: true, input: JSON.stringify(e) });
    }),
};
"#;

/// The program `node`. The agent has the `PATH` of a login shell, which may not find it.
fn node() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    let mut found = std::env::split_paths(&path).map(|dir| dir.join("node"));
    { found.find(|node| node.is_file()) }.expect("the fake OpenCode needs `node` in the PATH")
}
