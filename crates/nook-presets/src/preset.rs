//! The kinds of projects that Nook knows.

use std::fmt;
use std::path::Path;

use crate::go::GO;
use crate::javascript::JAVASCRIPT;
use crate::python::PYTHON;
use crate::ruby::RUBY;
use crate::rust::RUST;

/// Every kind that Nook can find, in the order in which their gates run. JavaScript is last,
/// because its build can write files that Git does not ignore, and no gate starts after that.
pub const PRESETS: &[&Preset] = &[&RUST, &GO, &RUBY, &PYTHON, &JAVASCRIPT];

/// Stands for a project of no known kind. It adds nothing to the file, which then has examples.
static NONE: Preset = Preset {
    name: "none",
    title: "none that nook knows",
    found_by: &[],
    setup: &[],
    prepare: &[],
    teardown: &[],
    reclaim: &[],
    reclaim_with_setup: &[],
    env: &[],
    write: &[],
    localhost: |_| false,
    gates: &[],
    choices: None,
    review_gate: None,
    tests: &[],
    protect: &[],
    risk: &[],
    copy: &[],
    parallel: |_| Parallel::Safe,
};

#[derive(Debug)]
pub struct Preset {
    /// The name for `nook init --preset`.
    pub name: &'static str,
    pub title: &'static str,
    /// A project is of this kind if its top directory has one of these files.
    pub found_by: &'static [&'static str],
    pub setup: &'static [Setup],
    /// What prepares a new worktree after the `setup` of every kind, so that it can use what
    /// those installed.
    pub prepare: &'static [Setup],
    pub teardown: &'static [Setup],
    pub reclaim: &'static [&'static str],
    /// The directories that only the `setup` makes again. The file has them only if one of
    /// those applies.
    pub reclaim_with_setup: &'static [&'static str],
    /// The variables that the commands need, apart from those of `parallel`.
    pub env: &'static [Env],
    /// Where the programs of the gates write outside of the worktree. The agent runs them in a
    /// sandbox. What only the setup writes is not here, because that runs outside of it.
    pub write: &'static [Write],
    /// Whether the tests of the project with this top directory need a server on this machine,
    /// such as a database.
    pub localhost: fn(&Path) -> bool,
    pub gates: &'static [Gate],
    /// Other gates that a project can choose in place of its own, as TOML. The file has them as
    /// a comment.
    pub choices: Option<&'static str>,
    /// A `[[gate]]` with `on_fail = "review"` that needs a tool which most people do not have,
    /// as TOML. The file has it as a comment.
    pub review_gate: Option<&'static str>,
    /// The patterns of the test files. A task that changes one needs a person, and one that
    /// only adds some does not. Where Nook compares the tests itself, only the files that they
    /// read, or none.
    pub tests: &'static [&'static str],
    pub protect: &'static [Rule],
    pub risk: &'static [Rule],
    /// Files that a task needs and that Git often does not have. The `nook.toml` names those
    /// that exist and that Git does not track, because a missing one stops every task.
    pub copy: &'static [&'static str],
    /// Whether tasks of the project with this top directory can run at the same time.
    pub parallel: fn(&Path) -> Parallel,
}

/// Whether tasks that run at the same time disturb each other, for example because their tests
/// use one database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parallel {
    Safe,
    /// They do not if they have the variables `env`, whose values differ between tasks. The
    /// file has `why` as a comment.
    With {
        env: &'static [(&'static str, &'static str)],
        why: &'static str,
    },
    /// They do, so only one runs at a time. The file has `why` as a comment.
    OneAtATime {
        why: &'static str,
    },
}

/// A command that prepares a worktree, or that runs before it is removed.
#[derive(Debug)]
pub struct Setup {
    pub command: &'static str,
    /// Whether the project with this top directory has what the command needs.
    pub applies: fn(&Path) -> bool,
}

#[derive(Debug)]
pub struct Env {
    pub env: &'static [(&'static str, &'static str)],
    pub why: &'static str,
    pub applies: fn(&Path) -> bool,
}

/// Directories outside of the worktree that a program writes to.
#[derive(Debug)]
pub struct Write {
    /// Their paths, which start with `~/`. People with different systems share the file, so it
    /// has the paths of macOS and those of Linux.
    pub dirs: &'static [&'static str],
    pub applies: fn(&Path) -> bool,
}

/// A command that judges a change.
#[derive(Debug)]
pub struct Gate {
    /// The name. If two kinds in one file use it, each gets the name of its kind in front.
    pub name: &'static str,
    pub command: &'static str,
    pub timeout: &'static str,
    /// How the commands start that the agent may run, so that it can check its work and fix
    /// what the gate finds.
    pub agent_runs: &'static str,
    /// Whether the project with this top directory has what the command needs.
    pub applies: fn(&Path) -> bool,
}

/// Files that a person should look at when they change.
#[derive(Debug)]
pub struct Rule {
    pub paths: &'static [&'static str],
    pub reason: &'static str,
}

/// No two kinds have the same name.
impl PartialEq for Preset {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Preset {}

impl Preset {
    fn all() -> impl Iterator<Item = &'static Self> {
        PRESETS.iter().copied().chain([&NONE])
    }

    #[must_use]
    pub fn names() -> String {
        let names: Vec<_> = Self::all().map(|preset| preset.name).collect();
        names.join(", ")
    }

    pub fn named(name: &str) -> Result<&'static Self, UnknownPreset> {
        Self::all()
            .find(|preset| preset.name == name)
            .ok_or_else(|| UnknownPreset(name.to_owned()))
    }

    /// The kinds that the project with the top directory `dir` has. It is never empty: `none`
    /// stands for a project of no known kind. Directories below are not looked at.
    #[must_use]
    pub fn found_in(dir: &Path) -> Vec<&'static Self> {
        let is_found = |preset: &&Self| preset.found_by.iter().any(|file| dir.join(file).is_file());
        let mut found: Vec<_> = PRESETS.iter().copied().filter(is_found).collect();
        if found.is_empty() {
            found.push(&NONE);
        }
        found
    }
}

/// A name that no [`Preset`] has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownPreset(String);

impl fmt::Display for UnknownPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown kind of project {:?}, expected one of: {}",
            self.0,
            Preset::names()
        )
    }
}

impl std::error::Error for UnknownPreset {}

#[cfg(test)]
mod tests;
