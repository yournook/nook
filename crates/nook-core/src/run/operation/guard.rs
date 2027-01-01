//! A [`Guard`] is made before its agent starts, so nothing that changes later, such as a
//! `nook.toml` or an alias of Git, reaches it. It prevents mistakes. It is no boundary for
//! security, because it sees only what the agent says before an operation.
//!
//! What it protects can be on other disks, and one of them may stop answering while the agent
//! works. So it finds out only once, at the start, where each [`Place`] is and what is there. An
//! edit can still name something on any other disk, so whoever asks a guard must hold no lock that
//! the end of a task needs.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use nook_agent::{Answer, MCP, Operation, Refusal};
use nook_shell::{Decision, Rules};

use crate::Error;
use crate::repository::git::{Git, Hooks};
use crate::repository::task_git::dir_of;
use crate::run::account::Home;
use crate::system::environment::Environment;
use crate::system::task_dir;

/// How many links are followed in one path. The system follows no more than 40.
const LINKS: usize = 40;

/// How many characters of a path are shown.
const SHOWN: usize = 200;

#[derive(Debug)]
pub(crate) struct Guard {
    /// As recorded when the run started.
    rules: Rules,
    aliases: BTreeMap<String, String>,
    own: Vec<Own>,
    /// What the agent may change in there is no [`Protected`]. The innermost one around a path
    /// counts.
    places: Vec<(Place, Option<Protected>)>,
    worktree: PathBuf,
    home: PathBuf,
    talks: bool,
}

/// As it was when the agent started.
#[derive(Debug)]
struct Place {
    path: PathBuf,
    id: Option<FileId>,
}

impl Place {
    /// Blocks while the disk does not answer.
    fn find(path: &Path) -> Self {
        let real = follow(path, &mut Vec::new());
        let path = real.unwrap_or_else(|| path.to_owned());
        let id = file_id(&path).ok();
        Self { path, id }
    }

    /// The path is all that is left of a file that was replaced. What was there counts too, because
    /// one directory can have several names, such as `.nook` and `.NOOK` on a Mac.
    fn is_in(&self, around: &[(&Path, Option<FileId>)]) -> bool {
        let is_it = |id: &FileId| self.id.as_ref() == Some(id);
        { around.iter() }.any(|(path, id)| *path == self.path || id.as_ref().is_some_and(is_it))
    }
}

/// The agent works in `dir`, but must not change `closed`.
#[derive(Debug)]
struct Own {
    dir: Place,
    closed: Place,
    protected: Protected,
}

#[derive(Debug, Clone, Copy)]
enum Protected {
    Nook,
    /// The Git directory, or what points to it in the worktree.
    Git,
    Account,
    /// The path has too many links to follow.
    Unknown,
}

