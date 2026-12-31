use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::shell::{run_until_stopped, wait_until_exists};

/// File paths are relative to the agent's working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    RecordArgs,
    /// With symbolic links resolved.
    RecordCwd,
    RecordEnv,
    /// The file is there only once it is whole. It is a new file, so the mode of an existing one is
    /// not kept.
    Write {
        path: String,
        contents: String,
    },
    Delete {
        path: String,
    },
    /// After `git add -A`.
    Commit {
        message: String,
    },
    Git(Vec<String>),
    /// With no added newline.
    Stdout(String),
    /// With no added newline.
    Stderr(String),
    /// This goes on also if the test is gone, so it has to be short. To run for a long time, use
    /// [`Step::RunUntilStopped`].
    Sleep(Duration),
    /// Or until the process that wrote the script is gone.
    RunUntilStopped,
    /// A file that is never created keeps the agent waiting until it is killed, or until the
    /// process that wrote the script is gone. So a test that is killed leaves no agent behind.
    WaitForFile(PathBuf),
    /// The process shares the agent's standard output and standard error, so a caller that reads
    /// them to the end waits for it too.
    Background(Vec<Step>),
    /// Background processes and programs started later inherit this.
    IgnoreSigterm,
    Exit(i32),
}

impl Step {
    pub fn git(args: &[&str]) -> Self {
        Self::Git(args.iter().map(|&arg| arg.to_owned()).collect())
    }

    pub fn delete(path: &str) -> Self {
        Self::Delete {
            path: path.to_owned(),
        }
    }
}

/// A shell script that stands in for a real coding agent. Spawn it with
/// [`isolate_git`](crate::isolate_git) when it runs Git.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeAgent {
    steps: Vec<Step>,
}

impl FakeAgent {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn step(mut self, step: Step) -> Self {
        self.steps.push(step);
        self
    }

    #[must_use]
    pub fn write(self, path: &str, contents: &str) -> Self {
        self.step(Step::Write {
            path: path.to_owned(),
            contents: contents.to_owned(),
        })
    }

    #[must_use]
    pub fn commit(self, message: &str) -> Self {
        self.step(Step::Commit {
            message: message.to_owned(),
        })
    }

    #[must_use]
    pub fn exit(self, code: i32) -> Self {
        self.step(Step::Exit(code))
    }

    /// The script `dir/agent.sh` and its records in `dir/agent-records/` are outside the agent's
    /// working directory, so they never end up in a commit.
    #[must_use]
    pub fn write_to(&self, dir: &Path) -> AgentScript {
        let script = dir.join("agent.sh");
        let records = dir.join("agent-records");
        std::fs::create_dir_all(&records).expect("records directory should be created");

        let mut text = String::from("#!/bin/sh\nset -eu\n");
        let _ = writeln!(text, "records={}", quote(&records.to_string_lossy()));
        for step in &self.steps {
            render(step, &mut text);
        }
        write_executable(&script, &text);
        AgentScript { script, records }
    }
}

/// It runs the file `<its own path>.body`.
const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/launcher.sh");

/// The `text` is a `#!/bin/sh` script. It is in `<path>.body`, and `path` is a symbolic link to the
/// one launcher of this crate, because two systems make it slow or unsafe to run a file that was
/// just written:
///
/// - macOS checks an executable on its first run, one at a time for the whole machine. A check
///   takes about 0.3 s, so tests that run in parallel wait for each other.
/// - Linux refuses to exec a file that any process holds open for writing (`ETXTBSY`), and a child
///   that another test thread forks holds it open until it execs.
pub fn write_executable(path: &Path, text: &str) {
    assert!(text.starts_with("#!/bin/sh\n"), "not a sh script: {text}");
    // A link that leads nowhere would let the real program further on in PATH run.
    assert!(Path::new(LAUNCHER).exists(), "there is no {LAUNCHER}");
    let mut body = path.as_os_str().to_owned();
    body.push(".body");
    std::fs::write(body, text).expect("script should be written");
    // If an earlier script cannot be removed, the link cannot be made.
    let _ = std::fs::remove_file(path);
    symlink(LAUNCHER, path).expect("script should be linked to the launcher");
}

