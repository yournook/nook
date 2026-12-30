//! What an adapter tells Nook about its kind of agent.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Debug;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

use crate::{Hook, ReachedLimit, Report, Sandbox};

/// Everything that Nook does for one kind of agent and not for another.
///
/// Two rules hold for every adapter:
///
/// - It never adds an argument, a variable, or a file that gives an agent more permissions
///   than the user gave it. Only [`Adapter::template`] names permissions, in a file that the
///   user reviews and commits.
/// - It never changes the user's own settings of the agent. What it adds goes into the
///   arguments, the environment, or files in [`StartContext::files`].
///
/// What an agent can do is what its adapter has besides the defaults here. An agent that
/// cannot tell its usage has no [`Adapter::usage`], for example.
pub trait Adapter: Debug + Sync {
    /// The `kind` in `nook.toml`. It is stored with each task, so it never changes.
    fn name(&self) -> &'static str;

    /// What people call the agent.
    fn title(&self) -> &'static str;

    /// The program of the agent, as it is called when it is installed. An agent that runs it
    /// without a `kind` gets a hint, see [`Kind::suggested`](crate::Kind::suggested).
    fn program(&self) -> &'static str;

    /// The directory below the home folder with the user's settings of the agent. No sandbox
    /// opens it, because a command could change the hooks there and get out.
    fn settings(&self) -> &'static str;

    /// The `[[agent]]` for the `nook.toml` that `nook init` creates, with comments. It lets
    /// the agent edit files and run `commands`, those of the gates, with any further
    /// arguments. Its sandbox opens what `sandbox` says, as far as the agent can do that.
    fn template(&self, commands: &[&str], sandbox: &Sandbox) -> String;

    /// How the agent is started. By default, it is as the user wrote it.
    ///
    /// # Errors
    ///
    /// Fails with a sentence for the user if the agent must not start, for example because
    /// their settings cannot be read. The task is then an Error.
    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        Ok(Start::unchanged(context.args))
    }

    /// How the agent asks Nook before each operation, or `None` if it cannot. If it can,
    /// [`Adapter::start`] makes it run `nook hook` with its [`Adapter::name`].
    fn hook(&self) -> Option<Hook> {
        None
    }

    /// Whether the agent has a sandbox for its commands. If it has, [`Adapter::start`] turns
    /// it on for a [`StartContext::sandbox`], so that the agent does not start without it and
    /// runs no command outside of it.
    fn has_sandbox(&self) -> bool {
        false
    }

    /// How the agent tells how much of its plan is used, or `None` if it cannot.
    fn usage(&self) -> Option<UsageQuery> {
        None
    }

    /// How the agent keeps a login in a home of its own, so that a user can have several, or
    /// `None` if nobody knows how it does.
    fn login(&self) -> Option<&'static Login> {
        None
    }

    /// How the agent goes on in an earlier conversation, or `None` if it cannot. If it can,
    /// [`Adapter::start`] makes it do so for a [`Conversation::Resumed`].
    fn resume(&self) -> Option<Resume> {
        None
    }

    /// How the agent is started as the lead of a project, in which a person talks with it and nothing
    /// limits it but its own settings. By default, it is as the user wrote it, and Nook knows neither
    /// its conversation nor whether it asks before a command.
    ///
    /// # Errors
    ///
    /// Fails as [`Adapter::start`] does.
    fn lead(&self, context: &LeadContext<'_>) -> Result<LeadStart, String> {
        Ok(LeadStart::unchanged(context.args))
    }

    /// The limit of the plan at which the agent stopped, if `transcript` proves that this was
    /// the last thing that happened. It is the end of the file that a [`Message`] named, so
    /// its first line can be cut off. The user is told what this says, so it never guesses.
    ///
    /// [`Message`]: crate::Message
    fn reached_limit(&self, _transcript: &[u8]) -> Option<ReachedLimit> {
        None
    }

    /// The last message of the agent, if it can print its messages in a format for programs and
    /// `printed`, the end of its standard output, has one in it.
    fn last_message(&self, _printed: &[u8]) -> Option<String> {
        None
    }
}

