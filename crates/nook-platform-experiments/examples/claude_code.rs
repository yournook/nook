//! Answers what `docs/platform-behavior.md` says about Claude Code in a
//! terminal. It starts real sessions with the account of the user, so it does
//! not run in CI:
//!
//! ```sh
//! cargo run -p nook-platform-experiments --example claude_code
//! ```
//!
//! It needs a login in the home directory. It trusts one temporary folder,
//! which Claude Code remembers in `~/.claude.json`. It does not use the
//! settings of the user.

use std::fs;
use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};
use std::sync::Arc;
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, Signal, TerminalSession, live_process, os_version, session_of, signal, version_of,
};
use nook_test_support::{TempHome, TestRepo};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

const ROWS: u16 = 40;
const COLS: u16 = 100;
const DEADLINE: Duration = Duration::from_secs(40);
/// How long no output must come before the screen counts as drawn.
const QUIET: Duration = Duration::from_millis(700);
const SETTLE_LIMIT: Duration = Duration::from_secs(3);

/// How many sessions run at once.
const PARALLEL: usize = 5;

const TRUST_QUESTION: &str = "Trust this folder?";
const BANNER: &str = "Claude Code v";

/// Only the user can start this skill, so an answer proves that the message
/// ran it. The answer is in neither the message nor the description.
const SKILL: &str = "---
name: nook-probe
description: Checks that a skill runs.
disable-model-invocation: true
---

Reply with exactly `amber-$ARGUMENTS-falcon` and nothing else. Use no tools.
";
const MESSAGE: &str = "/nook-probe 42";
const ANSWER: &str = "amber-42-falcon";

/// A command that writes its process ID to the file it is given and then runs
/// until it is stopped.
const WAIT_SCRIPT: &str = "#!/bin/sh
echo $$ > \"$1\"
exec sleep 600
";

/// What a session is started and ended for.
#[derive(Clone, Copy)]
enum Case {
    Skill(SkillInput),
    Exit(Ending),
    Trust(Place),
    RunningCommand(Ending),
}

#[derive(Clone, Copy, Debug)]
enum SkillInput {
    Typed,
    WithEnterInOneWrite,
    Pasted,
    Argument,
}

#[derive(Clone, Copy, Debug)]
enum Ending {
    ExitCommand,
    CtrlCTwice,
    CtrlDTwice,
    CtrlCWhileWorking,
    TerminalCloses,
    Sigterm,
    Sigkill,
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Subfolder,
    Worktree,
    OtherFolder,
}

fn screen(output: &[u8]) -> vt100::Screen {
    let size = |value| NonZeroU16::new(value).expect("a size is not 0");
    let mut parser = vt100::Parser::new(size(ROWS), size(COLS), 0);
    parser.process(output);
    parser.screen().clone()
}

struct Claude {
    session: TerminalSession,
}

impl Claude {
    fn start(dir: &Path, prompt: Option<&str>) -> Self {
        let mut command = Command::new("claude");
        command
            // Before the options, because --allowedTools takes every value after it.
            .args(prompt)
            .args(["--model", "haiku", "--setting-sources", "project"])
            .args(["--allowedTools", "Bash(./wait.sh:*)"])
            .current_dir(dir)
            .env("TERM", "xterm-256color");
        // A session that runs inside Claude Code must not look like a part of it.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("CLAUDE") {
                command.env_remove(name);
            }
        }
        Self {
            session: TerminalSession::start(command, ROWS, COLS),
        }
    }

    fn screen(&self) -> vt100::Screen {
        screen(&self.session.output)
    }

    fn shows(&self, text: &str) -> bool {
        self.screen().contents().contains(text)
    }

    async fn wait_for(&mut self, texts: &[&str]) {
        self.session
            .read_until(DEADLINE, |output| {
                let screen = screen(output).contents();
                texts.iter().any(|text| screen.contains(text))
            })
            .await;
    }

    /// Reads until nothing comes for a while. The screen may have a part that
    /// never stands still, so the wait has an end.
    async fn settle(&mut self) {
        let quiet = async { while let Ok(Ok(1..)) = timeout(QUIET, self.session.read()).await {} };
        let _ = timeout(SETTLE_LIMIT, quiet).await;
    }

    async fn send(&mut self, input: &[u8]) {
        self.session.send(input).await;
        self.settle().await;
    }

    /// Waits for the prompt. Returns whether Claude Code asked for trust,
    /// which is then given.
    async fn reach_prompt(&mut self) -> bool {
        self.wait_for(&[TRUST_QUESTION, BANNER]).await;
        self.settle().await;
        let asked = self.shows(TRUST_QUESTION);
        if asked {
            self.send(b"\x1b[B").await;
            self.send(b"\r").await;
            self.wait_for(&[BANNER]).await;
            self.settle().await;
        }
        asked
    }

    /// Has Claude Code run `wait.sh`, and returns the process ID of the command.
    async fn run_command(&mut self, pid_file: &Path) -> u32 {
        let name = pid_file.file_name().expect("the file has a name");
        let message = format!("Run `./wait.sh {}` in the foreground.", name.display());
        self.send(message.as_bytes()).await;
        self.session.send(b"\r").await;
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            self.settle().await;
            let text = fs::read_to_string(pid_file).unwrap_or_default();
            if let Ok(pid) = text.trim().parse() {
                return pid;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the command did not start:\n{}",
                self.screen().contents()
            );
        }
    }

    /// Ends the session and returns how the process ended.
    async fn end(&mut self, ending: Ending) -> ExitStatus {
        match ending {
            Ending::ExitCommand | Ending::CtrlCWhileWorking => {
                self.send(b"/exit").await;
                self.session.send(b"\r").await;
            }
            Ending::CtrlCTwice => {
                self.session.send(b"\x03").await;
                self.wait_for(&["again to exit"]).await;
                self.session.send(b"\x03").await;
            }
            Ending::CtrlDTwice => {
                self.session.send(b"\x04").await;
                self.wait_for(&["again to exit"]).await;
                self.session.send(b"\x04").await;
            }
            Ending::TerminalCloses => self.session.close_terminal(),
            Ending::Sigterm => signal(self.session.sid, Signal::Term),
            Ending::Sigkill => signal(self.session.sid, Signal::Kill),
        }
        self.session.wait(DEADLINE).await
    }
}

