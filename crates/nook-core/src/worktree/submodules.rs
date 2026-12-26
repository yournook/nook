//! Whether the commits in the submodules of a worktree can be found again once it is gone.
//!
//! The repository of a submodule is in the Git directory of the worktree, or in the submodule
//! itself, and goes with the worktree. So each commit in it that has a name must be somewhere
//! else: on a remote, as far as a remote-tracking branch says, or in a submodule of the repository
//! itself. Or the setup [brought it in](crate::event::WorktreePrepared::in_submodules) before any
//! agent, or one that leads to it. In a shallow clone, often no remote-tracking branch does. What
//! the repository names for a submodule proves nothing, also not at the start of the task, because
//! that can be the work of another agent. A name is a branch, a tag, a stash or any other ref, what
//! is checked out, and each entry of a reflog. If nobody can tell, the worktree stays. Only after
//! a teardown it goes all the same, and everything in it is [kept](super::kept). A repository that
//! needs the objects of another one that goes would be useless then, so that is refused before.
//!
//! An agent can write the settings of a submodule, and they can name programs. The commands here
//! only read refs, commits, and the index, for which Git runs none, and they fetch nothing.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::iter;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::clean::{canonical, not_removed};
use super::rest::Keeper;
use super::{kept, remove_listed};
use crate::Error;
use crate::error::describe;
use crate::git::{Git, PROTOCOLS, git};
use crate::paths::NookDir;
use crate::task_git::{TaskGit, dir_of, file_error, read_if_exists};

/// Where the repositories of submodules are in the Git directory of a worktree.
pub(super) const MODULES: &str = "modules";

/// What Nook calls them once the worktree goes.
pub(super) const ASIDE: &str = "nook-modules";

/// The file with the objects of a repository that names other directories with some.
pub(super) const ALTERNATES: &str = "info/alternates";

/// Why something in a submodule could be lost with the worktree.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Doubt {
    /// Such as `the submodule sub has the commit …`.
    pub(super) why: String,
    pub(super) about: About,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum About {
    /// The newest commit that would be lost, and the repository that has it.
    Commit { repository: PathBuf, commit: String },
    /// The directory `objects` of another repository that goes, too, and that this one needs. The
    /// file `alternates` names it.
    Borrowed {
        repository: PathBuf,
        alternates: PathBuf,
        objects: PathBuf,
    },
    /// Nobody can tell what would be lost.
    Unknown,
}

impl Doubt {
    fn cannot_tell(name: &str, error: &Error) -> Self {
        let error = describe(error);
        Self {
            why: format!(
                "nobody can tell whether everything in {name} is somewhere else too: {error}"
            ),
            about: About::Unknown,
        }
    }

    /// Why `worktree` stays, and what a person can do.
    fn refusal(&self, worktree: &Path) -> Error {
        let way_out = match &self.about {
            About::Commit { repository, commit } => {
                let git = git_in(repository);
                format!(
                    "; if no branch of a remote has it, push it to one with {git} push <remote> \
                     {commit}:refs/heads/<branch>, and in a shallow clone, which does not note \
                     that, run {git} fetch --unshallow <remote> \
                     <branch>:refs/remotes/<remote>/<branch> after it; or if you do not need it, \
                     remove the worktree with git worktree remove --force, without the teardown"
                )
            }
            About::Borrowed {
                repository,
                alternates,
                ..
            } => {
                let git = git_in(repository);
                let file = quoted(&alternates.to_string_lossy());
                format!(
                    ", which goes with the worktree or with the temporary files of the task; to \
                     give it all that it needs, run {git} repack -a -d && rm {file}"
                )
            }
            About::Unknown => String::new(),
        };
        not_removed(worktree, &format!("{}{way_out}", self.why))
    }
}

/// How a command begins that a person can run in any directory to use `repository`, that of a
/// submodule. Its settings name the files of the submodule, which may be gone.
pub(super) fn git_in(repository: &Path) -> String {
    let repository = quoted(&repository.to_string_lossy());
    format!("git --git-dir={repository} --work-tree=.")
}

