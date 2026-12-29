//! Decides whether an agent may carry out an operation.
//!
//! A [`Guard`] belongs to one run and is made before its agent starts, so nothing that changes
//! later, such as a `nook.toml` or an alias of Git, reaches it. It prevents mistakes. It is no
//! boundary for security, because it sees only what the agent says before an operation.
//!
//! What it protects can be on other disks, such as the clone of another project, and one of them may
//! stop answering while the agent works. So it finds out only once, at the start, where each
//! [`Place`] is and what is there. An edit follows its own path and looks at what is around that,
//! and at nothing else. Once the path is in the clone of another project, its name is enough, and
//! that disk is not asked. An edit can still name something on any other disk, so whoever asks a
//! guard must hold no lock that the end of a task needs.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use nook_agent::{Answer, MCP, Operation, Refusal};
use nook_shell::{Decision, Rule, Rules};

use crate::Error;
use crate::account::Home;
use crate::environment::Environment;
use crate::git::{Git, Hooks};
use crate::task_dir;
use crate::task_git::dir_of;

/// How many symbolic links are followed in one path. The system follows no more than 40.
const LINKS: usize = 40;

/// How many characters of a path a refusal shows.
const SHOWN: usize = 200;

/// What the agent of one run must not do.
#[derive(Debug)]
pub(crate) struct Guard {
    /// Those that were recorded when the run started.
    rules: Rules,
    /// Those of Git in the worktree, each with its name.
    aliases: BTreeMap<String, String>,
    /// Where the agent works. Nothing else counts for a path that leads there.
    own: Vec<Own>,
    /// The clones of other projects, which count for more than the `places`: the home of an account
    /// can have links to one, such as to a repository with the settings of the user.
    clones: Vec<Place>,
    /// The paths of those clones of which the name is enough: nothing that the agent may change is
    /// in there or behind a link there.
    closed: Vec<PathBuf>,
    /// The links on the way to what the agent may change, each with what comes after it.
    ways: Vec<PathBuf>,
    /// What else the agent must not change, and what in there it may change, which is no
    /// [`Protected`]. The innermost one around a path counts.
    places: Vec<(Place, Option<Protected>)>,
    worktree: PathBuf,
    /// What `~` stands for.
    home: PathBuf,
    /// Whether the user talks to the agent.
    talks: bool,
}

/// A file or a directory as it was when the agent started.
#[derive(Debug)]
struct Place {
    /// Its path without links.
    path: PathBuf,
    /// `None` if nothing was there.
    id: Option<FileId>,
}

impl Place {
    /// What is at `path` now. This blocks as long as its disk does not answer.
    fn find(path: &Path) -> Self {
        Self::find_through(path, &mut Vec::new())
    }

    /// The same, and adds the links on the way there to `ways`.
    fn find_through(path: &Path, ways: &mut Vec<PathBuf>) -> Self {
        let mut links = Vec::new();
        let real = follow(path, &mut links, |_| false);
        ways.extend(links);
        let path = real.unwrap_or_else(|_| path.to_owned());
        let id = file_id(&path).ok();
        Self { path, id }
    }

    /// Whether it is among the files `around` a path. Its name is all that is left of one that was
    /// replaced. What was there counts too, because one directory can have several names, such as
    /// `.nook` and `.NOOK` on a Mac.
    fn is_in(&self, around: &[(&Path, Option<FileId>)]) -> bool {
        let is_it = |id: &FileId| self.id.as_ref() == Some(id);
        { around.iter() }.any(|(path, id)| *path == self.path || id.as_ref().is_some_and(is_it))
    }
}

/// A directory that the agent works in, and the one thing in there that it must not change.
#[derive(Debug)]
struct Own {
    dir: Place,
    closed: Place,
    protected: Protected,
}

/// What an agent could use to change the settings and the verdict of later tasks.
#[derive(Debug, Clone, Copy)]
enum Protected {
    /// The data directory of Nook.
    Nook,
    /// The Git directory of the repository, or what points to it in the worktree.
    Git,
    /// The home of another account of the agent.
    Account,
    /// The clone of another project, which the agent can only read.
    Other,
    /// It could be any of them, because the path has too many links to follow.
    Unknown,
}

