//! Moving the branch of a worktree together with the index of the worktree itself.
//!
//! Git moves the branch and the files with an index of Nook. If a daemon ends right after that, or
//! the disk is full, the worktree itself still has the index from before. Git then shows what is
//! new as staged to be taken back, and an ordinary commit does take it back. If Git is stopped
//! before the branch moves, files of the new commit can be there already, and the next run would
//! take them for the work of the task.
//!
//! So a note in the Git directory of the worktree says that a move began, until the index is there
//! too. Whoever opens the worktree to work in it [looks for it](TaskGit::finish_move) first.
//! Nothing else has to know that the branch moved. Nook puts no file back: nobody can tell one that
//! Git has written from one that a person has changed since.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use super::sparse::staged::Expected;
use super::{MAX_LISTED, TaskGit, paths};
use crate::Error;
use crate::repository::bases::has_commit;
use crate::repository::git::{Git, listed};
use crate::system::boot::boot_id;
use crate::system::error::describe;
use crate::system::files::{file_error, read_if_exists, remove};
use crate::system::left::group::started_now;
use crate::system::supervisor::git_group::group_of_thread;
use crate::system::supervisor::may_run;

/// The note, in the Git directory of the worktree, see [`Note`].
const NOTE: &str = "nook-index-is-from";

/// The new files that an interrupted move left, beside the [`NOTE`], with a zero byte after each. The
/// commands for a person read it, see [`TaskGit::is_half_moved`].
const NEW_FILES: &str = "nook-new-files";

/// What is noted before a move: `<old> <new>`, the [`Mover`], and each file that only the new commit
/// has, after what it was before. A zero byte is between them, and before the [`END`].
#[derive(Debug, PartialEq, Eq)]
struct Note {
    /// The commit that the index is from.
    old: String,
    /// The one that the branch moves to.
    new: String,
    mover: Option<Mover>,
    added: Added,
}

/// What the note ends with, where another file would begin with what it was before. No part of a path
/// can be taken for that, because a path has no zero byte.
const END: &[u8] = b"end";

/// The files that only the new commit has. One that was in the worktree before the move is with what
/// it was then. While it is still that, it is not from the move, but somebody's own, such as an
/// ignored `.env`.
type Added = BTreeMap<PathBuf, Option<Written>>;

/// When a file was written last, in seconds and nanoseconds, and its number on the disk.
type Written = (i64, i64, u64);

/// The process group in which Git moves the branch.
#[derive(Debug, PartialEq, Eq)]
struct Mover {
    group: u32,
    /// The boot of the computer in which it was started.
    boot: String,
    /// When its leader started, if the system said it.
    started: Option<String>,
}

/// A file that is not as in `HEAD`.
#[derive(Debug, PartialEq, Eq)]
struct Differs {
    path: PathBuf,
    /// Whether it is one that only the new commit has.
    is_new: bool,
    /// `None` if it is gone.
    written: Option<Written>,
}

impl TaskGit {
    /// Moves the branch that is checked out, the files, and the index of the worktree itself to
    /// `commit`, which was made on top of the branch. A submodule keeps the commit that is checked
    /// out in it.
    ///
    /// # Errors
    ///
    /// Fails also if only the index could not be moved, or if Git ended in the middle. The worktree
    /// cannot be opened then until [that is over](Self::finish_move). If Git refuses the move,
    /// everything is as before.
    pub(crate) fn move_to(&self, commit: &str) -> Result<(), Error> {
        self.move_with(|merge| merge, true, commit)
    }

    /// The same, but fails if an ignored file is where `commit` has one. Git overwrites it
    /// otherwise. Only `commit` says which filters run, and not a file that is left out of it.
    pub(crate) fn move_beside_ignored(&self, commit: &str) -> Result<(), Error> {
        let with = |merge: Git| {
            merge
                .args(["--no-overwrite-ignore"])
                .attributes_from(commit)
        };
        self.move_with(with, false, commit)
    }

