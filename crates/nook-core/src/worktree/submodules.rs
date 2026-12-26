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
//! a teardown it goes all the same, and everything in it is [kept](super::kept).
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

use super::clean::{canonical, not_removed};
use super::rest::Keeper;
use super::{kept, remove_listed};
use crate::Error;
use crate::error::describe;
use crate::git::{Git, PROTOCOLS, git};
use crate::task_git::{TaskGit, dir_of, file_error, read_if_exists};

/// Where the repositories of submodules are in the Git directory of a worktree.
pub(super) const MODULES: &str = "modules";

/// What Nook calls them once the worktree goes.
pub(super) const ASIDE: &str = "nook-modules";

/// Why something in a submodule could be lost with the worktree.
#[derive(Debug)]
pub(super) struct Doubt {
    /// Such as `the submodule sub has the commit …`.
    pub(super) why: String,
    /// The newest commit that would be lost, and the repository that has it. `None` if nobody can
    /// tell what would be.
    pub(super) commit: Option<(PathBuf, String)>,
}

impl Doubt {
    fn cannot_tell(name: &str, error: &Error) -> Self {
        let error = describe(error);
        Self {
            why: format!(
                "nobody can tell whether everything in {name} is somewhere else too: {error}"
            ),
            commit: None,
        }
    }

    /// Why `worktree` stays, and what a person can do.
    fn refusal(&self, worktree: &Path) -> Error {
        let way_out = self.commit.as_ref().map_or_default(|(repository, commit)| {
            let git = git_in(repository);
            format!(
                "; if no branch of a remote has it, push it to one with {git} push <remote> \
                 {commit}:refs/heads/<branch>, and in a shallow clone, which does not note that, \
                 run {git} fetch --unshallow <remote> <branch>:refs/remotes/<remote>/<branch> \
                 after it; or if you do not need it, remove the worktree with git worktree remove \
                 --force, without the teardown"
            )
        });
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

/// Looks for commits in submodules that could be lost with the worktree of `git`, and for what
/// is staged in one that is no longer in its place. Returns at most one doubt for each repository,
/// and none if nothing would be lost. `submodules` are the paths of those that are filled in, also
/// in other submodules. `before` are the commits that the setup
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

/// The commits that have a name now in a submodule of `worktree`, and that no remote is known to
/// have. No agent may have been in the worktree. `index` is as for [`TaskGit::open`].
pub(super) fn named(worktree: &Path, index: PathBuf) -> Result<BTreeSet<String>, Error> {
    let git = TaskGit::open(worktree, index)?;
    let going = [canonical(worktree), canonical(git.git_dir())];
    let repositories = repositories_of(worktree, &going[1], &git.submodules()?);
    let mut found = BTreeSet::new();
    for repository in repositories
        .map_err(|doubt| Error::other(doubt.why))?
        .keys()
    {
        // If nobody can tell now, that will keep the worktree later, too.
        let unknown = without_a_remote(repository, &going).unwrap_or_default();
        // What these lead to is not recorded, because that can be the whole history.
        let named = listed_commits(repository, &["--no-walk", "--all", "--reflog"]);
        found.extend(unknown.into_iter().filter(|commit| named.contains(commit)));
    }
    Ok(found)
}

/// Makes Git forget `worktree`, whose directory is gone, if its Git directory has nothing that
/// would be lost, for which `before` is as for [`look`]. If Nook has moved the directory away
/// itself to keep it, the rest is [kept](kept::go_on) as well. The caller holds the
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
            let doubts = look_in(worktree, dirs, &[], before, keeper);
            let Some(doubt) = doubts.first() else {
                return without_modules(&git_dir, remove);
            };
            let kept = kept::go_on(repo, worktree, dirs, &doubts)?;
            return kept.map_or_else(|| Err(doubt.refusal(worktree)), |kept| Ok(Some(kept)));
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
    going.extend(keeper.map(|keeper| canonical(keeper.nook.root())));

    let mut doubts = Vec::new();
    let mut lost = Vec::new();
    for (repository, name) in &repositories {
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
        commit: Some((repository.to_path_buf(), newest.clone())),
    }
}

/// The commits `before` and all that they lead to, as far as the `repositories` have them.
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
/// there now.
fn is_elsewhere(url: &str, going: &[PathBuf]) -> bool {
    let path = url.strip_prefix("file://").unwrap_or(url);
    // Git takes what is before a colon for a host, or for a protocol, unless it has a slash.
    let host = path.split_once(':').map(|(host, _)| host);
    if host.is_some_and(|host| !host.contains('/')) {
        return true;
    }
    // Where Git looks for it, in this order.
    let places = ["/.git", "", ".git/.git", ".git"].map(|end| format!("{path}{end}"));
    let mut places = places.iter().map(Path::new);
    let repository = places.find(|place| place.join("HEAD").exists());
    // Nobody can tell from where a relative one was meant.
    repository.is_some_and(|it| it.is_absolute() && is_whole_without(it, going))
}

/// Whether `repository` still has all its objects if the directories `going` go. It can borrow
/// some from another one, as after `git clone --shared`.
fn is_whole_without(repository: &Path, going: &[PathBuf]) -> bool {
    let Ok(counted) = git_of(repository, &["count-objects", "--verbose"]).text() else {
        return false;
    };
    let borrowed = counted
        .lines()
        .filter_map(|line| line.strip_prefix("alternate: "));
    let own = repository.join("objects");
    borrowed.map(PathBuf::from).chain([own]).all(|objects| {
        let place = objects.canonicalize();
        place.is_ok_and(|place| !going.iter().any(|dir| place.starts_with(dir)))
    })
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
fn git_of(repository: &Path, args: &[&str]) -> Git {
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