impl Guard {
    /// The guard for an agent that starts in `worktree` with `environment`. This runs Git and looks
    /// at what is protected, so it blocks.
    ///
    /// # Errors
    ///
    /// Fails if `worktree` is in no repository, or if Git cannot read its configuration.
    pub(crate) fn new(
        rules: Rules,
        nook: &Path,
        worktree: &Path,
        environment: &Environment,
        talks: bool,
    ) -> Result<Self, Error> {
        let mut ways = Vec::new();
        let mut find = |dir: &Path, closed: &str, protected| Own {
            dir: Place::find_through(dir, &mut ways),
            closed: Place::find(&dir.join(closed)),
            protected,
        };
        let mut own = vec![find(worktree, ".git", Protected::Git)];
        let temporary = environment.temporary();
        own.extend(temporary.map(|dir| find(dir, task_dir::MARK, Protected::Nook)));
        let git = dir_of(worktree, "--git-common-dir")?;
        let home = environment.variables().get(OsStr::new("HOME"));
        Ok(Self {
            rules,
            aliases: aliases(worktree, environment)?,
            own,
            clones: Vec::new(),
            closed: Vec::new(),
            ways,
            places: vec![
                (Place::find(&git), Some(Protected::Git)),
                (Place::find(nook), Some(Protected::Nook)),
            ],
            worktree: worktree.to_owned(),
            home: home.map_or_default(PathBuf::from),
            talks,
        })
    }

    /// Lets the agent change what is in the `home` of its account, which is in the directory of
    /// Nook. It keeps its plans and its memory there. The homes of the others stay closed, also
    /// the default one, apart from the settings that all share. This blocks.
    pub(crate) fn open(&mut self, home: &Home) {
        let account = Some(Protected::Account);
        self.places.push((Place::find(&home.default), account));
        let shared = home.shared.iter().map(|name| home.default.join(name));
        for path in [home.own.clone()].into_iter().chain(shared) {
            let place = Place::find_through(&path, &mut self.ways);
            self.places.push((place, None));
        }
    }

    /// Keeps the agent from changing what is in `clones`, those of other projects. Each is a path
    /// without links and what was there when the agent got it. This comes after
    /// [`open`](Self::open), because the way to what is open can go through a clone.
    pub(crate) fn close(&mut self, clones: Vec<(PathBuf, FileId)>) {
        let is_closed = |clone: &&PathBuf| {
            let mut own = self.own.iter().map(|own| &own.dir.path);
            !own.any(|dir| clone.starts_with(dir))
                && !self.ways.iter().any(|way| way.starts_with(clone))
        };
        let paths = clones.iter().map(|(path, _)| path);
        self.closed = paths.filter(is_closed).cloned().collect();
        let places = clones
            .into_iter()
            .map(|(path, id)| Place { path, id: Some(id) });
        self.clones = places.collect();
    }

    /// Lets `rules` count too. Only the lead of a group learns of some while it runs, once Nook can
    /// read their project.
    pub(crate) fn forbid(&mut self, rules: &[Rule]) {
        add_rules(&mut self.rules.own, rules);
    }

    /// What Nook says to `operation`.
    pub(crate) fn answer(&self, operation: &Operation) -> Answer {
        let refusal = match operation {
            Operation::Command { command } => self.command(command),
            Operation::Edit { paths } => paths.iter().find_map(|path| self.edit(path)),
            _ => None,
        };
        refusal.map_or(Answer::Allow, Answer::Refuse)
    }

    /// Whether `operation` can change another branch than that of the task, or a tag. What a
    /// tool of an MCP server does is not known, so it can.
    pub(crate) fn may_change_refs(&self, operation: &Operation) -> bool {
        match operation {
            Operation::Command { command } => nook_shell::may_change_refs(command, &self.aliases),
            Operation::Other { name, .. } => name.starts_with(MCP),
            _ => false,
        }
    }

