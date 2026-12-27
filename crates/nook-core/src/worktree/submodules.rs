//! Whether the commits in the submodules of a worktree can be found again once it is gone.
//!
//! The repository of a submodule is in the Git directory of the worktree, or in the submodule
//! itself, and goes with the worktree. So each commit in it that has a name must be somewhere
//! else: on a remote, as far as a remote-tracking branch says, or in a submodule of the repository
//! itself. Or the setup [brought it in](crate::event::WorktreePrepared::in_submodules) before any
//! agent, or one that leads to it. In a shallow clone, often no remote-tracking branch does. What
//! the repository names for a submodule proves nothing, also not at the start of the task, because
//! that can be the work of another agent. A name is a branch, a tag, a stash or any other ref, what
//! is checked out, each entry of a reflog, and what Git [notes](super::commits) besides. If nobody
//! can tell, the worktree stays. So does one with a repository that needs the objects of another one
//! that goes, because the teardown could delete those: a commit that somebody makes meanwhile could
//! then not be pushed anymore.
//!
//! What Git [put aside](commits::put_aside) in the worktree itself is nowhere else either, so the
//! same check looks at that.
//!
//! An agent can write the settings of a submodule, and they can name programs. The commands here
//! only read refs, commits, and the index, for which Git runs none, and they fetch nothing.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::clean::{canonical, not_removed};
use super::commits;
use super::entry::git_dir_of;
use super::remove_listed;
use super::rest::Keeper;
use crate::Error;
use crate::error::describe;
use crate::git::{Git, PROTOCOLS, git};
use crate::paths::NookDir;
use crate::task_git::{TaskGit, dir_of, file_error, read_if_exists};

/// Where the repositories of submodules are in the Git directory of a worktree.
const MODULES: &str = "modules";

/// What a submodule is called in an error, before its path.
const SUBMODULE: &str = "submodule";

/// The file with the objects of a repository that names other directories with some.
const ALTERNATES: &str = "info/alternates";

/// The status with which Git ends if it only says how a command is used.
const WRONG_USAGE: i32 = 129;

/// What a person can always do with `worktree` of the repository `common_dir`, also if nobody can
/// tell what would be lost.
fn give_up(common_dir: &Path, worktree: &Path) -> String {
    format!(
        "if you need nothing that only the worktree has, such as changes that are not committed, \
         remove it with {} worktree remove --force {}, without the teardown",
        git_in(common_dir),
        quoted(worktree)
    )
}

/// How a command begins that a person can run in any directory to use `repository`. The settings of
/// that of a submodule name the files of the submodule, which may be gone.
pub(super) fn git_in(repository: &Path) -> String {
    format!("git --git-dir={} --work-tree=.", quoted(repository))
}

/// `path` as one word of the shell, also if it is not UTF-8 and so cannot be in a message.
fn quoted(path: &Path) -> String {
    if let Some(path) = path.to_str() {
        return format!("'{}'", path.replace('\'', r"'\''"));
    }
    let mut format = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/.-_".contains(&byte) {
            format.push(byte.into());
        } else {
            write!(format, r"\{byte:03o}").expect("a string takes everything");
        }
    }
    format!(r#""$(printf '{format}')""#)
}

/// Fails if removing the worktree of `git` could lose what Git put aside in it, a commit in a
/// submodule, or something that is staged in one that is no longer in its place. Also fails if one
/// needs the objects of another repository that goes. `submodules` are the paths of those that are filled in, also in other
/// submodules. `before` are the commits that the setup
/// [brought in](crate::event::WorktreePrepared::in_submodules). Nothing in the directory of Nook,
/// that of `keeper`, counts as somewhere else, because Nook deletes the temporary files and the
/// worktrees there.
///
/// The error is [`Error::Refused`] unless Git failed in one of the submodules, or a file in there
/// could not be read. Those can be over in a moment.
pub(super) fn check(
    git: &TaskGit,
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    let dirs = (git.git_dir(), git.common_dir());
    let submodules = (SUBMODULE, submodules);
    check_in(git.worktree(), dirs, submodules, before, keeper)
}