    /// `overwrites` is whether Git writes over an ignored file.
    fn move_with(
        &self,
        with: impl FnOnce(Git) -> Git,
        overwrites: bool,
        commit: &str,
    ) -> Result<(), Error> {
        let old = self.head()?;
        let added = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        let added = self.git(added).args(["--diff-filter=A", &old, commit]);
        let added = paths(&added.bytes()?).into_iter();
        let mut note = Note {
            added: added.map(|path| (path, None)).collect(),
            mover: match group_of_thread() {
                Some(group) => Some(Mover {
                    group,
                    boot: this_boot()?,
                    started: started_now(group),
                }),
                None => None,
            },
            new: commit.to_owned(),
            old,
        };
        self.read_to_replace(&Expected::default())?;
        let now = |added: &Added| Ok::<_, Error>((self.head()?, self.differing(added)?));
        // Reads the files. Otherwise git takes every one for changed, because it does not know their
        // times.
        let mut before = now(&note.added)?;
        let there = before.1.iter().filter(|it| it.is_new);
        let there: Added = there.map(|it| (it.path.clone(), it.written)).collect();
        if overwrites {
            note.added.extend(there);
        } else if !there.is_empty() {
            // Git leaves them as they are, so they are never from the move, whatever becomes of them.
            note.added.retain(|path, _| !there.contains_key(path));
            before = now(&note.added)?;
        }
        // If this fails, the branch must not move.
        self.write_beside(NOTE, &note.content())?;
        // Without what Git would do after it, which can take minutes.
        let merge = self.git(["-c", "maintenance.auto=false", "-c", "gc.auto=0"]);
        let merge = merge.args(["merge", "--quiet", "--ff-only", "--no-verify-signatures"]);
        // With a setting of the user, Git would put a change away that is in the way, and go on.
        let merge = merge.args(["--no-autostash"]);
        let merged = with(merge).args([commit]).run();
        if merged.is_err() {
            // The index can have the files of the merge, although the branch could not be moved.
            let after = self.read("HEAD").and_then(|()| now(&note.added));
            if after.is_ok_and(|after| after == before) {
                // Git has refused it, which it does before it writes anything.
                remove(&self.git_dir.join(NOTE))?;
            }
        }
        merged?;
        self.publish_index().map_err(|error| is_old(&error))?;
        remove(&self.git_dir.join(NOTE))
    }

    /// Whether a move is noted that has not come to its end.
    pub(crate) fn is_moving(&self) -> Result<bool, Error> {
        Ok(read_if_exists(&self.git_dir.join(NOTE))?.is_some())
    }

    /// Makes sure that nothing is left of a move that did not come to its end. If the branch has
    /// moved, this brings the index of the worktree itself up to date, and what somebody has staged
    /// since stays. If not, the files must be those of `HEAD`: Git had written none, or somebody has
    /// undone or committed all of them.
    ///
    /// # Errors
    ///
    /// Fails if that Git may still run, if the index cannot be brought up to date, also because
    /// somebody staged a change of a file that is different now, and if there can be files of the
    /// move. Nothing is changed then.
    pub(crate) fn finish_move(&self) -> Result<(), Error> {
        let path = self.git_dir.join(NOTE);
        let Some(content) = read_if_exists(&path)? else {
            return Ok(());
        };
        // Git had not begun if the note is not whole.
        if let Some(note) = Note::read(&content) {
            note.ensure_over()?;
            // Of a Git that was killed.
            self.unlock()?;
            if self.head_contains(&note.new)? {
                self.bring_index_from(&note.old)
                    .map_err(|error| is_old(&error))?;
            } else {
                // The times in an index from before say less than the files.
                remove(&self.index)?;
                self.read("HEAD")?;
                let mut differs = self.differing(&note.added)?;
                differs.retain(|it| !it.is_new || note.added.get(&it.path) != Some(&it.written));
                if differs.iter().any(|it| !it.is_new) {
                    let changed = self.changed_without_filters()?;
                    differs.retain(|it| it.is_new || changed.contains(&it.path));
                }
                if !differs.is_empty() {
                    return Err(self.is_half_moved(&differs));
                }
            }
        }
        remove(&self.git_dir.join(NEW_FILES))?;
        remove(&path)
    }

    /// Whether the branch moved and the index of the worktree itself is from before that.
    pub(crate) fn has_old_index(&self) -> Result<bool, Error> {
        let content = read_if_exists(&self.git_dir.join(NOTE))?;
        let note = content.as_deref().and_then(Note::read);
        note.map_or(Ok(false), |note| self.head_contains(&note.new))
    }

    fn head_contains(&self, commit: &str) -> Result<bool, Error> {
        // Git removes a merge that no branch has, some time after it was made.
        if !has_commit(&self.common_dir, commit)? {
            return Ok(false);
        }
        self.git(["merge-base", "--is-ancestor", commit, "HEAD"])
            .succeeds()
    }

