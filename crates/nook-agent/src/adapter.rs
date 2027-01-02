use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Debug;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

use crate::chat::Chat;
use crate::{Hook, ReachedLimit, Report, Sandbox};

/// What nook does for one kind of agent and not for another.
///
/// Two rules hold for every adapter:
///
/// - It never adds an argument, a variable, or a file that gives an agent more permissions than the
///   user gave it. Only [`Adapter::template`] names permissions, in a file that the user reviews
///   and commits.
/// - It never changes the user's own settings of the agent. What it adds goes into the arguments,
///   the environment, or files in [`StartContext::files`].
pub trait Adapter: Debug + Sync {
    /// The `kind` in `nook.toml`. It is stored with each task, so it never changes.
    fn name(&self) -> &'static str;

    fn title(&self) -> &'static str;

    /// As it is called when it is installed. An agent that runs it without a `kind` gets a hint,
    /// see [`Kind::suggested`](crate::Kind::suggested).
    fn program(&self) -> &'static str;

    /// Below the home folder, with the user's settings. No sandbox opens it, because a command
    /// could change the hooks there and get out.
    fn settings(&self) -> &'static str;

    /// The `[[agent]]` for `nook init`. It lets the agent edit files and run `commands`, those of
    /// the gates, with any further arguments.
    fn template(&self, commands: &[&str], sandbox: &Sandbox) -> String;

    /// An agent for which nook adds nothing gets [`Start::unchanged`].
    fn start(&self, context: &StartContext<'_>) -> Result<Start, String>;

    /// `None` if the agent cannot ask Nook before each operation. If it can, [`Adapter::start`]
    /// makes it run `nook hook` with its [`Adapter::name`].
    fn hook(&self) -> Option<Hook> {
        None
    }

    /// `None` if nook can show a conversation with the agent only in its terminal. If not,
    /// [`Adapter::start`] and [`Adapter::lead`] make it run `nook hook` for that too, but only in a
    /// conversation: nobody is there to answer otherwise.
    fn chat(&self) -> Option<Chat> {
        None
    }

    /// If it has one, [`Adapter::start`] turns it on for a [`StartContext::sandbox`], so that the
    /// agent does not start without it and runs no command outside of it.
    fn has_sandbox(&self) -> bool {
        false
    }

    fn usage(&self) -> Option<UsageQuery> {
        None
    }

    /// `None` if nobody knows how the agent keeps a login in a home of its own.
    fn login(&self) -> Option<&'static Login> {
        None
    }

    /// `None` if the agent cannot go on in an earlier conversation. If it can, [`Adapter::start`]
    /// makes it do so for a [`Conversation::Resumed`].
    fn resume(&self) -> Option<Resume> {
        None
    }

    /// Nothing limits the lead of a project but its own settings. By default, it is as the user
    /// wrote it, and nook knows neither its conversation nor whether it asks before a command.
    fn lead(&self, context: &LeadContext<'_>) -> Result<LeadStart, String> {
        Ok(LeadStart::unchanged(context.args))
    }

    /// Only if `transcript` proves that this was the last thing that happened. It is the end of the
    /// file, so its first line can be cut off. The user is told what this says, so it never
    /// guesses.
    fn reached_limit(&self, _transcript: &[u8]) -> Option<ReachedLimit> {
        None
    }