/// What an adapter can look at before an agent starts.
#[derive(Debug, Clone, Copy)]
pub struct StartContext<'a> {
    /// The arguments in `nook.toml`, where `{prompt}` still stands for the prompt, so that no
    /// adapter takes the text of a prompt for an option.
    pub args: &'a [String],
    /// The sandbox that the user wants, only for an agent with [`Adapter::has_sandbox`].
    pub sandbox: Option<&'a Sandbox>,
    /// The variables that the agent gets, with the `[env]` of the project and the values of its
    /// task, but without the `TMPDIR` in [`temporary`](Self::temporary).
    pub environment: &'a BTreeMap<OsString, OsString>,
    /// Only for an agent with an account that the user has added: the variables of the user, in
    /// which [`Login::home`] does not name that account. An adapter that can do so gives the
    /// commands of the agent that one, so that they do not work in the account.
    pub of_user: Option<&'a BTreeMap<OsString, OsString>>,
    /// The directory that Nook made for the temporary files of the task, if the agent gets it
    /// as its `TMPDIR`.
    pub temporary: Option<Temporary<'a>>,
    /// The directory that the agent runs in.
    pub worktree: &'a Path,
    /// The directory below `~/.nook` for [`Start::files`]. It exists only if there are some.
    pub files: &'a Path,
    /// The absolute path of the program `nook`, for [`Adapter::hook`].
    pub nook: &'a Path,
    /// The conversation that the agent has.
    pub conversation: Conversation<'a>,
}

/// What an adapter can look at before a lead starts.
#[derive(Debug, Clone, Copy)]
pub struct LeadContext<'a> {
    /// As in [`StartContext::args`], of a conversation.
    pub args: &'a [String],
    /// The directory that it runs in.
    pub dir: &'a Path,
    /// As in [`StartContext::files`].
    pub files: &'a Path,
    pub conversation: Conversation<'a>,
    /// What it is told about Nook, if the agent has a way for that which leaves the settings of the
    /// user as they are.
    pub about: &'a str,
    /// The commands before which it always has to ask, each with `*` for any text. If the agent has no
    /// rule for that, Nook refuses them.
    pub asks_before: &'a [String],
}

/// How a lead is started.
#[derive(Debug, Clone, Default)]
pub struct LeadStart {
    /// As in [`Start::args`].
    pub args: Vec<Arg>,
    /// As in [`Start::files`].
    pub files: Vec<(String, String)>,
    /// The ID of the conversation, if Nook knows it.
    pub session: Option<String>,
    /// Whether the agent asks the user before each of [`LeadContext::asks_before`], as far as its
    /// arguments tell.
    pub asks: bool,
}

impl LeadStart {
    /// The start with the arguments of the user and nothing else.
    #[must_use]
    pub fn unchanged(args: &[String]) -> Self {
        Self {
            args: args.iter().cloned().map(Arg::User).collect(),
            ..Self::default()
        }
    }
}

/// The conversation of an agent that starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conversation<'a> {
    /// A new one. This is a new UUID, for an agent that lets others choose the ID.
    New(&'a str),
    /// The earlier one with this ID, only for an agent with an [`Adapter::resume`].
    Resumed(&'a str),
}

/// The directory for the temporary files of one task.
#[derive(Debug, Clone, Copy)]
pub struct Temporary<'a> {
    /// Its absolute path.
    pub dir: &'a Path,
    /// The name of the file in it that says whose it is. The agent must not change it.
    pub mark: &'a str,
}

/// How an agent is started.
#[derive(Debug, Clone, Default)]
pub struct Start {
    /// All arguments, in order. If the agent takes only the last of an argument, such as its
    /// settings, an adapter that adds one leaves out that of the user and puts both into its
    /// own.
    pub args: Vec<Arg>,
    /// Variables in addition to those of [`StartContext::environment`], or in their place.
    pub env: BTreeMap<String, String>,
    /// The names and the contents of files that Nook writes into [`StartContext::files`]
    /// before the start.
    pub files: Vec<(String, String)>,
    /// What the user can do if the agent then never tells Nook that it has started, without a
    /// full stop. Only for an agent with an [`Adapter::hook`].
    pub if_unheard: Option<String>,
    /// The ID of the conversation, if it is known before the start. An agent that chooses it
    /// itself tells it through its [`Adapter::hook`] or as [`Start::printed`] says.
    pub session: Option<String>,
    /// How to find the conversation in what the agent prints, if its hook may not run.
    pub printed: Option<Printed>,
}

/// How to find a new conversation in what an agent prints on its standard output.
#[derive(Debug, Clone)]
pub struct Printed {
    /// The ID in this first line of the output, only in a form that is no option. Later lines can
    /// have what others wrote.
    pub session: fn(line: &[u8]) -> Option<String>,
    /// The file below [`records`](Self::records) in which the agent keeps the conversation with
    /// this ID, if it is there already.
    pub record: fn(records: &Path, session: &str) -> Option<PathBuf>,
    /// The directory with the files of all conversations.
    pub records: PathBuf,
}

