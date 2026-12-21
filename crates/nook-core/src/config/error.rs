use std::path::PathBuf;

use super::{ConfigFile, ConfigIssue};

/// An error about the two configuration files, or about what they set.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// `~/.nook/nook.toml` exists but could not be read.
    #[error("could not read {}", path.display())]
    ReadConfig {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// One of the two files is not valid. Holds every problem found in it.
    #[error("{file} is not valid:\n{}", format_issues(.issues))]
    InvalidConfig {
        file: ConfigFile,
        issues: Vec<ConfigIssue>,
    },
    /// Neither file has an agent.
    #[error(
        "no agent is configured; add an [[agent]] to ~/.nook/nook.toml for every project, \
         or to the nook.toml of this repository and commit that to the default branch \
         (nook reads it from there and never from a worktree)"
    )]
    NoAgent,
    /// Neither file has an agent of that name.
    #[error(
        "no agent named {name:?}, only {}, in nook.toml and ~/.nook/nook.toml",
        format_names(.known)
    )]
    AgentNotFound { name: String, known: Vec<String> },
    /// The agent has no arguments for an interactive run.
    #[error(
        "the agent {agent:?} cannot run interactively: add `interactive_args` to its [[agent]] \
         in {file}, such as interactive_args = [\"{{prompt}}\"]{}",
        match .file {
            ConfigFile::Home => "",
            ConfigFile::Project => ", and commit it to the default branch",
        }
    )]
    NoInteractiveArgs { agent: String, file: ConfigFile },
    /// A prompt was given for an interactive run that would not pass it on.
    #[error(
        "the agent {agent:?} does not get a prompt when it runs interactively: start it without \
         one, or add \"{{prompt}}\" to its `interactive_args` in {file}"
    )]
    PromptNotPassed { agent: String, file: ConfigFile },
    /// The template `nook.toml` could not be created.
    #[error("could not create {}", path.display())]
    CreateConfig {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn format_names(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_issues(issues: &[ConfigIssue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}