    /// The files that are not as in `HEAD`, which the index has to hold: those that it has, and those
    /// of `added` that are there without it, also if they are ignored. Other new files are not from
    /// the move.
    fn differing(&self, added: &Added) -> Result<Vec<Differs>, Error> {
        let changed = self.paths_that_differ("HEAD")?.tracked;
        let mut new = Vec::new();
        let is_there = |path: &PathBuf| fs::symlink_metadata(self.worktree.join(path)).is_ok();
        if added.keys().any(is_there) {
            // Git does not look behind a link.
            new = paths(&self.git(["ls-files", "--others", "-z"]).bytes()?);
            new.retain(|path| added.contains_key(path));
        }
        let changed = changed.into_iter().map(|path| (PathBuf::from(path), false));
        let all = changed.chain(new.into_iter().map(|path| (path, true)));
        let all = all.map(|(path, is_new)| {
            let file = fs::symlink_metadata(self.worktree.join(&path)).ok();
            Differs {
                written: file.map(|it| (it.ctime(), it.ctime_nsec(), it.ino())),
                path,
                is_new,
            }
        });
        Ok(all.collect())
    }

    /// The files of the index that differ from it as they are on the disk. Git also shows a file as
    /// changed that nobody has touched, if a filter would store it in another way, such as one that
    /// was committed with CRLF before `.gitattributes` made it a text. Giving everything up does not
    /// change that.
    fn changed_without_filters(&self) -> Result<Vec<PathBuf>, Error> {
        // The tree without files, which Git knows without having it.
        let empty = self.git(["hash-object", "-t", "tree", "--stdin"]).text()?;
        let git = |args: &[&str]| {
            let plain = [
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.attributesFile=/dev/null",
            ];
            self.git(plain).args(args).attributes_from(empty.trim())
        };
        // Reads the files. Exits with status 1 if one of them differs.
        git(&["update-index", "-q", "--refresh"]).find()?;
        let differs = ["diff-files", "--name-only", "-z", "--no-renames"];
        let differs = git(&differs).args(["--no-ext-diff", "--ignore-submodules=dirty"]);
        Ok(paths(&differs.bytes()?))
    }

    /// The error for a person who has to decide about the files that `differ`, with the commands
    /// for both ways out.
    fn is_half_moved(&self, differ: &[Differs]) -> Error {
        let names = differ.iter().map(|it| {
            let letters = match it.written {
                _ if it.is_new => "??",
                Some(_) => " M",
                None => " D",
            };
            format!("{letters} {}", it.path.display())
        });
        let mut names: Vec<_> = names.take(MAX_LISTED).collect();
        if differ.len() > MAX_LISTED {
            names.push(format!("and {} more", differ.len() - MAX_LISTED));
        }
        let new: Vec<_> = { differ.iter() }.filter(|it| it.is_new).collect();
        let quoted: Option<Vec<_>> = new.iter().map(|it| quoted(&it.path)).collect();
        let (delete, add) = match quoted.filter(|it| it.len() <= MAX_LISTED) {
            Some(new) if new.is_empty() => (String::new(), String::new()),
            Some(new) => {
                let new = new.join(" ");
                (
                    format!(" && rm -f -- {new}"),
                    format!("git --literal-pathspecs add --force -- {new} && "),
                )
            }
            // Too many to read, or a name that no terminal shows as it is.
            None => {
                let ended = |it: &&Differs| [it.path.as_os_str().as_bytes(), b"\0"].concat();
                let list: Vec<_> = new.iter().flat_map(ended).collect();
                if let Err(error) = self.write_beside(NEW_FILES, &list) {
                    return error;
                }
                // Git names the directory, whatever characters its path has.
                let list = format!("< \"$(git rev-parse --absolute-git-dir)/{NEW_FILES}\"");
                (
                    format!(" && xargs -0 rm -f -- {list}"),
                    format!("xargs -0 git --literal-pathspecs add --force -- {list} && "),
                )
            }
        };
        Error::refused(format!(
            "a merge with the base branch or with an earlier task was interrupted while Git wrote its \
             files. A file of the merge and a change that you made can both be among these:\n{}\n\
             Look at them with git status in {}. Then run one of these there:\n\
             to give all of it up: git reset --hard{delete}\n\
             to keep all of it: {add}git commit --all\n\
             After that, the task can go on",
            listed(&names),
            self.worktree.display()
        ))
    }

    /// Writes the file `name` into the Git directory of the worktree.
    fn write_beside(&self, name: &str, content: &[u8]) -> Result<(), Error> {
        let path = self.git_dir.join(name);
        // Made anew, so that a link in its place is not followed.
        remove(&path)?;
        let file = OpenOptions::new().write(true).create_new(true).open(&path);
        let written = file.and_then(|mut file| {
            file.write_all(content)?;
            // Otherwise the branch could have moved after a power failure, and no note says so.
            file.sync_all()?;
            File::open(&self.git_dir)?.sync_all()
        });
        written.map_err(|error| file_error(&path, &error))
    }