impl Start {
    /// The start with the arguments of the user and nothing else.
    #[must_use]
    pub fn unchanged(args: &[String]) -> Self {
        Self {
            args: args.iter().cloned().map(Arg::User).collect(),
            ..Self::default()
        }
    }
}

/// An argument, and who it is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// It is from `nook.toml`. The prompt replaces `{prompt}` in it.
    User(String),
    /// Nook added it, and the agent gets it as it is. The user sees it in the details of the
    /// task.
    Nook(String),
}

/// See [`Resume::check`].
pub type CheckResume =
    fn(args: &[String], sandbox: Option<&Sandbox>, session: &str) -> Result<(), String>;

/// See [`Login::check_version`].
pub type CheckVersion = fn(printed: &[u8]) -> Result<(), String>;

/// How to find out whether an agent can go on in an earlier conversation.
#[derive(Debug, Clone, Copy)]
pub struct Resume {
    /// Fails if an agent with these arguments and this sandbox in `nook.toml` cannot go on in the
    /// conversation with this ID. The error says why, for the user and without a full stop.
    pub check: CheckResume,
    /// Whether the agent can go on with this record, which is the file that it named for the
    /// conversation with this ID. It reads no more than it needs.
    pub remembers: fn(session: &str, record: &mut dyn BufRead) -> io::Result<bool>,
    /// Whether the agent, which has failed after it printed this, says there that it does not
    /// know the conversation with this ID.
    pub is_lost: fn(session: &str, printed: &[u8]) -> bool,
}

/// How an agent keeps its login and its settings in a directory, its home. Nook never opens a
/// file with a login: it only names the home, and the agent does the rest.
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
    /// The arguments with which the agent signs in on a terminal. It exits with code 0 if that
    /// worked.
    pub sign_in: &'static [&'static str],
    /// The arguments with which it signs out, without a question. `None` if it cannot do that, so
    /// that the login is only deleted with the home.
    pub sign_out: Option<&'static [&'static str]>,
    /// Variables with the directory in the home that each names, only for signing in and out. An
    /// agent at work does not get them, because its commands would have them too.
    pub signing: &'static [(&'static str, &'static str)],
    /// What a home can share with another one: the settings, instructions, and skills of the
    /// user. Never a login, a conversation, or a file with something about the account in it.
    pub shared: &'static [&'static str],
    /// The other variables that say with which login the agent works. If a user has set one,
    /// the login in the home does not count.
    pub deciding: &'static [&'static str],
    /// Fails, with why for the user, if an agent with these arguments of `nook.toml` can work with
    /// another login than that in the home.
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
    /// That directory below the home folder, if the variable is not set.
    pub below_home: &'static str,
    pub name: &'static str,
}

impl DataDir {
    /// Where it is for a user with the home folder `home`, whose variable has the value `set`. A
    /// relative path does not count, as in the XDG specification.
    #[must_use]
    pub fn path(self, home: &Path, set: Option<&OsStr>) -> PathBuf {
        let set = set.map(PathBuf::from).filter(|set| set.is_absolute());
        set.unwrap_or_else(|| home.join(self.below_home))
            .join(self.name)
    }
}

impl Login {
    /// Every variable that says with which login the agent works.
    pub fn variables(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.home).chain(self.deciding.iter().copied())
    }
}

/// How an agent is asked how much of its plan is used. That must cost nothing and leave
/// nothing behind.
#[derive(Debug, Clone, Copy)]
pub struct UsageQuery {
    /// The arguments for the command of the agent, in place of those in `nook.toml`.
    pub args: &'static [&'static str],
    /// Variables in addition to those that the agent gets for a task.
    pub env: &'static [(&'static str, &'static str)],
    /// What to say to an agent that answers only questions on its standard input. `None` for
    /// one that answers by itself. Its input is closed then, and it has to exit with code 0.
    pub dialog: Option<Dialog>,
    /// Reads what the agent printed, or says in a sentence for the user why there are no
    /// numbers in it. It never guesses a number.
    pub read: fn(&[u8]) -> Result<Report, String>,
}

/// How to talk to an agent that reads questions line by line and goes on until its standard
/// input ends.
#[derive(Debug, Clone, Copy)]
pub struct Dialog {
    /// What Nook writes first, with a line break at its end.
    pub opening: &'static str,
    /// What to do after this line from the agent.
    pub next: fn(&[u8]) -> Step,
}

/// What Nook does in a [`Dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// It waits for the next line.
    Wait,
    /// It writes this, which has a line break at its end, and waits for the next line.
    Say(&'static str),
    /// It has everything that [`UsageQuery::read`] needs.
    End,
}