struct Folders {
    repo: PathBuf,
    worktree: PathBuf,
    other: PathBuf,
}

async fn run_skill(folders: &Folders, input: SkillInput) -> String {
    let prompt = matches!(input, SkillInput::Argument).then_some(MESSAGE);
    let mut claude = Claude::start(&folders.repo, prompt);
    claude.reach_prompt().await;
    match input {
        SkillInput::Typed => {
            claude.send(MESSAGE.as_bytes()).await;
            claude.session.send(b"\r").await;
        }
        SkillInput::WithEnterInOneWrite => {
            claude.session.send(format!("{MESSAGE}\r").as_bytes()).await;
        }
        SkillInput::Pasted => {
            let pasted = format!("\x1b[200~{MESSAGE}\x1b[201~");
            claude.send(pasted.as_bytes()).await;
            claude.session.send(b"\r").await;
        }
        SkillInput::Argument => {}
    }
    claude.settle().await;
    let answered = timeout(Duration::from_secs(20), claude.wait_for(&[ANSWER]))
        .await
        .is_ok();
    if answered {
        format!("skill, {input:?}: ran")
    } else {
        let screen = claude.screen().contents();
        format!("skill, {input:?}: did not run; the screen is\n{screen}")
    }
}

async fn run_exit(folders: &Folders, ending: Ending) -> String {
    let mut claude = Claude::start(&folders.repo, None);
    claude.reach_prompt().await;
    let status = claude.end(ending).await;
    format!("end, {ending:?}: {status}")
}

async fn run_trust(folders: &Folders, place: Place) -> String {
    let dir = match place {
        Place::Subfolder => folders.repo.join("sub"),
        Place::Worktree => folders.worktree.clone(),
        Place::OtherFolder => folders.other.clone(),
    };
    let mut claude = Claude::start(&dir, None);
    claude.wait_for(&[TRUST_QUESTION, BANNER]).await;
    claude.settle().await;
    if !claude.shows(TRUST_QUESTION) {
        return format!("trust, {place:?}: not asked");
    }
    // The first answer is "No, exit".
    claude.session.send(b"\r").await;
    let status = claude.session.wait(DEADLINE).await;
    format!("trust, {place:?}: asked; Enter refuses, and the end is {status}")
}

