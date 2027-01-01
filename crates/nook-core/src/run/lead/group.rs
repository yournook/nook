//! What the lead of a group is told, and the directory that it starts in. That belongs to no
//! project, so the instructions and the settings of one do not hold for the others.

use std::path::Path;
use std::{fs, io};

use super::{COMMANDS, DECISIONS};
use crate::Error;
use crate::repository::project::group::GroupName;
use crate::system::private;

/// Claude Code reads the first one and the other agents the second one. They are files because
/// Claude Code goes on with the first system prompt of a conversation whatever its arguments say
/// later, but reads a file again that has changed.
const FILES: [&str; 2] = ["CLAUDE.md", "AGENTS.md"];

/// A project of the group.
pub(crate) struct Member {
    pub(crate) label: String,
    /// Its clone, or why the lead does not work there.
    pub(crate) clone: Result<String, String>,
}

pub(crate) fn about(group: &GroupName, members: &[Member]) -> String {
    let list: Vec<_> = { members.iter() }
        .map(|member| match &member.clone {
            Ok(dir) => format!("- {}: `{dir}`", member.label),
            Err(why) => format!(
                "- {}: you do not work there now, because {why}",
                member.label
            ),
        })
        .collect();
    let list = list.join("\n");
    format!(
        "\
# The lead of a group in nook

nook writes this file again each time it starts you, so do not change it.

You are the lead of the group {:?}: a person talks with you about all of its projects. nook \
gives tasks to coding agents, each in a worktree of its own, and checks what they made.

## The projects

{list}

If an earlier list in this conversation is different, this one counts.

- A task belongs to exactly one project. Each command of nook is about the project of the directory \
that it runs in, so go to the clone of that project with `cd` first.
- Say in which project you are about to change something before you do it, whether that is a file or \
a task.
- Before you work in a clone, read its `CLAUDE.md` or `AGENTS.md`. You were not given them, and each \
of them counts only in its own project.

## The commands of nook

`--help` says more about each:
{COMMANDS}

{DECISIONS}
",
        group.as_str()
    )
}

/// Writes what the lead is told into `dir`.
pub(crate) fn tell(dir: &Path, about: &str) -> Result<(), Error> {
    let write = || {
        private::create_dir(dir)?;
        let mut files = FILES.iter().map(|name| dir.join(name));
        files.try_for_each(|file| private::replace(&file, about.as_bytes()))
    };
    write().map_err(|error| {
        let what = format!(
            "could not write what the lead is told into {}",
            dir.display()
        );
        Error::failed(what, error)
    })
}

/// What the lead has made in `dir` stays, and `dir` with it.
pub(crate) fn clear(dir: &Path) -> Result<(), Error> {
    let gone = |done: io::Result<()>| match done {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    };
    let clear = || {
        let mut files = FILES.iter().map(|name| dir.join(name));
        files.try_for_each(|file| gone(fs::remove_file(file)))?;
        match gone(fs::remove_dir(dir)) {
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
            done => done,
        }
    };
    clear().map_err(|error| {
        let what = format!(
            "could not delete what the lead was told in {}",
            dir.display()
        );
        Error::failed(what, error)
    })
}

#[cfg(test)]
mod tests;
