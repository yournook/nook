//! What an update can change in a worktree, as it was before.
//!
//! Git writes the files first, then the index, and moves the branch last. If it ends in between,
//! because a filter or a hook fails, the disk is full, or somebody kills it, it leaves all of that.
//! The next update would then take these files for changes of the person.
//!
//! So nook copies the files and writes down what it is about to do, before Git starts. The daemon
//! can be killed too, and then the next one reads this [record](Before::read). Nothing of the
//! person is ever lost: Git changes no file that is not as in the commit before, and nook puts back
//! only what is as Git writes it.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use nook_protocol::base::{LeftFile, Unfinished};
use nook_protocol::text::plain;
use serde::{Deserialize, Serialize};

use super::index::{Index, entries, others_in};
use super::raw::Raw;
use super::touched::{MISSING, Made, Now, Touched, Was};
use crate::Error;
use crate::repository::branch::commit_at;
use crate::repository::git::git;
use crate::system::below::{Below, Kind};
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::files::{file_error, is_gone, read_if_exists, remove};
use crate::system::private;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Before {
    place: Raw,
    branch: String,
    from: String,
    to: String,
    /// The file `HEAD` of the worktree, and what it says.
    head: (Raw, Vec<u8>),
    /// The directory with the branches.
    common: Raw,
    /// The copy of each is named by its place in here.
    files: Vec<Touched>,
    /// The directories that were there, of those with one of the files.
    dirs: BTreeSet<Raw>,
    index: Option<Index>,
    /// Git writes it before it changes the first file.
    orig_head: Option<String>,
}

/// The directory of an update.
#[derive(Debug, Clone, Copy)]
pub(super) struct Dir<'a>(pub(super) &'a Path);

impl Dir<'_> {
    fn record(self) -> PathBuf {
        self.0.join("record.json")
    }

    pub(super) fn copies(self) -> PathBuf {
        self.0.join("copies")
    }

    fn copy(self, number: usize) -> PathBuf {
        self.copies().join(number.to_string())
    }

    fn index(self) -> PathBuf {
        self.copies().join("index")
    }

    /// What Git of the update said. Git and all that it starts have a lock on it.
    pub(super) fn said(self) -> PathBuf {
        self.0.join("said")
    }
}

impl Before {
    /// Copies nothing yet. The `place` has the commit `from` of the `branch` checked out.
    pub(super) fn look(
        place: &Path,
        branch: &str,
        (from, to): (&str, &str),
    ) -> Result<Self, Error> {
        let args = ["diff-tree", "-r", "-z", "--no-renames", from, to];
        let listed = git(place, args).bytes()?;
        let mut fields = listed.split(|byte| *byte == 0);
        let below = Below::open(place).map_err(|error| file_error(place, &error))?;
        let (mut files, mut dirs) = (Vec::new(), BTreeSet::new());
        while let (Some(of), Some(path)) = (fields.next(), fields.next()) {
            let of = String::from_utf8_lossy(of);
            let of: Vec<_> = of.split(' ').collect();
            let &[_, mode, _, blob, _] = &of[..] else {
                return Err(Error::git("diff-tree", "unexpected output"));
            };
            let path = Path::new(OsStr::from_bytes(path));
            let to = (mode.to_owned(), blob.to_owned());
            let read = || {
                for dir in dirs_above(path) {
                    if is_dir(&below, dir)? {
                        dirs.insert(dir.to_path_buf().into());
                    }
                }
                Touched::read(&below, path, to)
            };
            files.push(read().map_err(|error| file_error(path, &error))?);
        }
        let dir_of = |what| {
            let args = ["rev-parse", "--path-format=absolute", what];
            git(place, args).path()
        };
        let git_dir = dir_of("--git-dir")?;
        let head = git_dir.join("HEAD");
        Ok(Self {
            place: place.to_path_buf().into(),
            branch: branch.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            head: (
                head.clone().into(),
                read_if_exists(&head)?.unwrap_or_default(),
            ),
            common: dir_of("--git-common-dir")?.into(),
            files,
            dirs,
            index: Index::read(&git_dir)?,
            orig_head: orig_head(place)?,
        })
    }

    /// The bytes of the copies.
    pub(super) fn size(&self) -> Result<u64, Error> {
        let index = self.index.as_ref().map_or(Ok(0), Index::size)?;
        Ok(index + self.files.iter().map(Touched::size).sum::<u64>())
    }

    /// The blobs that Git writes into files.
    pub(super) fn new_blobs(&self) -> impl Iterator<Item = &str> {
        let to = self.files.iter().map(|file| &file.to);
        to.filter(|(mode, _)| mode != MISSING)
            .map(|(_, blob)| &**blob)
    }

