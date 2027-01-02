//! The program of nook, as a file: where it is, which version it has, and what it does when a screen
//! runs it. A screen never replaces it on its own.

use std::io::{self, BufRead as _, BufReader, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::{env, fs};

use anyhow::{Context, anyhow};
use nook_protocol::open_terminal::BusyTerminal;
use serde::{Deserialize, Serialize};

use super::Version;
use super::version::as_text;
use crate::text::one_line;

/// Lets a build for developers replace itself, if it is the path of that build. Only the tests of
/// nook set it. It names one file, so a shell that still has it changes nothing for another build.
const REPLACES_BUILD: &str = "NOOK_TEST_REPLACES_BUILD";

/// The nook that a command or a screen works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// After an update, a newer one is there.
    pub path: PathBuf,
    pub version: Version,
    /// Not so for a build for developers, in whose place a release would be a surprise.
    pub can_be_replaced: bool,
}

impl Program {
    /// The one that runs.
    pub fn own() -> anyhow::Result<Self> {
        let path = own_program()?;
        let is_named = env::var_os(REPLACES_BUILD).is_some_and(|build| path == *build);
        Ok(Self {
            path,
            version: Version::own(),
            can_be_replaced: nook_protocol::is_release() || is_named,
        })
    }
}

/// The path of this program. After an update, a newer one is there.
pub fn own_program() -> anyhow::Result<PathBuf> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .context("could not find the nook executable")
}

/// Runs `program` without a terminal.
pub fn output_of(program: &Path, args: &[&str]) -> anyhow::Result<Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("could not run {}", program.display()))
}

/// The version that `program` says it is. So it also shows whether the program runs here.
pub fn version_of(program: &Path) -> anyhow::Result<Version> {
    let output = output_of(program, &["--version"])?;
    let said = String::from_utf8_lossy(&output.stdout);
    // A build for developers adds its commit.
    let version = said.strip_prefix("nook ").unwrap_or_default();
    let version = version.split_whitespace().next().unwrap_or_default();
    version.parse().with_context(|| {
        format!(
            "{} does not run as nook ({}): {}",
            program.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })
}

/// A file that takes the place of another has another one of these.
pub(super) fn file_id(program: &Path) -> io::Result<(u64, u64)> {
    let file = fs::metadata(program)?;
    Ok((file.dev(), file.ino()))
}

/// What an update replaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// The program. An older one says nothing else.
    #[default]
    Nook,
    /// The app for the Mac.
    App,
}

/// A line of `nook self update --steps`, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    Downloading {
        #[serde(with = "as_text")]
        version: Version,
        #[serde(default)]
        of: Target,
    },
    /// Every checksum, and whether what is new runs here.
    Checking,
    Replacing {
        #[serde(default)]
        of: Target,
    },
    Updated {
        #[serde(with = "as_text")]
        version: Version,
        /// The daemon goes on with the version before until they have ended.
        active_tasks: u32,
        /// Those of the active ones in which a program runs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        terminals: Vec<BusyTerminal>,
        /// Why the daemon could not be told.
        problem: Option<String>,
    },
    /// The installed `version`, which is that of the app if there is one, was not replaced, because
    /// the `newest` is no newer one.
    UpToDate {
        #[serde(with = "as_text")]
        version: Version,
        #[serde(with = "as_text")]
        newest: Version,
    },
    Failed {
        why: String,
    },
}

impl Step {
    fn is_the_end(&self) -> bool {
        match self {
            Self::Downloading { .. } | Self::Checking | Self::Replacing { .. } => false,
            Self::Updated { .. } | Self::UpToDate { .. } | Self::Failed { .. } => true,
        }
    }

    /// As part of an update that has replaced the program before, where this `problem` came up.
    fn after_an_update(self, before: Option<String>) -> Self {
        match self {
            Self::UpToDate { version, .. } => Self::Updated {
                version,
                active_tasks: 0,
                terminals: Vec::new(),
                problem: before,
            },
            Self::Updated {
                version,
                active_tasks,
                terminals,
                problem,
            } => Self::Updated {
                version,
                active_tasks,
                terminals,
                problem: problem.or(before),
            },
            other => other,
        }
    }
}