/// `text` as one word of the shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Fails if removing the worktree of `git` could lose something that [`look`] finds.
pub(super) fn check(
    git: &TaskGit,
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    let doubts = look(git, submodules, before, keeper);
    let doubt = doubts.first();
    doubt.map_or(Ok(()), |doubt| Err(doubt.refusal(git.worktree())))
}

/// Looks for commits in submodules that could be lost with the worktree of `git`, for what is
/// staged in one that is no longer in its place, and for one that needs the objects of another
/// repository that goes. Returns none if nothing would be lost. `submodules` are the paths of those
/// that are filled in, also in other submodules. `before` are the commits that the setup
/// [brought in](crate::event::WorktreePrepared::in_submodules). Nothing in the directory of Nook,
/// that of `keeper`, counts as somewhere else, because Nook deletes the temporary files and the
/// worktrees there.
pub(super) fn look(
    git: &TaskGit,
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Vec<Doubt> {
    let dirs = (git.git_dir(), git.common_dir());
    look_in(git.worktree(), dirs, submodules, before, keeper)
}

/// The repositories of the submodules of a worktree at one time.
#[derive(Debug)]
pub(super) struct Seen {
    /// Where `git submodule` puts them. The others are known only if a commit names them.
    modules: PathBuf,
    /// What each one has, or `None` if nobody can tell.
    repositories: BTreeMap<PathBuf, Option<Unknown>>,
}

/// The commits of a repository that no remote is known to have.
#[derive(Debug)]
struct Unknown {
    all: HashSet<String>,
    /// Those with a name. They lead to the others, which can be the whole history.
    named: BTreeSet<String>,
}

impl Seen {
    /// Those of `worktree` now. `index` is as for [`TaskGit::open`]. As in [`look`], nothing in
    /// the directory of `nook` counts as somewhere else.
    pub(super) fn now(nook: &NookDir, worktree: &Path, index: PathBuf) -> Result<Self, Error> {
        let git = TaskGit::open(worktree, index)?;
        let git_dir = canonical(git.git_dir());
        let repositories = repositories_of(worktree, &git_dir, &git.submodules()?);
        let repositories = repositories.map_err(|doubt| Error::other(doubt.why))?;
        let modules = git_dir.join(MODULES);
        let going = [canonical(worktree), git_dir, canonical(nook.root())];
        let unknown_in = |repository: &Path| {
            let all = without_a_remote(repository, &going).ok()?;
            let all: HashSet<_> = all.into_iter().collect();
            let mut named = listed_commits(repository, &["--no-walk", "--all", "--reflog"]);
            named.retain(|commit| all.contains(commit));
            let named = named.into_iter().collect();
            Some(Unknown { all, named })
        };
        let repositories = repositories.into_keys().map(|repository| {
            let unknown = unknown_in(&repository);
            (repository, unknown)
        });
        Ok(Self {
            modules,
            repositories: repositories.collect(),
        })
    }

    /// The commits with a name that a setup brought in which ran between `before` and this, before
    /// any agent. It counts as a whole for each repository whether it was there before. If it was,
    /// a person can have worked in it, also during the setup, so nothing in it is from the setup.
    /// If it was not, everything in it is, and so is all that this leads to.
    pub(super) fn brought_since(&self, before: &Self) -> BTreeSet<String> {
        let mut theirs = HashSet::new();
        for (path, had) in &before.repositories {
            let (Some(had), Some(Some(has))) = (had, self.repositories.get(path)) else {
                // A setup can move one, and then nobody can tell which of the new ones it is.
                return BTreeSet::new();
            };
            theirs.extend(had.all.iter().chain(&has.all));
        }
        let new = self.repositories.iter().filter_map(|(path, has)| {
            // Those that were there have what is theirs, and so has one that a setup copied.
            let is_from_setup = |has: &&Unknown| theirs.is_disjoint(&has.all.iter().collect());
            let has = has.as_ref().filter(is_from_setup)?;
            path.starts_with(&self.modules).then_some(&has.named)
        });
        new.flatten().cloned().collect()
    }
}

/// Makes Git forget `worktree`, whose directory is gone, if its Git directory has nothing that
/// would be lost, for which `before` is as for [`look`]. If Nook has moved the directory away
/// itself to keep it, it [goes on](kept::go_on) with that. The caller holds the
/// [`ProjectLock`](crate::lock::ProjectLock). Returns what a person has to know of what is left.
pub(super) fn remove_gone(
    repo: &Path,
    worktree: &Path,
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<Option<String>, Error> {
    let remove = || remove_listed(repo, &[], worktree, keeper);
    let common_dir = dir_of(repo, "--git-common-dir")?;
    let pointer = canonical(worktree).join(".git");
    for git_dir in dirs_in(&common_dir.join("worktrees"))? {
        // Git does not know a worktree without this file either.
        let Ok(Some(written)) = read_if_exists(&git_dir.join("gitdir")) else {
            continue;
        };
        let written = git_dir.join(OsStr::from_bytes(written.trim_ascii_end()));
        if canonical(&written) == pointer {
            let dirs = (&*git_dir, &*common_dir);
            // This comes first, because the repositories can be moved already.
            if let Some(kept) = kept::go_on(repo, worktree, dirs)? {
                return Ok(Some(kept));
            }
            let doubts = look_in(worktree, dirs, &[], before, keeper);
            return doubts.first().map_or_else(
                || without_modules(&git_dir, remove),
                |doubt| Err(doubt.refusal(worktree)),
            );
        }
    }
    remove()
}

/// Lets `remove` delete the Git directory `git_dir` of a worktree, with the repositories of its
/// submodules under another name. Git deletes one file after the other. If it is cut short, a
/// repository with only a part of its files would keep the worktree for ever, because nobody could
/// tell what was in it. If `remove` fails, they get their name back.
pub(super) fn without_modules<T>(
    git_dir: &Path,
    remove: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    // Usually there are none.
    let _ = fs::rename(git_dir.join(MODULES), git_dir.join(ASIDE));
    remove().inspect_err(|_| give_back_modules(git_dir))
}

/// Gives the repositories in the Git directory `git_dir` of a worktree their name back, if
/// [`without_modules`] was cut short while the worktree still had files. Then they are whole.
pub(super) fn give_back_modules(git_dir: &Path) {
    // Usually there are none.
    let _ = fs::rename(git_dir.join(ASIDE), git_dir.join(MODULES));
}

fn look_in(
    worktree: &Path,
    (git_dir, common_dir): (&Path, &Path),
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Vec<Doubt> {
    let git_dir = canonical(git_dir);
    let repositories = match repositories_of(worktree, &git_dir, submodules) {
        Ok(repositories) => repositories,
        Err(doubt) => return vec![doubt],
    };
    let mut going = vec![canonical(worktree), git_dir];
    let with_worktree = going.clone();
    going.extend(keeper.map(|keeper| canonical(keeper.nook.root())));

    let mut doubts = Vec::new();
    let mut lost = Vec::new();
    for (repository, name) in &repositories {
        match needs(repository, name, &with_worktree, &going) {
            Ok(doubt) => doubts.extend(doubt),
            Err(error) => {
                doubts.push(Doubt::cannot_tell(name, &error));
                continue;
            }
        }
        match without_a_remote(repository, &going) {
            Ok(commits) => lost.push((repository, name, commits)),
            Err(error) => doubts.push(Doubt::cannot_tell(name, &error)),
        }
    }
    // What cannot be read there proves nothing.
    let others = repositories_in(&common_dir.join(MODULES)).unwrap_or_default();
    let others = others.iter().map(|other| commits_of(other, &going));
    let mut not_lost = iter::once_with(|| led_to(before, &repositories)).chain(others);
    loop {
        lost.retain(|(_, _, commits)| !commits.is_empty());
        // Usually nothing is left to look for.
        let Some(_) = lost.first() else { break };
        let Some(has) = not_lost.next() else { break };
        for (_, _, commits) in &mut lost {
            commits.retain(|commit| !has.contains(commit));
        }
    }
    let lost = lost.into_iter();
    doubts.extend(lost.map(|(repository, name, commits)| only_there(repository, name, &commits)));
    doubts
}

/// The repositories of the `submodules` of `worktree`, and of those whose files are gone, each
/// with what it is called in an error. `git_dir` is the canonical Git directory of the worktree.
fn repositories_of(
    worktree: &Path,
    git_dir: &Path,
    submodules: &[PathBuf],
) -> Result<BTreeMap<PathBuf, String>, Doubt> {
    let inner_of = |git_dir: &Path, name: &str| {
        let inner = repositories_in(&git_dir.join(MODULES));
        inner.map_err(|error| Doubt::cannot_tell(name, &error))
    };
    let mut inner = inner_of(git_dir, "the submodules")?;
    let mut repositories = BTreeMap::new();
    for path in submodules {
        let dir = worktree.join(path);
        let pointer = fs::symlink_metadata(dir.join(".git"));
        // The teardown can have deleted it.
        if pointer.is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            continue;
        }
        let name = format!("the submodule {}", path.display());
        // Git would take the repository around it if this did not name it.
        let own = ["--git-dir=.git", "rev-parse", "--absolute-git-dir"];
        let own = git(&dir, own).env(PROTOCOLS, "").path();
        let own = canonical(&own.map_err(|error| Doubt::cannot_tell(&name, &error))?);
        inner.extend(inner_of(&own, &name)?);
        repositories.insert(own, name);
    }
    for own in inner {
        let name = format!("the repository {} of a submodule", own.display());
        repositories.entry(own).or_insert(name);
    }
    Ok(repositories)
}

/// The `commits` that only the `repository` of the submodule `name` has, the newest first.
fn only_there(repository: &Path, name: &str, commits: &[String]) -> Doubt {
    let more = match commits.len() {
        1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    let newest = &commits[0];
    Doubt {
        why: format!(
            "{name} has the commit {newest}{more}, and Nook knows of no remote and no submodule \
             of the repository that has it too"
        ),
        about: About::Commit {
            repository: repository.to_path_buf(),
            commit: newest.clone(),
        },
    }
}

/// Whether the `repository` of the submodule `name` needs objects that would be missing if it was
/// [kept](super::kept): others than its own in one of the directories `going`. Fails if its own are
/// in one of those, but not in one of `with_worktree`, because then it could not be kept at all.
fn needs(
    repository: &Path,
    name: &str,
    with_worktree: &[PathBuf],
    going: &[PathBuf],
) -> Result<Option<Doubt>, Error> {
    let all = objects_of(repository)?;
    let (own, borrowed) = all.split_first().expect("the first ones are its own");
    for part in [own, repository] {
        if is_in(part, going) && !is_in(part, with_worktree) {
            return Err(Error::other(format!(
                "it needs {}, which goes with the temporary files of the task; move its repository \
                 to the submodule, in place of the file .git",
                part.display()
            )));
        }
    }
    // Without those that are gone already, Git says itself what is missing.
    let mut borrowed = borrowed.iter();
    let objects = borrowed.find(|objects| objects.is_dir() && is_in(objects, going));
    Ok(objects.map(|objects| Doubt {
        why: format!("{name} needs the objects in {}", objects.display()),
        about: About::Borrowed {
            repository: repository.to_path_buf(),
            alternates: own.join(ALTERNATES),
            objects: objects.clone(),
        },
    }))
}

/// The commits `before` and all that they lead to, as far as the `repositories` have them. A
/// commit names those before it, so nobody can add one to them later. And in a repository that
/// the setup made, nobody else had made one of them.
fn led_to(before: &[String], repositories: &BTreeMap<PathBuf, String>) -> HashSet<String> {
    // Each one has only its own.
    let mut list = vec!["--ignore-missing"];
    list.extend(before.iter().map(String::as_str));
    let repositories = repositories.keys();
    repositories
        .flat_map(|it| listed_commits(it, &list))
        .collect()
}

/// The commits in `repository` that have a name there and that no remote is known to have, the
/// newest first. A remote in one of the directories `going` does not count.
///
/// # Errors
///
/// Fails if git fails, and if this is not all that could be lost.
fn without_a_remote(repository: &Path, going: &[PathBuf]) -> Result<Vec<String>, Error> {
    let git = |args: &[&str]| git_of(repository, args);
    if !git(&["reflog", "exists", "HEAD"]).succeeds()? {
        return Err(Error::other(
            "it has no reflog, so nothing names a commit that is no longer checked out",
        ));
    }
    if !dirs_in(&repository.join("worktrees"))?.is_empty() {
        return Err(Error::other(
            "it has worktrees of its own; remove them with git worktree remove, or git worktree \
             prune if they are gone",
        ));
    }
    // Without an index, nothing was ever checked out or staged.
    let staged = ["diff-index", "--cached", "--quiet", "--no-ext-diff"];
    let staged = git(&staged).args(["--ignore-submodules=dirty", "HEAD"]);
    if repository.join("index").exists() && !staged.succeeds()? {
        return Err(Error::other("it has staged changes that are not committed"));
    }

    let remotes = git(&["remote"]).text()?;
    let (stay, go): (Vec<&str>, Vec<&str>) = remotes.lines().partition(|remote| {
        // One without an address has nothing.
        let are_elsewhere = |options: &[&str]| {
            let urls = git(&["remote", "get-url", "--all"]).args(options);
            let urls = urls.args([remote]).text();
            urls.is_ok_and(|urls| urls.lines().all(|url| is_elsewhere(url, going)))
        };
        // A push can go to another address, and also moves the remote-tracking branch.
        are_elsewhere(&[]) && are_elsewhere(&["--push"])
    });
    let mut commits = git(&["rev-list", "--all", "--reflog", "--not"]);
    for remote in stay {
        // A name can have slashes, so a ref of `a/b` looks like one of `a`. Git forgets what is
        // excluded after each `--glob`.
        let excluded = go.iter().map(|it| format!("--exclude=refs/remotes/{it}/*"));
        commits = commits.args(excluded);
        commits = commits.args([format!("--glob=refs/remotes/{remote}/*")]);
    }
    Ok(commits.text()?.lines().map(str::to_owned).collect())
}

/// Whether the remote at `url` stays if the directories `going` go. One on this machine has to be
/// there now, and it has to be clear which repository Git would use.
fn is_elsewhere(url: &str, going: &[PathBuf]) -> bool {
    let is_word = |text: &str| {
        let is_part = |char: char| char.is_ascii_alphanumeric() || "+-.".contains(char);
        !text.is_empty() && text.chars().all(is_part)
    };
    if let Some((helper, address)) = url.split_once("::")
        && is_word(helper)
    {
        // A program takes the address, and it can also be a path or a command for this machine.
        let protocol = address.split_once("://").map(|(protocol, _)| protocol);
        return protocol.is_some_and(|protocol| is_word(protocol) && protocol != "file");
    }
    let path = match url.strip_prefix("file://") {
        // Git reads `%41` as `A` here.
        Some(path) if path.contains('%') => return false,
        path => path.unwrap_or(url),
    };
    // Git takes what is before a colon for a host, or for a protocol, unless it has a slash.
    let host = path.split_once(':').map(|(host, _)| host);
    if host.is_some_and(|host| !host.contains('/')) {
        return true;
    }
    // Nobody can tell from where a relative one was meant.
    let repository = repository_at(path).filter(|repository| repository.is_absolute());
    repository.is_some_and(|repository| is_whole_without(&repository, going))
}

/// The repository that Git uses for the remote at `path`, or `None` if there is none, or if this
/// is not clear. That is so for a file, which can lead to any other place.
fn repository_at(path: &str) -> Option<PathBuf> {
    // Where Git looks for it, in this order.
    for end in ["/.git", "", ".git/.git", ".git"] {
        let place = PathBuf::from(format!("{path}{end}"));
        match fs::metadata(&place) {
            Ok(found) if found.is_dir() => {
                // One that has it and is broken all the same is not whole.
                if fs::symlink_metadata(place.join("HEAD")).is_ok() {
                    return Some(place);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    None
}

/// Whether `repository` is still there with all its objects if the directories `going` go. It can
/// borrow some from another one, as after `git clone --shared`.
fn is_whole_without(repository: &Path, going: &[PathBuf]) -> bool {
    let Ok(mut needed) = objects_of(repository) else {
        return false;
    };
    needed.push(canonical(repository));
    needed.iter().all(|dir| dir.is_dir() && !is_in(dir, going))
}

/// The directories from which `repository` takes its objects, its own first. A path is canonical
/// if something is there.
///
/// # Errors
///
/// Fails if it is no repository, and if nobody can tell.
fn objects_of(repository: &Path) -> Result<Vec<PathBuf>, Error> {
    let own = ["--path-format=absolute", "--git-path", "objects"];
    let own = git_of(repository, &["rev-parse"]).args(own).path()?;
    let own = own
        .canonicalize()
        .map_err(|error| file_error(&own, &error))?;
    let mut found = vec![own];
    let mut searched = 0;
    // Such a directory can name more of them.
    while let Some(objects) = found.get(searched).cloned() {
        searched += 1;
        let file = objects.join(ALTERNATES);
        let content = read_if_exists(&file)?.unwrap_or_default();
        for line in content.split(|&byte| byte == b'\n') {
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            if line.starts_with(b"\"") {
                let why = format!("{} has a path in quotes", file.display());
                return Err(Error::other(why));
            }
            let place = canonical(&objects.join(OsStr::from_bytes(line)));
            if !found.contains(&place) {
                found.push(place);
            }
        }
    }
    Ok(found)
}

/// Whether the canonical `path` is in one of the directories `dirs`.
fn is_in(path: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| path.starts_with(dir))
}

/// The commits that `repository` still has if the directories `going` go, and that its refs, and
/// what is checked out there, lead to. What is checked out in another worktree of it does not
/// count, because that can be the one that goes. None if nobody can tell.
fn commits_of(repository: &Path, going: &[PathBuf]) -> HashSet<String> {
    if !is_whole_without(repository, going) {
        return HashSet::new();
    }
    listed_commits(repository, &["--single-worktree", "--all"])
}

/// What `git rev-list` with `args` prints in `repository`, or nothing if it fails.
fn listed_commits(repository: &Path, args: &[&str]) -> HashSet<String> {
    let commits = git_of(repository, &["rev-list"]).args(args).text();
    let commits = commits.unwrap_or_default();
    commits.lines().map(str::to_owned).collect()
}

/// Git with `args` in the repository of a submodule, whose files may be gone. It fetches nothing.
pub(super) fn git_of(repository: &Path, args: &[&str]) -> Git {
    git(repository, args)
        .env("GIT_DIR", repository)
        .env("GIT_WORK_TREE", repository)
        .env(PROTOCOLS, "")
}

/// The repositories of submodules below `modules`, also those of submodules in them. The name of
/// a submodule can have slashes, so they are not all directly in it.
pub(super) fn repositories_in(modules: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    for dir in dirs_in(modules)? {
        let has_objects = |dir: &Path| fs::symlink_metadata(dir.join("objects")).is_ok();
        // Without its objects, nothing is left of a repository. But a submodule can be called
        // `lib/objects`, and then this is only `lib`.
        if has_objects(&dir) && !has_objects(&dir.join("objects")) {
            found.extend(repositories_in(&dir.join(MODULES))?);
            found.push(dir);
        } else {
            found.extend(repositories_in(&dir)?);
        }
    }
    Ok(found)
}

/// The directories in `dir`, without links. None if there is no `dir`.
fn dirs_in(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let failed = |error| file_error(dir, &error);
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(failed)?,
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(failed)?;
        if entry.file_type().map_err(failed)?.is_dir() {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

#[cfg(test)]
pub(super) mod tests;