    /// Writes the copies, and then the record that says that they are whole. From then on, Git can
    /// change the files.
    pub(super) fn keep(&mut self, dir: Dir<'_>) -> Result<(), Error> {
        let copies = dir.copies();
        private::create_dir(&copies).map_err(|error| file_error(&copies, &error))?;
        let below = self.below()?;
        for (number, file) in self.files.iter_mut().enumerate() {
            let kept = file.keep(&below, &dir.copy(number));
            kept.map_err(|error| file_error(&file.path, &error))?;
        }
        if let Some(index) = &self.index {
            index.keep(&dir.index())?;
        }
        self.write(dir)
    }

    fn write(&self, dir: Dir<'_>) -> Result<(), Error> {
        let record = dir.record();
        let json = serde_json::to_vec(self).expect("it has only texts for keys");
        private::replace(&record, &json).map_err(|error| file_error(&record, &error))
    }

    /// `None` if no update has begun to change anything.
    pub(super) fn read(dir: Dir<'_>) -> Result<Option<Self>, Error> {
        let record = dir.record();
        let Some(bytes) = read_if_exists(&record)? else {
            return Ok(None);
        };
        let what = format!("could not read {}", record.display());
        serde_json::from_slice(&bytes).map_err(|error| Error::failed(what, error))
    }

    fn below(&self) -> Result<Below, Error> {
        Below::open(&self.place).map_err(|error| file_error(&self.place, &error))
    }

    /// Whether the update has come to its end, or somebody has gone on from there. What Git changed
    /// is then theirs, and it is all in a commit.
    pub(super) fn is_settled(&self) -> Result<bool, Error> {
        let (head, said) = &self.head;
        Ok(is_gone(&self.place) == Ok(true)
            || commit_at(&self.common, &self.branch)?.as_ref() != Some(&self.from)
            || read_if_exists(head)?.as_ref() != Some(said))
    }

    /// Git has ended without moving the branch. Returns what is not as before, because nook cannot
    /// put it back, or because somebody else has changed it.
    pub(super) fn put_back(
        &mut self,
        dir: Dir<'_>,
        environment: &Environment,
        was_killed: bool,
    ) -> Result<Option<Unfinished>, Error> {
        try_to(
            "put everything back",
            self.restore(dir, environment, was_killed),
        );
        let left = self.left(dir)?;
        if left.is_some() {
            try_to("write down what is left", self.write(dir));
        }
        Ok(left)
    }

    fn restore(
        &mut self,
        dir: Dir<'_>,
        environment: &Environment,
        was_killed: bool,
    ) -> Result<(), Error> {
        let below = self.below()?;
        try_to("put ORIG_HEAD back", self.put_orig_head_back());
        let made = Made {
            place: &self.place,
            environment,
            to: &self.to,
        };
        let mut by_git = Vec::new();
        let mut last_file = None;
        for (number, file) in self.files.iter().enumerate() {
            // A nook that was killed has left it.
            if let Ok(Some(spot)) = below.find(&file.path) {
                let beside = beside_of(number);
                drop(spot.beside(&beside).and_then(|beside| beside.remove()));
            }
            match file.now(&below, &dir.copy(number), made) {
                Ok(Now::ByGit(at)) => {
                    last_file = last_file.max(at);
                    by_git.push((number, file));
                }
                Ok(Now::AsBefore) => {}
                Ok(Now::ByOthers) => {
                    tracing::info!(file = %file.path.display(), "somebody else has changed it");
                }
                Err(error) => try_to("look at a file", Err(error)),
            }
        }
        self.remove_stale_ref_locks()?;
        let index = match &mut self.index {
            Some(index) => {
                let copy = dir.index();
                index.remove_stale_lock(&copy, was_killed, last_file)?;
                let now = entries(&self.place, None)?;
                let before = entries(&self.place, Some(&copy))?;
                let touched = self.files.iter().map(|file| &*file.path).collect();
                if others_in(&touched, &now) != others_in(&touched, &before) {
                    // Somebody has staged something since, and only they know what belongs together.
                    return Ok(());
                }
                index.is_left = now != before;
                // Before the first file, so that nobody else changes the index meanwhile.
                index.is_left.then(|| index.lock(&copy)).transpose()?
            }
            None => None,
        };
        // A new file can be where a directory was, and the other way round.
        let (new, mut old): (Vec<_>, Vec<_>) =
            { by_git.into_iter() }.partition(|(_, file)| matches!(file.was, Was::Missing));
        put_back(&below, dir, &new);
        self.remove_new_dirs(&below);
        // On a full disk, a small file makes room where Git has written a larger one.
        old.sort_by_key(|(_, file)| file.size());
        put_back(&below, dir, &old);
        if let Some(locked) = index {
            locked.put()?;
        }
        if let Some(index) = &mut self.index {
            index.is_left = false;
        }
        Ok(())
    }