    fn command(&self, line: &str) -> Option<Refusal> {
        let Decision::Forbidden(refusal) = self.rules.check(line, &self.aliases) else {
            return None;
        };
        let reason = format!(
            "Nothing of this ran, because the rule \"{}\" of Nook forbids `{}`. {}",
            refusal.rule,
            refusal.command,
            sentence(&refusal.reason)
        );
        Some(self.refusal(reason, &refusal.instead, &refusal.by_user))
    }

    fn edit(&self, path: &str) -> Option<Refusal> {
        let (what, instead, by_user) = match self.protected(path)? {
            Protected::Nook => (
                "belongs to the directory of Nook, with its settings and the results of all tasks",
                "Change only files in your worktree. Go on without it, and say what is to be done.",
                "The user can change the settings in `~/.nook/nook.toml` with an editor.",
            ),
            Protected::Git => (
                "belongs to the Git directory of the repository, with the settings and hooks of all \
                 tasks",
                "Use commands such as `git add` and `git commit`, and leave the settings and hooks \
                 of Git as they are.",
                "Nook has no action for it, so the user has to change it after this conversation.",
            ),
            Protected::Account => (
                "belongs to another account than yours",
                "Your own directory is the one that the environment names, and you can change files \
                 there.",
                "Nook has no action for it, so the user has to change it after this conversation.",
            ),
            Protected::Other => (
                "belongs to the repository of another project, which you can only read",
                "Change only files in your worktree. Go on without it, and say what is to be \
                 changed there.",
                "The user can change it with an editor, or start a task in that project.",
            ),
            Protected::Unknown => (
                "has too many symbolic links to see where it leads",
                "Name the file in your worktree by a path without these links.",
                "Nook has no action for it, so the user has to change it after this conversation.",
            ),
        };
        let shown: String = path.chars().take(SHOWN).collect();
        let reason = format!("Nothing was changed, because `{shown}` {what}.");
        Some(self.refusal(reason, instead, by_user))
    }

    fn refusal(&self, reason: String, instead: &str, by_user: &str) -> Refusal {
        let instead = if self.talks {
            format!("{instead} This also holds if the user asked you for it. {by_user}")
        } else {
            instead.to_owned()
        };
        Refusal { reason, instead }
    }

    /// What a change of `path` would change, if that is protected.
    fn protected(&self, path: &str) -> Option<Protected> {
        let path = Path::new(path);
        let path = match path.strip_prefix("~") {
            Ok(rest) => self.home.join(rest),
            Err(_) => self.worktree.join(path),
        };
        let short = without_parents(&path);
        // An agent may take out each `..` before the system sees the path, or leave it in. After
        // a link, these are two places. Only without them can the name of a clone be enough.
        [&short, &path].into_iter().find_map(|path| {
            let mut links = Vec::new();
            let is_closed = |at: &Path| self.closed.iter().any(|clone| at.starts_with(clone));
            match follow(path, &mut links, is_closed) {
                Ok(real) => self.protected_at(&real, &links),
                Err(protected) => Some(protected),
            }
        })
    }

    /// What a change at `real` would change, if that is protected. It has no links in it, and the
    /// way there went through the `links`.
    ///
    /// The directories of the task come first. The way to them can go through a clone and leave it
    /// by a link, and the system can give a new file in them the number of a clone that is gone.
    fn protected_at(&self, real: &Path, links: &[PathBuf]) -> Option<Protected> {
        let around: Vec<_> = { real.ancestors() }
            .map(|path| (path, file_id(path).ok()))
            .collect();
        if let Some(own) = self.own.iter().find(|own| own.dir.is_in(&around)) {
            return own.closed.is_in(&around).then_some(own.protected);
        }
        if self.clones.iter().any(|clone| clone.is_in(&around)) {
            return Some(Protected::Other);
        }
        let innermost = around.iter().find_map(|at| {
            let mut places = self.places.iter();
            places.find(|(place, _)| place.is_in(&[*at]))
        });
        // Where nothing was at the start, somebody can have made a link since.
        let made_since = || {
            let mut names = links.iter().flat_map(|link| link.ancestors());
            names.find_map(|at| {
                let mut places = self.places.iter();
                places.find(|(place, _)| place.id.is_none() && place.path == at)
            })
        };
        if let Some((_, protected)) = innermost.or_else(made_since) {
            return *protected;
        }
        // A link in a clone can lead out of it, such as to a larger disk.
        let is_on_the_way = |clone: &Place| links.iter().any(|link| link.starts_with(&clone.path));
        let mut clones = self.clones.iter();
        clones.any(is_on_the_way).then_some(Protected::Other)
    }
}