/// Like [`check`], but for other `repositories` in the worktree, such as one that the setup cloned.
pub(super) fn check_repositories(
    git: &TaskGit,
    repositories: &[PathBuf],
    before: &[String],
    keeper: Keeper<'_>,
) -> Result<(), Error> {
    let dirs = (git.git_dir(), git.common_dir());
    let repositories = ("repository", repositories);
    check_in(git.worktree(), dirs, repositories, before, Some(keeper))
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
    /// Those of `worktree` now. `index` is as for [`TaskGit::open`]. As in [`check`], nothing in
    /// the directory of `nook` counts as somewhere else.
    pub(super) fn now(nook: &NookDir, worktree: &Path, index: PathBuf) -> Result<Self, Error> {
        let git = TaskGit::open(worktree, index)?;
        let git_dir = canonical(git.git_dir());
        let submodules = git.submodules()?;
        let repositories = repositories_of(worktree, &git_dir, (SUBMODULE, &submodules));
        let repositories = repositories.map_err(Error::other)?;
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
/// would be lost, for which `before` is as for [`check`]. Git itself would not look. The caller
/// holds the [`ProjectLock`](crate::lock::ProjectLock). Returns what could not be deleted.
pub(super) fn remove_gone(
    repo: &Path,
    worktree: &Path,
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<Option<String>, Error> {
    if let Some(git_dir) = git_dir_of(repo, worktree)? {
        let common_dir = dir_of(repo, "--git-common-dir")?;
        let none = (SUBMODULE, &[][..]);
        check_in(worktree, (&git_dir, &common_dir), none, before, keeper)?;
    }
    remove_listed(repo, &[], worktree, keeper)
}

fn check_in(
    worktree: &Path,
    (git_dir, common_dir): (&Path, &Path),
    filled_in: (&str, &[PathBuf]),
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    let git_dir = canonical(git_dir);
    let stays = |why: &str| Error::refused(not_removed(worktree, why).to_string());
    let give_up = give_up(common_dir, worktree);
    let unclear = |why: String| not_removed(worktree, &format!("{why}; {give_up}"));
    let aside = commits::put_aside(&git_dir, common_dir);
    let aside = aside.map_err(|error| error.reworded(unclear(describe(&error)).to_string()))?;
    if let Some(commit) = aside {
        return Err(stays(&format!(
            "git merge or git rebase put changes aside in it, and only the commit {commit} has \
             them; keep them with git branch <name> {commit}, or move them to the stash with git \
             merge --quit or git rebase --quit in the worktree"
        )));
    }
    let repositories = repositories_of(worktree, &git_dir, filled_in).map_err(unclear)?;
    let mut going = vec![canonical(worktree), git_dir];
    let with_worktree = going.clone();
    going.extend(keeper.map(|keeper| canonical(keeper.nook.root())));

    let mut lost = Vec::new();
    for (repository, name) in &repositories {
        let unclear = |error: Error| {
            let text = unclear(cannot_tell(name, &error)).to_string();
            error.reworded(text)
        };
        let needed = needs(repository, name, &with_worktree, &going).map_err(unclear)?;
        if let Some(why) = needed {
            return Err(stays(&why));
        }
        let commits = without_a_remote(repository, &going).map_err(unclear)?;
        lost.push((repository, name, commits));
    }
    // What cannot be read there proves nothing, and also not that a commit is nowhere else.
    let mut unread = None;
    let others = repositories_in(&common_dir.join(MODULES));
    let others = others.unwrap_or_else(|error| {
        unread = Some(error);
        Vec::new()
    });
    let others = others.iter().map(|other| commits_of(other, &going));
    let own = repositories.keys().map(|own| led_to(before, own));
    let mut not_lost = own.chain(others);
    loop {
        lost.retain(|(_, _, commits)| !commits.is_empty());
        // Usually nothing is left to look for.
        let Some((repository, name, commits)) = lost.first() else {
            return Ok(());
        };
        let Some(has) = not_lost.next() else {
            let why = only_there(repository, name, commits);
            let why = format!("{why}; or {give_up}");
            return Err(match unread {
                None => stays(&why),
                Some(error) => {
                    let error = describe(&error);
                    not_removed(worktree, &format!("{why}; not every one was read: {error}"))
                }
            });
        };
        let has = has.unwrap_or_else(|error| {
            unread = Some(error);
            HashSet::new()
        });
        for (_, _, commits) in &mut lost {
            commits.retain(|commit| !has.contains(commit));
        }
    }
}

fn cannot_tell(name: &str, error: &Error) -> String {
    let error = describe(error);
    format!("nobody can tell whether everything in {name} is somewhere else too: {error}")
}

/// The repositories at the paths `filled_in` in `worktree`, after the word for one, and those of
/// submodules whose files are gone, each with what it is called in an error. `git_dir` is the
/// canonical Git directory of the worktree. Fails with the reason if nobody can tell.
fn repositories_of(
    worktree: &Path,
    git_dir: &Path,
    (word, filled_in): (&str, &[PathBuf]),
) -> Result<BTreeMap<PathBuf, String>, String> {
    let inner_of = |git_dir: &Path, name: &str| {
        let inner = repositories_in(&git_dir.join(MODULES));
        inner.map_err(|error| cannot_tell(name, &error))
    };
    let mut inner = inner_of(git_dir, "the submodules")?;
    let mut repositories = BTreeMap::new();
    for path in filled_in {
        let dir = worktree.join(path);
        let pointer = fs::symlink_metadata(dir.join(".git"));
        // The teardown can have deleted it.
        if pointer.is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            continue;
        }
        let name = format!("the {word} {}", path.display());
        // Git would take the repository around it if this did not name it.
        let own = ["--git-dir=.git", "rev-parse", "--absolute-git-dir"];
        let own = git(&dir, own).env(PROTOCOLS, "").path();
        let own = canonical(&own.map_err(|error| cannot_tell(&name, &error))?);
        inner.extend(inner_of(&own, &name)?);
        repositories.insert(own, name);
    }
    for own in inner {
        let name = format!("the repository {} of a submodule", own.display());
        repositories.entry(own).or_insert(name);
    }
    Ok(repositories)
}

/// Says that only the `repository` of the submodule `name` has the `commits`, the newest first, and
/// what a person can do.
fn only_there(repository: &Path, name: &str, commits: &[String]) -> String {
    let more = match commits.len() {
        1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    let newest = &commits[0];
    let git = git_in(repository);
    format!(
        "{name} has the commit {newest}{more}, and Nook knows of no remote and no submodule of the \
         repository that has it too; if no branch of a remote has it, push it to one with {git} \
         push <remote> {newest}:refs/heads/<branch>, and in a shallow clone, which does not note \
         that, run {git} fetch --unshallow <remote> <branch>:refs/remotes/<remote>/<branch> after \
         it"
    )
}

/// Says why the `repository` of the submodule `name` needs objects that the teardown could delete,
/// if it does, and what a person can do: others than its own in one of the directories `going`.
/// Fails if its own are in one of those, but not in one of `with_worktree`.
fn needs(
    repository: &Path,
    name: &str,
    with_worktree: &[PathBuf],
    going: &[PathBuf],
) -> Result<Option<String>, Error> {
    let all = objects_of(repository)?;
    let (own, borrowed) = all.split_first().expect("the first ones are its own");
    for part in [own, repository] {
        if is_in(part, going) && !is_in(part, with_worktree) {
            return Err(Error::refused(format!(
                "it needs {}, which goes with the temporary files of the task; move its repository \
                 to the submodule, in place of the file .git",
                part.display()
            )));
        }
    }
    // Without those that are gone already, Git says itself what is missing.
    let mut borrowed = borrowed.iter();
    let objects = borrowed.find(|objects| objects.is_dir() && is_in(objects, going));
    Ok(objects.map(|objects| {
        format!(
            "{name} needs the objects in {}, which goes with the worktree or with the temporary \
             files of the task; to give it all that it needs, run {} repack -a -d && rm {}",
            objects.display(),
            git_in(repository),
            quoted(&own.join(ALTERNATES))
        )
    }))
}

/// The commits `before` and all that they lead to, as far as the `repository` has them. A commit
/// names those before it, so nobody can add one to them later. And in a repository that the setup
/// made, nobody else had made one of them.
fn led_to(before: &[String], repository: &Path) -> Result<HashSet<String>, Error> {
    let mut list = git_of(repository, &["rev-list", "--ignore-missing"]).args(before);
    let output = list.output()?;
    match output.status.code() {
        Some(0) => Ok(lines_of(&String::from_utf8_lossy(&output.stdout))),
        // It has none of them, and for Git that is the same as if none was named.
        Some(WRONG_USAGE) => Ok(HashSet::new()),
        _ => Err(list.failure(&output)),
    }
}

fn lines_of(text: &str) -> HashSet<String> {
    text.lines().map(str::to_owned).collect()
}

/// The commits in `repository` that have a name there and that no remote is known to have, the
/// newest first. A remote in one of the directories `going` does not count.
///
/// # Errors
///
/// Fails if git fails, and if this is not all that could be lost.
fn without_a_remote(repository: &Path, going: &[PathBuf]) -> Result<Vec<String>, Error> {
    let git = |args: &[&str]| git_of(repository, args);
    // Where the refs and the reflogs are, in the one format or in the other.
    for names in ["refs", "logs", "reftable"] {
        ensure_readable(&repository.join(names))?;
    }
    if !git(&["reflog", "exists", "HEAD"]).succeeds()? {
        return Err(Error::refused(
            "it has no reflog, so nothing names a commit that is no longer checked out",
        ));
    }
    if !dirs_in(&repository.join("worktrees"))?.is_empty() {
        return Err(Error::refused(
            "it has worktrees of its own; remove them with git worktree remove, or git worktree \
             prune if they are gone",
        ));
    }
    // Without an index, nothing was ever checked out or staged.
    let staged = ["diff-index", "--cached", "--quiet", "--no-ext-diff"];
    let staged = git(&staged).args(["--ignore-submodules=dirty", "HEAD"]);
    let has_index = read_if_exists(&repository.join("index"))?.is_some();
    if has_index && !staged.succeeds()? {
        return Err(Error::refused(
            "it has staged changes that are not committed",
        ));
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
    let commits = git(&["rev-list", "--all", "--reflog"]);
    let commits = commits.args(commits::noted(repository)?);
    let mut commits = commits.args(["--not"]);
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
    objects_of(repository).is_ok_and(|needed| are_whole_without(repository, needed, going))
}

/// The same if the repository [needs](objects_of) the objects in the directories `needed`.
fn are_whole_without(repository: &Path, mut needed: Vec<PathBuf>, going: &[PathBuf]) -> bool {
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
                return Err(Error::refused(why));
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
/// count, because that can be the one that goes. None if it does not stay whole.
fn commits_of(repository: &Path, going: &[PathBuf]) -> Result<HashSet<String>, Error> {
    if !are_whole_without(repository, objects_of(repository)?, going) {
        return Ok(HashSet::new());
    }
    commits_in(repository, &["--single-worktree", "--all"])
}

/// What `git rev-list` with `args` prints in `repository`, or nothing if it fails.
fn listed_commits(repository: &Path, args: &[&str]) -> HashSet<String> {
    commits_in(repository, args).unwrap_or_default()
}

/// What `git rev-list` with `args` prints in `repository`.
fn commits_in(repository: &Path, args: &[&str]) -> Result<HashSet<String>, Error> {
    let commits = git_of(repository, &["rev-list"]).args(args).text()?;
    Ok(lines_of(&commits))
}

/// Git with `args` in `repository`, that of a submodule or of a worktree, whose files may be gone.
/// It fetches nothing.
pub(super) fn git_of(repository: &Path, args: &[&str]) -> Git {
    git(repository, args)
        .env("GIT_DIR", repository)
        .env("GIT_WORK_TREE", repository)
        .env(PROTOCOLS, "")
}

/// The repositories of submodules below `modules`, also those of submodules in them. The name of
/// a submodule can have slashes, so they are not all directly in it.
fn repositories_in(modules: &Path) -> Result<Vec<PathBuf>, Error> {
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
pub(super) fn dirs_in(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut entries = entries_in(dir)?;
    entries.retain(|(_, is_dir)| *is_dir);
    Ok(entries.into_iter().map(|(path, _)| path).collect())
}

/// What is in `dir`, each with whether it is a directory and no link. Nothing if there is no `dir`.
pub(super) fn entries_in(dir: &Path) -> Result<Vec<(PathBuf, bool)>, Error> {
    let failed = |error| file_error(dir, &error);
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(failed)?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(failed)?;
        let is_dir = entry.file_type().map_err(failed)?.is_dir();
        found.push((entry.path(), is_dir));
    }
    Ok(found)
}

/// Fails if a file in `dir` or below it cannot be read. Git leaves out such a ref or reflog, says
/// at most a warning, and ends as if there was none.
pub(super) fn ensure_readable(dir: &Path) -> Result<(), Error> {
    for (path, is_dir) in entries_in(dir)? {
        if is_dir {
            ensure_readable(&path)?;
        } else {
            read_if_exists(&path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