    fn put_orig_head_back(&self) -> Result<(), Error> {
        if orig_head(&self.place)? == self.orig_head {
            return Ok(());
        }
        let update = git(&self.place, ["update-ref"]);
        let update = match &self.orig_head {
            Some(commit) => update.args(["ORIG_HEAD", commit]),
            None => update.args(["-d", "ORIG_HEAD"]),
        };
        update.run()
    }

    /// Those of a Git that was killed while it moved the branch. That of the branch says so, because
    /// it has the new commit.
    fn remove_stale_ref_locks(&self) -> Result<(), Error> {
        let branch = format!("refs/heads/{}.lock", self.branch);
        let branch = self.common.join(branch);
        let is = |lock: &Path, text: &str| {
            let bytes = read_if_exists(lock)?;
            Ok::<_, Error>(bytes.is_some_and(|bytes| bytes.trim_ascii() == text.as_bytes()))
        };
        if !is(&branch, &self.to)? {
            return Ok(());
        }
        let head = self.head.0.with_added_extension("lock");
        // Git writes nothing into it, because the name of the branch stays.
        if is(&head, "")? {
            remove(&head)?;
        }
        remove(&branch)
    }

    /// With those in which Git has not written a file yet.
    fn remove_new_dirs(&self, below: &Below) {
        for file in &self.files {
            for dir in dirs_above(&file.path) {
                if self.dirs.contains(&dir.to_path_buf().into()) {
                    break;
                }
                // Somebody else can have put something there.
                let spot = below.find(dir).ok().flatten();
                if spot.is_some_and(|spot| spot.remove_dir().is_err()) {
                    break;
                }
            }
        }
    }

    /// What is not as before. No Git is needed for this. `None` if there is nothing.
    pub(super) fn left(&self, dir: Dir<'_>) -> Result<Option<Unfinished>, Error> {
        let below = self.below()?;
        let mut left = Vec::new();
        for (number, file) in self.files.iter().enumerate() {
            let copy = dir.copy(number);
            // Nobody knows that it is as before if it cannot be read.
            if !file.is_as_before(&below, &copy).unwrap_or(false) {
                left.push(LeftFile {
                    path: plain(&file.path.to_string_lossy()),
                    back: file.command(&below, &self.place, &copy),
                });
            }
        }
        let index = { self.index.as_ref() }.filter(|it| it.is_left && !it.is_as(&dir.index()));
        left.extend(index.map(|index| LeftFile {
            path: plain(&index.path.to_string_lossy()),
            back: index.command(&dir.index()),
        }));
        let copies = plain(&dir.copies().to_string_lossy());
        Ok((!left.is_empty()).then_some(Unfinished {
            files: left,
            copies,
        }))
    }
}

fn put_back(below: &Below, dir: Dir<'_>, files: &[(usize, &Touched)]) {
    for (number, file) in files {
        let put = file.put_back(below, &dir.copy(*number), &beside_of(*number));
        let put = put.map_err(|error| file_error(&file.path, &error));
        try_to("put a file back", put);
    }
}

fn beside_of(number: usize) -> OsString {
    format!(".nook-puts-back-{number}").into()
}

/// From the nearest one on, without the worktree itself.
fn dirs_above(path: &Path) -> impl Iterator<Item = &Path> {
    let above = path.ancestors().skip(1);
    above.take_while(|dir| !dir.as_os_str().is_empty())
}

fn is_dir(below: &Below, path: &Path) -> io::Result<bool> {
    let kind = below.find(path)?.map(|spot| spot.kind()).transpose()?;
    Ok(kind.flatten() == Some(Kind::Dir))
}

fn orig_head(place: &Path) -> Result<Option<String>, Error> {
    git(place, ["rev-parse", "--verify", "--quiet", "ORIG_HEAD"]).line()
}

/// What fails does not keep nook from the rest.
fn try_to(what: &str, done: Result<(), Error>) {
    if let Err(error) = done {
        let error = describe(&error);
        tracing::warn!(error, "could not {what} after an update of the base branch");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::logging::logged;

    #[test]
    fn the_log_says_what_did_not_work() {
        let failed = Err(Error::other("the disk is full"));
        let ((), log) = logged(|| try_to("put a file back", failed));
        assert!(log.contains("could not put a file back after"), "{log}");
        assert!(log.contains("the disk is full"), "{log}");
    }
}
