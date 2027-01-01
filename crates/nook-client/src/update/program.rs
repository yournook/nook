//! The program of nook, as a file: where it is, which version it has, and what it does when a screen
//! runs it. A screen never replaces it on its own.

use std::io::{self, BufRead as _, BufReader, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{env, fs};

use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};

use super::Version;
use crate::text::one_line;

/// The path of this program. After an update, a newer one is there.
pub fn own_program() -> anyhow::Result<PathBuf> {
    env::current_exe()
        .and_then(fs::canonicalize)
        .context("could not find the nook executable")
}

/// What a person runs instead of `nook self update` if another program has installed `program`.
/// Homebrew links to the program, which is in a directory `Cellar`.
#[must_use]
pub fn other_command(program: &Path) -> Option<&'static str> {
    let is_from_homebrew = program.iter().any(|part| part == "Cellar");
    is_from_homebrew.then_some("brew upgrade nook")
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

/// A line of `nook self update --steps`, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    Downloading {
        version: Version,
    },
    /// Its checksum, and whether it runs here.
    Checking,
    Replacing,
    Updated {
        version: Version,
        /// The daemon goes on with the version before until they have ended.
        active_tasks: u32,
        /// Why the daemon could not be told.
        problem: Option<String>,
    },
    /// The installed `version` was not replaced, because the `newest` is no newer one.
    UpToDate {
        version: Version,
        newest: Version,
    },
    Failed {
        why: String,
    },
}

impl Step {
    fn is_the_end(&self) -> bool {
        match self {
            Self::Downloading { .. } | Self::Checking | Self::Replacing => false,
            Self::Updated { .. } | Self::UpToDate { .. } | Self::Failed { .. } => true,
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

/// Runs `nook self update` of `program`, which goes on if this process ends. The last step is how
/// it ended.
pub(super) fn update(program: &Path, mut tell: impl FnMut(Step)) {
    let mut has_ended = false;
    let ended = run_update(program, |step| {
        has_ended |= step.is_the_end();
        tell(step);
    });
    if !has_ended {
        let why = ended.unwrap_or_else(|error| one_line(&format!("{error:#}")));
        tell(Step::Failed { why });
    }
}

/// Returns what it has said about an error.
fn run_update(program: &Path, mut tell: impl FnMut(Step)) -> anyhow::Result<String> {
    let mut nook = Command::new(program)
        .args(["self", "update", "--steps"])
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
    Ok(match said_in(&said) {
        said if said.is_empty() => format!("`nook self update` ended with {status}"),
        said => said,
    })
}

#[cfg(test)]
mod tests;