impl Guard {
    /// Runs Git and looks at what is protected, so it blocks.
    pub(crate) fn new(
        rules: Rules,
        nook: &Path,
        worktree: &Path,
        environment: &Environment,
        talks: bool,
    ) -> Result<Self, Error> {
        let find = |dir: &Path, closed: &str, protected| Own {
            dir: Place::find(dir),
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
            places: vec![
                (Place::find(&git), Some(Protected::Git)),
                (Place::find(nook), Some(Protected::Nook)),
            ],
            worktree: worktree.to_owned(),
            home: home.map_or_default(PathBuf::from),
            talks,
        })
    }

    /// The agent keeps its plans and its memory in the `home` of its account. The homes of the
    /// others stay closed, also the default one, apart from the settings that all share. This
    /// blocks.
    pub(crate) fn open(&mut self, home: &Home) {
        let account = Some(Protected::Account);
        self.places.push((Place::find(&home.default), account));
        let shared = home.shared.iter().map(|name| home.default.join(name));
        for path in [home.own.clone()].into_iter().chain(shared) {
            self.places.push((Place::find(&path), None));
        }
    }

    pub(crate) fn answer(&self, operation: &Operation) -> Answer {
        let refusal = match operation {
            Operation::Command { command } => self.command(command),
            Operation::Edit { paths } => paths.iter().find_map(|path| self.edit(path)),
            _ => None,
        };
        refusal.map_or(Answer::Allow, Answer::Refuse)
    }

    /// Whether it can change another branch, or a tag. What a tool of an MCP server does is not
    /// known, so it can.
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
            "Nothing of this ran, because the rule \"{}\" of nook forbids `{}`. {}",
            refusal.rule,
            refusal.command,
            sentence(&refusal.reason)
        );
        Some(self.refusal(reason, &refusal.instead, &refusal.by_user))
    }

    fn edit(&self, path: &str) -> Option<Refusal> {
        let (what, instead, by_user) = match self.protected(path)? {
            Protected::Nook => (
                "belongs to the directory of nook, with its settings and the results of all tasks",
                "Change only files in your worktree. Go on without it, and say what is to be done.",
                "The user can change the settings in `~/.nook/nook.toml` with an editor.",
            ),
            Protected::Git => (
                "belongs to the Git directory of the repository, with the settings and hooks of all \
                 tasks",
                "Use commands such as `git add` and `git commit`, and leave the settings and hooks \
                 of Git as they are.",
                "nook has no action for it, so the user has to change it after this conversation.",
            ),
            Protected::Account => (
                "belongs to another account than yours",
                "Your own directory is the one that the environment names, and you can change files \
                 there.",
                "nook has no action for it, so the user has to change it after this conversation.",
            ),
            Protected::Unknown => (
                "has too many symbolic links to see where it leads",
                "Name the file in your worktree by a path without these links.",
                "nook has no action for it, so the user has to change it after this conversation.",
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

    /// `None` if `path` is not protected.
    fn protected(&self, path: &str) -> Option<Protected> {
        let path = Path::new(path);
        let path = match path.strip_prefix("~") {
            Ok(rest) => self.home.join(rest),
            Err(_) => self.worktree.join(path),
        };
        // An agent may take out each `..` before the system sees the path. After a link, these are
        // two places.
        [&without_parents(&path), &path]
            .into_iter()
            .find_map(|path| {
                let mut links = Vec::new();
                match follow(path, &mut links) {
                    Some(real) => self.protected_at(&real, &links),
                    None => Some(Protected::Unknown),
                }
            })
    }

    /// `real` has no links in it, and the way there went through the `links`.
    fn protected_at(&self, real: &Path, links: &[PathBuf]) -> Option<Protected> {
        let around: Vec<_> = { real.ancestors() }
            .map(|path| (path, file_id(path).ok()))
            .collect();
        if let Some(own) = self.own.iter().find(|own| own.dir.is_in(&around)) {
            return own.closed.is_in(&around).then_some(own.protected);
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
        let (_, protected) = innermost.or_else(made_since)?;
        *protected
    }
}

/// The last alias of a name counts, as it does for Git.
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

/// What does not exist stays as it is, because the operation may create it. Each link goes into
/// `links`, with what comes after it. `None` after more than [`LINKS`] links.
fn follow(path: &Path, links: &mut Vec<PathBuf>) -> Option<PathBuf> {
    let (mut real, mut rest) = (PathBuf::new(), path.to_owned());
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Some(real);
        };
        let then = parts.as_path().to_owned();
        if part == Component::ParentDir {
            real.pop();
            rest = then;
            continue;
        }
        let next = real.join(part);
        #[cfg(test)]
        disk::ask(&next);
        match fs::read_link(&next) {
            Ok(_) if links.len() == LINKS => return None,
            Ok(target) => {
                rest = target.join(&then);
                links.push(next.join(then));
            }
            Err(_) => (real, rest) = (next, then),
        }
    }
}

/// Each `..` takes away the name in front of it.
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

/// Its disk, and its number there.
type FileId = (u64, u64);

fn file_id(path: &Path) -> io::Result<FileId> {
    #[cfg(test)]
    disk::ask(path);
    let metadata = fs::metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Adds a full stop if `text` has no end.
fn sentence(text: &str) -> String {
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{text}{end}")
}

/// Lets a test see what the disks are asked.
#[cfg(test)]
pub(super) mod disk {
    use std::cell::RefCell;
    use std::path::Path;

    type Asked = Box<dyn Fn(&Path)>;

    thread_local! {
        static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
    }

    pub(in crate::run::operation) fn watch(asked: impl Fn(&Path) + 'static) {
        ASKED.set(Some(Box::new(asked)));
    }

    pub(super) fn ask(path: &Path) {
        ASKED.with_borrow(|asked| asked.iter().for_each(|asked| asked(path)));
    }
}

#[cfg(test)]
mod tests;