/// Ends a session while a command that Claude Code started is running.
async fn run_command(folders: &Folders, ending: Ending) -> String {
    let mut claude = Claude::start(&folders.repo, None);
    claude.reach_prompt().await;
    // Several sessions run in this folder, so each needs a file of its own.
    let pid_file = folders.repo.join(format!("{}.pid", claude.session.sid));
    let pid = claude.run_command(&pid_file).await;
    let _cleanup = KillOnDrop {
        groups: Vec::new(),
        pids: vec![pid],
    };
    let in_session = session_of(pid) == Some(claude.session.sid);
    let mut note = "";
    if matches!(ending, Ending::CtrlCWhileWorking) {
        claude.send(b"\x03").await;
        let exit = claude.session.child.try_wait();
        assert!(matches!(exit, Ok(None)), "Ctrl-C ended it: {exit:?}");
        note = "Ctrl-C did not end the agent, /exit did; ";
    }
    let status = claude.end(ending).await;
    tokio::time::sleep(QUIET).await;
    let left = live_process(pid).is_some();
    format!(
        "command running, {ending:?}: {note}{status}; \
         the command was in the agent's session = {in_session}, is left = {left}"
    )
}

async fn run(folders: &Folders, case: Case) -> String {
    match case {
        Case::Skill(input) => run_skill(folders, input).await,
        Case::Exit(ending) => run_exit(folders, ending).await,
        Case::Trust(place) => run_trust(folders, place).await,
        Case::RunningCommand(ending) => run_command(folders, ending).await,
    }
}

fn prepare(dir: &Path) -> Folders {
    let folders = Folders {
        repo: dir.join("repo"),
        worktree: dir.join("worktree"),
        other: dir.join("other"),
    };
    let repo = TestRepo::init(&folders.repo);
    repo.write(".claude/skills/nook-probe/SKILL.md", SKILL)
        .write("wait.sh", WAIT_SCRIPT)
        .write("sub/file", "");
    fs::set_permissions(
        folders.repo.join("wait.sh"),
        PermissionsExt::from_mode(0o755),
    )
    .expect("wait.sh should become executable");
    repo.commit("Add the skill");
    let worktree = folders.worktree.to_str().expect("the path is UTF-8");
    repo.git(&["worktree", "add", "-q", "-b", "task", worktree]);
    fs::create_dir(&folders.other).expect("the folder should be created");
    folders
}

/// The first session: gives trust to the repository, and shows what Claude
/// Code asks the terminal for.
async fn first_session(folders: &Folders) {
    let mut claude = Claude::start(&folders.repo, None);
    let asked = claude.reach_prompt().await;
    println!("trust, new repository: asked = {asked}");
    let screen = claude.screen();
    println!(
        "screen: alternate = {}, mouse = {:?}, bracketed paste = {}",
        screen.alternate_screen(),
        screen.mouse_protocol_mode(),
        screen.bracketed_paste()
    );
    let output = String::from_utf8_lossy(&claude.session.output).into_owned();
    for (name, query) in [
        ("device attributes", "\x1b[c"),
        ("terminal version", "\x1b[>0q"),
        ("keyboard protocol", "\x1b[?u"),
        ("background color", "\x1b]11;?"),
        ("cursor position", "\x1b[6n"),
    ] {
        println!("query, {name}: sent = {}", output.contains(query));
    }
    let status = claude.end(Ending::ExitCommand).await;
    println!("end, ExitCommand: {status}");
    println!("recorded: {} bytes", claude.session.output.len());
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    println!("{}", os_version());
    println!("Claude Code {}", version_of("claude", &["--version"]));
    let dir = TempHome::new();
    let folders = Arc::new(prepare(dir.path()));
    first_session(&folders).await;

    let mut cases = vec![
        Case::Trust(Place::Subfolder),
        Case::Trust(Place::Worktree),
        Case::Trust(Place::OtherFolder),
        Case::Skill(SkillInput::Typed),
        Case::Skill(SkillInput::WithEnterInOneWrite),
        Case::Skill(SkillInput::Pasted),
        Case::Skill(SkillInput::Argument),
        Case::Exit(Ending::CtrlCTwice),
        Case::Exit(Ending::CtrlDTwice),
        Case::Exit(Ending::TerminalCloses),
        Case::Exit(Ending::Sigterm),
        Case::RunningCommand(Ending::CtrlCWhileWorking),
        Case::RunningCommand(Ending::Sigterm),
        Case::RunningCommand(Ending::Sigkill),
    ];
    // More than once, because the exit code is not always the same.
    cases.extend([Case::RunningCommand(Ending::TerminalCloses); 6]);
    let slots = Arc::new(Semaphore::new(PARALLEL));
    let mut sessions = JoinSet::new();
    for case in cases {
        let (folders, slots) = (Arc::clone(&folders), Arc::clone(&slots));
        sessions.spawn(async move {
            let _slot = slots.acquire().await.expect("the semaphore stays open");
            run(&folders, case).await
        });
    }
    let mut failed = false;
    while let Some(result) = sessions.join_next().await {
        match result {
            Ok(line) => println!("{line}"),
            Err(error) => {
                println!("error: {error}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
