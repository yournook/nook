//! Takes a shell command line apart into the commands that it runs, without network, files, or a
//! process.
//!
//! [`take_apart`] never guesses. What depends on something that only happens when the line runs is
//! a [`Part::Unknown`] or a [`Word::Unknown`]. It rather names a command that may not run, such as
//! one after `false &&` or in a function that nothing calls, than leave one out.
//!
//! It reads the syntax of `sh` and `bash`, and looks into the programs in `programs.rs`, such as
//! `sudo` and `find -exec`. Any other program that runs a command, such as `make`, is only named
//! itself, with its words.

mod forbid;
mod git;
mod programs;
mod refs;
mod syntax;

pub use forbid::{CommandPattern, Decision, DefaultRule, Refusal, Rule, Rules};
pub use refs::may_change_refs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// The first word is the program, and is always known. Variables that are set for it, as in
    /// `X=1 git push`, and redirections are left out.
    ///
    /// A program that runs another command is a part, and so is the command that it runs.
    Command(Vec<Word>),
    Unknown {
        reason: Reason,
        /// For people to read.
        text: String,
    },
    /// Code in another language than that of the shell, which a program such as `python3` reads
    /// from a here-document. It is [`Word::Unknown`] if the shell puts something into it.
    Code(Word),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// As the program gets it, without its quotes.
    Known(String),
    /// As it is written. It depends on a variable, the output of a command, the names of files, or
    /// the input of `xargs`, and can become several words, or none.
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// It is put together when the command runs, as in `$X push`.
    ProgramName,
    /// It is put together when it runs, as in `eval "$X"`, is in another language, as in `python
    /// -c`, or runs on another machine, as with `ssh`.
    Script,
    ScriptFile,
    StandardInput,
    /// A program that runs another command has an unknown option, so it is not clear where that
    /// command starts.
    Option,
    /// The text is not complete, or not in a syntax that is known here. The commands that were
    /// found in it are parts of their own.
    Syntax,
    TooDeep,
}

/// It limits the stack, and the time for a line such as `sudo sudo sudo …`.
const LEVELS: usize = 32;

#[must_use]
pub fn take_apart(line: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    syntax::read(line, LEVELS, &mut parts);
    parts
}

impl Word {
    fn text(&self) -> &str {
        match self {
            Self::Known(text) | Self::Unknown(text) => text,
        }
    }
}

/// Without its directory, and in lower case, because the file system of a Mac does not tell `GH`
/// from `gh`.
fn name_of(program: &str) -> String {
    let name = program.rsplit('/').next().unwrap_or(program);
    name.to_ascii_lowercase()
}

/// Such as `a=1`, `a+=1`, and `a[0]=1`, as it is written.
fn is_assignment(written: &str) -> bool {
    written.split_once('=').is_some_and(|(name, _)| {
        let name = name.trim_end_matches('+').split('[').next().unwrap_or("");
        name.starts_with(|first: char| !first.is_ascii_digit())
            && name
                .chars()
                .all(|char| char == '_' || char.is_ascii_alphanumeric())
    })
}
