//! Takes a shell command line apart into the commands that it runs.
//!
//! `cd app && git push`, `sh -c "git push"`, and `env X=1 git push` all run `git push`,
//! and `echo "git push"` does not. [`take_apart`] tells them apart, and [`Rules::check`]
//! decides whether one of them is forbidden. Both use no network, no files, and no process.
//!
//! [`take_apart`] never guesses. What depends on something that only happens when the line
//! runs is a [`Part::Unknown`] or a [`Word::Unknown`]. It rather names a command that may
//! not run, such as one after `false &&` or in a function that nothing calls, than leave
//! one out.
//!
//! It reads the syntax of `sh` and `bash`. It looks into the programs in `programs.rs`,
//! such as `sudo` and `find -exec`. The code that `python -c` or `ssh` runs is unknown. A
//! script that a shell reads from a here-document is taken apart like a line of its own. Any
//! other program that runs a command, such as `make`, is only named itself, with its words.

mod forbid;
mod git;
mod programs;
mod refs;
mod syntax;

pub use forbid::{CommandPattern, Decision, DefaultRule, Refusal, Rule, Rules};
pub use refs::may_change_refs;

/// Something that a command line does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// It runs a command. The first word is the program, and is always known. Variables
    /// that are set for it, as in `X=1 git push`, and redirections are left out.
    ///
    /// A program that runs another command is a part, and so is the command that it runs.
    Command(Vec<Word>),
    /// It may run something that cannot be known before.
    Unknown {
        reason: Reason,
        /// What is not known, for people to read.
        text: String,
    },
    /// It runs code in another language than that of the shell, which a program such as
    /// `python3` reads from a here-document. The code is [`Word::Unknown`] if the shell puts
    /// something into it, such as the value of a variable.
    Code(Word),
}

/// A word of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// The word as the program gets it, without its quotes.
    Known(String),
    /// A word that depends on a variable, the output of a command, the names of files, or
    /// the input of `xargs`, as it is written. It can become several words, or none.
    Unknown(String),
}

/// Why something cannot be known before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The name of the program is put together when it runs, as in `$X push`.
    ProgramName,
    /// A script is put together when it runs, as in `eval "$X"` and `sh -c "$X"`, is in
    /// another language, as in `python -c`, or runs on another machine, as with `ssh`.
    Script,
    /// A shell reads the script from a file.
    ScriptFile,
    /// A shell reads the script from its standard input.
    StandardInput,
    /// A program that runs another command has an option that is not known here, so it is
    /// not clear where that command starts.
    Option,
    /// The text is not complete, or not in a syntax that is known here. The commands that
    /// were found in it all the same are parts of their own.
    Syntax,
    /// Commands are nested too deeply.
    TooDeep,
}

/// How deeply commands, quotes, and expansions can be nested in each other. It limits the
/// stack, and the time for a line such as `sudo sudo sudo …`.
const LEVELS: usize = 32;

/// Everything that the command line runs, or may run.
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

/// The name of a program without the directory that it is in. It is in lower case, because the
/// file system of a Mac does not tell `GH` from `gh`.
fn name_of(program: &str) -> String {
    let name = program.rsplit('/').next().unwrap_or(program);
    name.to_ascii_lowercase()
}

/// Whether the word, as it is written, sets a variable, as in `a=1`, `a+=1`, and `a[0]=1`.
fn is_assignment(written: &str) -> bool {
    written.split_once('=').is_some_and(|(name, _)| {
        let name = name.trim_end_matches('+').split('[').next().unwrap_or("");
        name.starts_with(|first: char| !first.is_ascii_digit())
            && name
                .chars()
                .all(|char| char == '_' || char.is_ascii_alphanumeric())
    })
}