/// The aliases of Git for an agent in `worktree` with `environment`. The last one of a name
/// counts, as it does for Git.
fn aliases(worktree: &Path, environment: &Environment) -> Result<BTreeMap<String, String>, Error> {
    let listed = Git::new(Hooks::Off, Some(environment), worktree)
        .args(["config", "-z", "--get-regexp", r"^alias\."])
        .find()?
        .unwrap_or_default();
    let listed = String::from_utf8_lossy(&listed);
    let aliases = listed.split_terminator('\0').filter_map(|entry| {
        let (key, value) = entry.split_once('\n')?;
        let name = key.strip_prefix("alias.")?;
        // Newer versions of Git also have the form `alias.<name>.command`.
        let name = name.strip_suffix(".command").unwrap_or(name);
        Some((name.to_owned(), value.to_owned()))
    });
    Ok(aliases.collect())
}

/// Where `path` leads, if each link in it is followed. What does not exist stays as it is, because
/// the operation may create it. Each link goes into `links`, with what comes after it.
///
/// # Errors
///
/// Fails with what a change would change, if the rest of the way does not matter: it is somewhere
/// that `is_closed`, about which no disk is asked then, or it has more than [`LINKS`] links.
fn follow(
    path: &Path,
    links: &mut Vec<PathBuf>,
    is_closed: impl Fn(&Path) -> bool,
) -> Result<PathBuf, Protected> {
    let (mut real, mut rest) = (PathBuf::new(), path.to_owned());
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Ok(real);
        };
        let then = parts.as_path().to_owned();
        if part == Component::ParentDir {
            real.pop();
            rest = then;
            continue;
        }
        let next = real.join(part);
        let may_leave = then.components().any(|part| part == Component::ParentDir);
        if !may_leave && is_closed(&next) {
            return Err(Protected::Other);
        }
        #[cfg(test)]
        disk::ask(&next);
        match fs::read_link(&next) {
            Ok(_) if links.len() == LINKS => return Err(Protected::Unknown),
            Ok(target) => {
                rest = target.join(&then);
                links.push(next.join(then));
            }
            Err(_) => (real, rest) = (next, then),
        }
    }
}

/// `path`, in which each `..` takes away the name in front of it.
fn without_parents(path: &Path) -> PathBuf {
    let mut short = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            short.pop();
        } else {
            short.push(part);
        }
    }
    short
}

/// What the system knows a file by, whatever it is called: its disk, and its number there.
pub(crate) type FileId = (u64, u64);

/// Adds those of the `rules` that are not there yet.
pub(crate) fn add_rules(to: &mut Vec<Rule>, rules: &[Rule]) {
    for rule in rules {
        if !to.contains(rule) {
            to.push(rule.clone());
        }
    }
}

/// What the system knows the file at `path` by.
pub(crate) fn file_id(path: &Path) -> io::Result<FileId> {
    #[cfg(test)]
    disk::ask(path);
    let metadata = fs::metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

/// `text`, which a user wrote, with a full stop if it has no end.
fn sentence(text: &str) -> String {
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{text}{end}")
}

/// Lets a test see what the disks are asked, or let one of them not answer.
#[cfg(test)]
pub(super) mod disk {
    use std::cell::RefCell;
    use std::path::Path;

    type Asked = Box<dyn Fn(&Path)>;

    thread_local! {
        static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
    }

    /// Calls `asked` with each path before this thread asks a disk about it.
    pub(in crate::operation) fn watch(asked: impl Fn(&Path) + 'static) {
        ASKED.set(Some(Box::new(asked)));
    }

    pub(super) fn ask(path: &Path) {
        ASKED.with_borrow(|asked| asked.iter().for_each(|asked| asked(path)));
    }
}

#[cfg(test)]
mod tests;