/// Asks for the newest version now.
pub(super) fn ask(program: &Path) -> Result<(), String> {
    succeeds(program, &["self", "ask"])
}

/// Whether `program` can work with the daemon that runs, here or on `host`, or why it cannot yet. It
/// stops none.
pub(super) fn can_open(program: &Path, host: Option<&str>) -> Result<(), String> {
    match host {
        // A name that begins with `-` is no option.
        Some(host) => succeeds(program, &["self", "can-open", &format!("--on={host}")]),
        None => succeeds(program, &["self", "can-open"]),
    }
}

fn succeeds(program: &Path, args: &[&str]) -> Result<(), String> {
    match output_of(program, args) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(said_in(&output.stderr)),
        Err(error) => Err(one_line(&format!("{error:#}"))),
    }
}

/// Without the word that begins each error of a command.
fn said_in(stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    let said = said.trim();
    one_line(said.strip_prefix("Error: ").unwrap_or(said))
}

/// Updates the `program`, and then the `app` with the new one, if `program` is so old that it can
/// only update itself. The last step is how it ended.
pub(super) fn update_with_app(program: &Program, app: &Path, mut tell: impl FnMut(Step)) {
    if !version_of(&program.path).is_ok_and(|version| !version.updates_app()) {
        return update(program, Some(app), tell);
    }
    match update_alone(&program.path) {
        Ok(problem) => update(program, Some(app), |step| {
            tell(step.after_an_update(problem.clone()));
        }),
        Err(why) => tell(Step::Failed { why }),
    }
}

/// Returns what did not work although a `program` that can update the app is there now.
fn update_alone(program: &Path) -> Result<Option<String>, String> {
    let updated = succeeds(program, &["self", "update"]);
    let now = version_of(program).map_err(|error| one_line(&format!("{error:#}")))?;
    if now.updates_app() {
        return Ok(updated.err());
    }
    updated?;
    Err(format!(
        "the installed nook {now} cannot update the app, and there is no newer release"
    ))
}

/// Runs `nook self update` of `program`, which goes on if this process ends. The last step is how
/// it ended.
pub(super) fn update(program: &Program, app: Option<&Path>, mut tell: impl FnMut(Step)) {
    let mut has_ended = false;
    let ended = run_update(&program.path, app, |step| {
        has_ended |= step.is_the_end();
        tell(step);
    });
    if has_ended {
        return;
    }
    tell(match ended {
        Ok((status, why)) => {
            // It can have said its end in a way that this version does not know.
            let in_place = version_of(&program.path).ok().filter(|_| status.success());
            match in_place.filter(|&version| version > program.version) {
                Some(version) => Step::Updated {
                    version,
                    active_tasks: 0,
                    terminals: Vec::new(),
                    problem: None,
                },
                None => Step::Failed { why },
            }
        }
        Err(error) => Step::Failed {
            why: one_line(&format!("{error:#}")),
        },
    });
}

/// Returns how it has ended, and what it has said about an error.
fn run_update(
    program: &Path,
    app: Option<&Path>,
    mut tell: impl FnMut(Step),
) -> anyhow::Result<(ExitStatus, String)> {
    let mut nook = Command::new(program)
        .args(["self", "update", "--steps"])
        .args(app.map(|_| "--app"))
        .args(app)
        // Ctrl-C in the terminal of the screen does not reach it.
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not run {}", program.display()))?;
    let stdout = nook
        .stdout
        .take()
        .ok_or_else(|| anyhow!("it has no output"))?;
    for line in BufReader::new(stdout).lines() {
        // A newer nook can have a step that this one does not know.
        if let Ok(step) = serde_json::from_str(&line?) {
            tell(step);
        }
    }
    let mut said = Vec::new();
    if let Some(mut stderr) = nook.stderr.take() {
        stderr.read_to_end(&mut said)?;
    }
    let status = nook.wait()?;
    let why = match said_in(&said) {
        said if said.is_empty() => format!("`nook self update` ended with {status}"),
        said => said,
    };
    Ok((status, why))
}