#[derive(Debug, Clone)]
pub struct AgentScript {
    script: PathBuf,
    records: PathBuf,
}

impl AgentScript {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.script
    }

    #[must_use]
    pub fn args(&self) -> Vec<String> {
        let bytes = self.read("args");
        let mut args: Vec<&[u8]> = bytes.split(|&byte| byte == 0).collect();
        args.pop();
        args.into_iter()
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect()
    }

    #[must_use]
    pub fn cwd(&self) -> PathBuf {
        let text = String::from_utf8_lossy(&self.read("cwd")).into_owned();
        PathBuf::from(text.trim_end_matches('\n'))
    }

    /// A variable whose value contains a newline is not recorded correctly.
    #[must_use]
    pub fn env(&self) -> BTreeMap<String, String> {
        String::from_utf8_lossy(&self.read("env"))
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    /// The pids of the background processes, in the order they were started.
    #[must_use]
    pub fn children(&self) -> Vec<u32> {
        std::fs::read_to_string(self.records.join("children"))
            .unwrap_or_default()
            .lines()
            .map(|line| line.parse().expect("recorded pid should be a number"))
            .collect()
    }

    fn read(&self, name: &str) -> Vec<u8> {
        let path = self.records.join(name);
        std::fs::read(&path).unwrap_or_else(|error| {
            panic!("the agent has not recorded {}: {error}", path.display())
        })
    }
}

/// Quotes `text` as one word for a POSIX shell.
pub(crate) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The file is written among the records and then renamed, because a test may read `path` at any
/// moment.
fn write_whole(command: &str, path: &str, out: &mut String) {
    // A background process has the `$$` of the script, so the place in the script is in the
    // name too.
    let partial = format!("\"$records/partial.$$.{}\"", out.len());
    let _ = writeln!(out, "{command} > {partial}\nmv -f -- {partial} {path}");
}

fn render(step: &Step, out: &mut String) {
    match step {
        Step::RecordArgs => {
            let print = "if [ \"$#\" -gt 0 ]; then printf '%s\\0' \"$@\"; fi";
            write_whole(print, "\"$records/args\"", out);
        }
        Step::RecordCwd => write_whole("pwd -P", "\"$records/cwd\"", out),
        Step::RecordEnv => write_whole("env", "\"$records/env\"", out),
        Step::Write { path, contents } => {
            let path = quote(path);
            let _ = writeln!(out, "mkdir -p -- \"$(dirname -- {path})\"");
            write_whole(&format!("printf '%s' {}", quote(contents)), &path, out);
        }
        Step::Delete { path } => {
            let _ = writeln!(out, "rm -f -- {}", quote(path));
        }
        Step::Commit { message } => {
            let _ = writeln!(out, "git add -A\ngit commit -q -m {}", quote(message));
        }
        Step::Git(args) => {
            out.push_str("git");
            for arg in args {
                out.push(' ');
                out.push_str(&quote(arg));
            }
            out.push('\n');
        }
        Step::Stdout(text) => {
            let _ = writeln!(out, "printf '%s' {}", quote(text));
        }
        Step::Stderr(text) => {
            let _ = writeln!(out, "printf '%s' {} >&2", quote(text));
        }
        Step::Sleep(duration) => {
            assert!(
                *duration < Duration::from_secs(5),
                "nothing ends a `Step::Sleep` when the test is gone, so use \
                 `Step::RunUntilStopped` to run for a long time"
            );
            let _ = writeln!(out, "sleep {:.3}", duration.as_secs_f64());
        }
        Step::WaitForFile(path) => {
            let path = quote(&path.to_string_lossy());
            let _ = writeln!(out, "{}", wait_until_exists(&path));
        }
        Step::RunUntilStopped => {
            let _ = writeln!(out, "{}", run_until_stopped());
        }
        Step::Background(steps) => {
            out.push_str("(\n:\n");
            for step in steps {
                render(step, out);
            }
            // One short write adds the line, so a reader sees all of it or nothing.
            out.push_str(") &\necho \"$!\" >> \"$records/children\"\n");
        }
        Step::IgnoreSigterm => out.push_str("trap '' TERM\n"),
        Step::Exit(code) => {
            let _ = writeln!(out, "exit {code}");
        }
    }
}