    /// `printed` is the end of its standard output. `None` if the agent cannot print its messages
    /// in a format for programs.
    fn last_message(&self, _printed: &[u8]) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StartContext<'a> {
    /// `{prompt}` still stands for the prompt, so that no adapter takes the text of a prompt for an
    /// option.
    pub args: &'a [String],
    /// Only for an agent with [`Adapter::has_sandbox`].
    pub sandbox: Option<&'a Sandbox>,
    /// With the `[env]` of the project and the values of its task, but without the `TMPDIR` in
    /// [`temporary`](Self::temporary).
    pub environment: &'a BTreeMap<OsString, OsString>,
    /// Only for an agent with an account that the user has added: the variables of the user, in
    /// which [`Login::home`] does not name that account. An adapter that can do so gives the
    /// commands of the agent that one, so that they do not work in the account.
    pub of_user: Option<&'a BTreeMap<OsString, OsString>>,
    /// Made by Nook for the task, if the agent gets it as its `TMPDIR`.
    pub temporary: Option<Temporary<'a>>,
    pub worktree: &'a Path,
    /// Below `~/.nook`, for [`Start::files`]. It exists only if there are some.
    pub files: &'a Path,
    /// The absolute path of the program, for [`Adapter::hook`].
    pub nook: &'a Path,
    pub conversation: Conversation<'a>,
    /// Whether a person talks with it.
    pub talks: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct LeadContext<'a> {
    /// As in [`StartContext::args`], of a conversation.
    pub args: &'a [String],
    pub dir: &'a Path,
    /// As in [`StartContext::files`].
    pub files: &'a Path,
    /// As in [`StartContext::nook`], for [`Adapter::chat`].
    pub nook: &'a Path,
    pub conversation: Conversation<'a>,
    /// The other directories that it works in, if it has to be told.
    pub also: &'a [String],
    /// About Nook, if the agent has a way for that which leaves the settings of the user as they
    /// are. `None` if `dir` has a file for that.
    pub about: Option<&'a str>,
    /// The commands before which it always has to ask, with `*` for any text. If the agent has no
    /// rule for that, Nook refuses them.
    pub asks_before: &'a [String],
}

#[derive(Debug, Clone, Default)]
pub struct LeadStart {
    pub args: Vec<Arg>,
    pub files: Vec<(String, String)>,
    /// `None` if Nook does not know it.
    pub session: Option<String>,
    /// Whether the agent asks the user before each of [`LeadContext::asks_before`], as far as its
    /// arguments tell.
    pub asks: bool,
}