    /// Changes each file in the index of the worktree itself that is as in the commit `old` to what
    /// `HEAD` has.
    fn bring_index_from(&self, old: &str) -> Result<(), Error> {
        let copy = self.index.with_extension("own");
        let moved = self.copy_own(&copy).and_then(|is_there| {
            if !is_there {
                return Ok(());
            }
            let merge = ["read-tree", "-m", "-i", old, "HEAD"];
            self.git_in(&self.worktree, &copy, merge).run()?;
            self.mark_left_out(&copy)?;
            self.publish(&copy)
        });
        remove(&copy)?;
        moved
    }
}

impl Note {
    fn content(&self) -> Vec<u8> {
        let mut content = format!("{} {}\0", self.old, self.new).into_bytes();
        if let Some(mover) = &self.mover {
            content.extend(format!("{} {}", mover.group, mover.boot).bytes());
            if let Some(started) = &mover.started {
                // The last one, because it has spaces.
                content.extend(format!(" {started}").bytes());
            }
        }
        for (path, written) in &self.added {
            let written = written.map(|(at, nanos, file)| format!("{at} {nanos} {file}"));
            content.extend(format!("\0{}\0", written.unwrap_or_default()).bytes());
            content.extend(path.as_os_str().as_bytes());
        }
        content.push(0);
        content.extend(END);
        content
    }

    /// What `content` says, if it is whole.
    fn read(content: &[u8]) -> Option<Self> {
        let mut parts = content.split(|&byte| byte == 0);
        let (old, new) = str::from_utf8(parts.next()?).ok()?.split_once(' ')?;
        // An agent can write one too, and Git must not take it for an option.
        let is_commit = |it: &str| !it.is_empty() && it.chars().all(|it| it.is_ascii_hexdigit());
        if !is_commit(old) || !is_commit(new) {
            return None;
        }
        let mover = str::from_utf8(parts.next()?).ok().and_then(|mover| {
            let mut mover = mover.splitn(3, ' ');
            Some(Mover {
                group: mover.next()?.parse().ok()?,
                boot: mover.next()?.to_owned(),
                started: mover.next().map(str::to_owned),
            })
        });
        let mut added = Added::new();
        loop {
            let written = parts.next()?;
            if written == END {
                break;
            }
            let path = parts.next()?;
            let written = str::from_utf8(written).ok().and_then(|written| {
                let mut numbers = written.split(' ');
                Some((
                    numbers.next()?.parse().ok()?,
                    numbers.next()?.parse().ok()?,
                    numbers.next()?.parse().ok()?,
                ))
            });
            added.insert(OsStr::from_bytes(path).into(), written);
        }
        Some(Self {
            old: old.to_owned(),
            new: new.to_owned(),
            mover,
            added,
        })
    }

    /// Fails if the Git that moves the branch may still run. It would go on to write files.
    fn ensure_over(&self) -> Result<(), Error> {
        let Some(mover) = &self.mover else {
            return Ok(());
        };
        let group = mover.group;
        // After another boot, the ID is that of something else.
        if this_boot()? != mover.boot || !may_run(group) {
            return Ok(());
        }
        // It also is if another process has it by now. The system gives it to none while something of
        // the group is left. If nobody knows when one of the two started, they can be the same.
        if let (Some(now), Some(then)) = (started_now(group), &mover.started)
            && now != *then
        {
            return Ok(());
        }
        Err(Error::other(format!(
            "the Git that writes the files of a merge into the worktree may still run, in the process \
             group {group}; try again once it has ended"
        )))
    }
}

fn this_boot() -> Result<String, Error> {
    boot_id().map_err(|error| Error::failed("could not read the boot ID", error))
}

/// `path` for a shell in the worktree, or `None` if it has something that a terminal does not show.
fn quoted(path: &Path) -> Option<String> {
    let path = { path.to_str() }.filter(|path| !path.contains(char::is_control))?;
    // Git takes a colon at the beginning for more than a name.
    Some(format!("'./{}'", path.replace('\'', r"'\''")))
}

fn is_old(why: &Error) -> Error {
    Error::other(format!(
        "a commit in the worktree would take back what nook has merged into its branch, because \
         its index is still from before that, and nook could not bring it up to date: {}; git \
         reset does that, but gives up what is staged",
        describe(why)
    ))
}

#[cfg(test)]
mod tests;