impl LeadStart {
    #[must_use]
    pub fn unchanged(args: &[String]) -> Self {
        Self {
            args: args.iter().cloned().map(Arg::User).collect(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conversation<'a> {
    /// This is a new UUID, for an agent that lets others choose the ID.
    New(&'a str),
    /// Only for an agent with an [`Adapter::resume`].
    Resumed(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub struct Temporary<'a> {
    pub dir: &'a Path,
    /// The name of the file in it that says whose it is. The agent must not change it.
    pub mark: &'a str,
}

#[derive(Debug, Clone, Default)]
pub struct Start {
    /// If the agent takes only the last of an argument, such as its settings, an adapter that adds
    /// one leaves out that of the user and puts both into its own.
    pub args: Vec<Arg>,
    /// Variables in addition to those of [`StartContext::environment`], or in their place.
    pub env: BTreeMap<String, String>,
    /// The names and the contents. Nook writes them into [`StartContext::files`] before the start.
    pub files: Vec<(String, String)>,
    /// What the user can do if the agent never tells Nook that it has started, without a full stop.
    /// Only for an agent with an [`Adapter::hook`].
    pub if_unheard: Option<String>,
    /// If it is known before the start. An agent that chooses the ID itself tells it through its
    /// [`Adapter::hook`] or as [`Start::printed`] says.
    pub session: Option<String>,
    /// For an agent whose hook may not run.
    pub printed: Option<Printed>,
}

/// How to find a new conversation in what an agent prints on its standard output.
#[derive(Debug, Clone)]
pub struct Printed {
    /// The ID in this first line of the output, only in a form that is no option. Later lines can
    /// have what others wrote.
    pub session: fn(line: &[u8]) -> Option<String>,
    /// The file below [`records`](Self::records) with this conversation, if it is there already.
    pub record: fn(records: &Path, session: &str) -> Option<PathBuf>,
    pub records: PathBuf,
}

impl Start {
    #[must_use]
    pub fn unchanged(args: &[String]) -> Self {
        Self {
            args: args.iter().cloned().map(Arg::User).collect(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// The prompt replaces `{prompt}` in it.
    User(String),
    /// The agent gets it as it is, and the user sees it in the details of the task.
    Nook(String),
}

pub type CheckResume =
    fn(args: &[String], sandbox: Option<&Sandbox>, session: &str) -> Result<(), String>;

pub type CheckVersion = fn(printed: &[u8]) -> Result<(), String>;

#[derive(Debug, Clone, Copy)]
pub struct Resume {
    /// Fails if an agent with these arguments and this sandbox cannot go on in the conversation
    /// with this ID. The error says why, for the user and without a full stop.
    pub check: CheckResume,
    /// The record is the file that the agent named for this conversation. This reads no more of it
    /// than it needs.
    pub remembers: fn(session: &str, record: &mut dyn BufRead) -> io::Result<bool>,
    /// Whether the agent, which has failed, says in what it printed that it does not know this
    /// conversation.
    pub is_lost: fn(session: &str, printed: &[u8]) -> bool,
}

/// An agent keeps its login and its settings in a directory, its home. Nook never opens a file with
/// a login: it only names the home, and the agent does the rest.
#[derive(Debug, Clone, Copy)]
pub struct Login {
    /// The variable that names the home. Without it, the agent uses the login of the user.
    pub home: &'static str,
    /// The file in the home that the variable names, or `None` if it names the home itself. Only a
    /// sign-in may make it.
    pub file: Option<&'static str>,
    /// Where the login is that the agent finds by itself, or `None` if that is with its
    /// [settings](Adapter::settings).
    pub default: Option<DataDir>,
    /// The agent signs in on a terminal, and exits with code 0 if that worked.
    pub sign_in: &'static [&'static str],
    /// Without a question. `None` if the agent cannot sign out, so that the login is only deleted
    /// with the home.
    pub sign_out: Option<&'static [&'static str]>,
    /// Variables with the directory in the home that each names, only for signing in and out. An
    /// agent at work does not get them, because its commands would have them too.
    pub signing: &'static [(&'static str, &'static str)],
    /// The settings, instructions, and skills of the user. Never a login, a conversation, or a file
    /// with something about the account in it.
    pub shared: &'static [&'static str],
    /// Other variables that decide about the login. If a user has set one, the login in the home
    /// does not count.
    pub deciding: &'static [&'static str],
    /// Fails, with why for the user, if an agent with these arguments can work with another login
    /// than that in the home.
    pub check_args: fn(args: &[String]) -> Result<(), String>,
    /// Fails, with why for the user, if the program that printed this for `--version` does not
    /// keep its login in the home. `None` if every version does.
    pub check_version: Option<CheckVersion>,
}

/// A directory that a user can move with a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataDir {
    /// It has the directory in which the one with this `name` is.
    pub variable: &'static str,
    /// Counts if the variable is not set.
    pub below_home: &'static str,
    pub name: &'static str,
}

impl DataDir {
    /// A relative path does not count, as in the XDG specification.
    #[must_use]
    pub fn path(self, home: &Path, set: Option<&OsStr>) -> PathBuf {
        let set = set.map(PathBuf::from).filter(|set| set.is_absolute());
        set.unwrap_or_else(|| home.join(self.below_home))
            .join(self.name)
    }
}

impl Login {
    pub fn variables(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.home).chain(self.deciding.iter().copied())
    }
}

/// Asking how much of the plan is used must cost nothing and leave nothing behind.
#[derive(Debug, Clone, Copy)]
pub struct UsageQuery {
    /// In place of those in `nook.toml`.
    pub args: &'static [&'static str],
    /// In addition to those that the agent gets for a task.
    pub env: &'static [(&'static str, &'static str)],
    /// What to say to an agent that answers only questions on its standard input. `None` for
    /// one that answers by itself. Its input is closed then, and it has to exit with code 0.
    pub dialog: Option<Dialog>,
    /// Why there are no numbers is a sentence for the user. This never guesses a number.
    pub read: fn(&[u8]) -> Result<Report, String>,
}

/// The agent reads questions line by line and goes on until its standard input ends.
#[derive(Debug, Clone, Copy)]
pub struct Dialog {
    /// With a line break at its end.
    pub opening: &'static str,
    pub next: fn(&[u8]) -> Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Say(&'static str),
    End,
}
