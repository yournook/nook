//! The two Git directories of the copy: the one that Nook uses, and the one that the lead gets.
//!
//! Both are made in the same way and are the same except for their index. Nook never runs Git with
//! that of the lead, because the lead can write programs into its settings.
//!
//! They have no objects of their own and borrow those of the repository of the project, as after
//! `git clone --shared`. They are not made with that, because it leaves the branch that the person
//! has checked out in them, and borrows nothing from a shallow repository.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rustix::fs::{AtFlags, CWD, renameat, unlinkat};
use rustix::io::Errno;

use super::{NO_ANSWER, dirs};
use crate::Error;
use crate::delete::remove_all;
use crate::environment::Environment;
use crate::git::{Git, Hooks, git};
use crate::task_git::{file_error, paths, read_if_exists};

/// Turns off everything that could make a file differ from its content in the commit, also the
/// filters of the person. It wins over every `.gitattributes`.
const ATTRIBUTES: &str = "* -text -filter -ident -eol -working-tree-encoding\n";

/// Keeps the settings of the person from making files in the Git directory of the lead whenever its
/// Git only looks. Nook would take them for a change.
const QUIET_CONFIG: &str = "[core]\n\tfsmonitor = false\n\tsplitIndex = false\n";

/// Names the repository whose objects are borrowed.
const ALTERNATES: &str = "objects/info/alternates";

/// The ends of the history of a shallow repository.
const SHALLOW: &str = "shallow";

/// What the Git directories need to know of the repository of the project.
#[derive(Debug)]
pub(super) struct Source {
    /// The content of [`ALTERNATES`].
    alternates: Vec<u8>,
    shallow: Option<Vec<u8>>,
    /// The kind of its hashes.
    format: String,
}

impl Source {
    /// Like [`of`](Self::of), but fails if that takes longer than `limit`. Whoever asks holds the lead,
    /// which nobody could clear or start again until the repository answers.
    pub(super) fn in_time(repo: &Path, limit: Duration) -> Result<Self, Error> {
        let (tell, told) = mpsc::channel();
        let repo = repo.to_owned();
        // It ends with its Git. Nobody listens to it after the limit.
        thread::spawn(move || tell.send(Self::of(&repo)));
        told.recv_timeout(limit)
            .unwrap_or_else(|_| Err(Error::other(NO_ANSWER)))
    }

    /// Looks at the repository that has the path `repo`, and changes nothing there.
    pub(super) fn of(repo: &Path) -> Result<Self, Error> {
        let look = [
            "rev-parse",
            "--path-format=absolute",
            "--show-object-format",
            "--git-common-dir",
        ];
        let said = git(repo, look).bytes()?;
        let mut lines = said.splitn(2, |byte| *byte == b'\n');
        let format = String::from_utf8_lossy(lines.next().unwrap_or_default()).into_owned();
        let common = lines.next().unwrap_or_default();
        let common = Path::new(OsStr::from_bytes(
            common.strip_suffix(b"\n").unwrap_or(common),
        ));
        Ok(Self {
            alternates: [quoted(&common.join("objects")), vec![b'\n']].concat(),
            shallow: read_if_exists(&common.join(SHALLOW))?,
            format,
        })
    }
}

/// `path` as Git reads it where it borrows objects, also if it has a line break in it.
fn quoted(path: &Path) -> Vec<u8> {
    let mut quoted = vec![b'"'];
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'\n' => quoted.extend(b"\\n"),
            b'"' | b'\\' => quoted.extend([b'\\', byte]),
            _ => quoted.push(byte),
        }
    }
    quoted.push(b'"');
    quoted
}

/// Git of Nook for the copy.
#[derive(Debug)]
pub(super) struct CopyGit<'a> {
    pub(super) dir: PathBuf,
    /// An empty directory for what is being made, see [`renew_scratch`](Self::renew_scratch).
    pub(super) scratch: PathBuf,
    pub(super) environment: &'a Environment,
}

impl CopyGit<'_> {
    /// Deletes what an earlier call was making. Everything else needs this first.
    pub(super) fn renew_scratch(&self) -> Result<(), Error> {
        remove_all(&self.scratch)
            .and_then(|()| crate::private::create_dir(&self.objects()))
            .map_err(|error| file_error(&self.scratch, &error))
    }

    /// Where the trees without submodules go. Nobody needs them after the call that made them.
    fn objects(&self) -> PathBuf {
        self.scratch.join("objects")
    }

    /// The index that goes with the files in the copy.
    pub(super) fn index(&self) -> PathBuf {
        self.dir.join("index")
    }

    /// Git with `args` on the files in the directory `files` and with the index `index`.
    pub(super) fn run(
        &self,
        files: &Path,
        index: &Path,
        args: impl IntoIterator<Item: AsRef<OsStr>>,
    ) -> Git {
        Git::new(Hooks::Off, Some(self.environment), files)
            .env("GIT_DIR", &self.dir)
            .env("GIT_WORK_TREE", files)
            .env("GIT_INDEX_FILE", index)
            .env("GIT_OBJECT_DIRECTORY", self.objects())
            .env(
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                OsString::from_vec(quoted(&self.dir.join("objects"))),
            )
            // The index must be one file, and Git must read a file again if it can tell that
            // anything about it changed.
            .settings(&[
                "core.splitIndex=false",
                "core.trustctime=true",
                "core.checkStat=default",
                "core.ignoreStat=false",
            ])
            .args(args)
    }

    /// Makes a Git directory for `commit` of `source`, and returns where it is. The caller moves it
    /// to its place.
    pub(super) fn make_dir(&self, source: &Source, commit: &str) -> Result<PathBuf, Error> {
        let format = format!("--object-format={}", source.format);
        Git::new(Hooks::Off, Some(self.environment), &self.scratch)
            // Nook writes `HEAD` itself, whatever the person wants for a new repository.
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .args(["init", "--quiet", "--template=", &format])
            .run()?;
        let made = self.scratch.join(".git");
        let dir = dirs::existing(&made)?;
        self.put(&dir, "info/attributes", Some(ATTRIBUTES.as_bytes()))?;
        let config = made.join("config");
        let mut config = fs::read(&config).map_err(|error| file_error(&config, &error))?;
        config.extend_from_slice(QUIET_CONFIG.as_bytes());
        self.put(&dir, "config", Some(&config))?;
        self.point(&dir, source, commit)?;
        Ok(made)
    }

    /// Makes the Git directory of Nook anew.
    pub(super) fn renew(&self, source: &Source, commit: &str) -> Result<(), Error> {
        let made = self.make_dir(source, commit)?;
        remove_all(&self.dir)
            .and_then(|()| fs::rename(made, &self.dir))
            .map_err(|error| file_error(&self.dir, &error))
    }

    /// Lets the Git directory `dir` have `commit` checked out and borrow from `source`.
    pub(super) fn point(&self, dir: &OwnedFd, source: &Source, commit: &str) -> Result<(), Error> {
        self.put(dir, "HEAD", Some(format!("{commit}\n").as_bytes()))?;
        self.put(dir, ALTERNATES, Some(&source.alternates))?;
        self.put(dir, SHALLOW, source.shallow.as_deref())
    }

    /// Whether the Git directory of Nook borrows from `source` as it is now.
    pub(super) fn is_for(&self, source: &Source) -> Result<bool, Error> {
        let alternates = read_if_exists(&self.dir.join(ALTERNATES))?;
        let shallow = read_if_exists(&self.dir.join(SHALLOW))?;
        Ok(alternates.as_ref() == Some(&source.alternates) && shallow == source.shallow)
    }

    /// Replaces the file `name` in the Git directory `dir`, or deletes it if it has no `contents`.
    fn put(&self, dir: &OwnedFd, name: &str, contents: Option<&[u8]>) -> Result<(), Error> {
        let name = Path::new(name);
        let replace = || {
            let above = name.parent().unwrap_or(Path::new(""));
            let above = dirs::enter(dir.try_clone()?, above)?;
            let file = name.file_name().unwrap_or_default();
            let Some(contents) = contents else {
                return match unlinkat(&above, file, AtFlags::empty()) {
                    Ok(()) | Err(Errno::NOENT) => Ok(()),
                    Err(error) => Err(error.into()),
                };
            };
            let new = self.scratch.join("file");
            fs::write(&new, contents)?;
            Ok::<_, io::Error>(renameat(CWD, &new, &above, file)?)
        };
        replace().map_err(|error| file_error(name, &error))
    }

    /// The submodules of `commit`, each with its hash and its path.
    fn submodules(&self, commit: &str) -> Result<Vec<(String, OsString)>, Error> {
        let list = ["ls-tree", "-r", "-z", "--full-tree", commit];
        let list = self.run(&self.scratch, &self.index(), list).bytes()?;
        let entries = list.split(|byte| *byte == 0).filter_map(|entry| {
            let entry = entry.strip_prefix(b"160000 commit ")?;
            let tab = entry.iter().position(|byte| *byte == b'\t')?;
            let hash = String::from_utf8_lossy(&entry[..tab]).into_owned();
            Some((hash, OsString::from_vec(entry[tab + 1..].to_vec())))
        });
        Ok(entries.collect())
    }

    /// What Nook checks out for `commit`: its tree without the submodules. So Git never looks at
    /// what is at their paths, and whatever the lead puts there is a change.
    pub(super) fn tree_of(&self, commit: &str) -> Result<String, Error> {
        let submodules = self.submodules(commit)?;
        if submodules.is_empty() {
            return Ok(commit.to_owned());
        }
        let index = self.scratch.join("index");
        let git = |args: &[&str]| self.run(&self.scratch, &index, args);
        git(&["read-tree", "--reset", commit]).run()?;
        let paths = submodules.iter().map(|(_, path)| path);
        git(&["update-index", "--force-remove", "--"])
            .args(paths)
            .run()?;
        let tree = git(&["write-tree"]).text()?;
        Ok(tree.trim().to_owned())
    }

    /// Brings the files in `copy` from what the index has to `tree`. Git fails before it changes a
    /// file if one that it would replace is not as in the index, or is not in it.
    pub(super) fn check_out(&self, copy: &Path, tree: &str) -> Result<(), Error> {
        let args = ["read-tree", "-m", "-u", tree];
        self.run(copy, &self.index(), args).run()
    }

    /// Makes the index for the lead in the file `index`. It also has the submodules of `commit`,
    /// as ones that are left out on purpose, or else the lead would see each of them as deleted.
    pub(super) fn make_index_for_lead(&self, index: &Path, commit: &str) -> Result<(), Error> {
        fs::copy(self.index(), index).map_err(|error| file_error(index, &error))?;
        let submodules = self.submodules(commit)?;
        if submodules.is_empty() {
            return Ok(());
        }
        let git = |args: &[&str]| self.run(&self.scratch, index, args);
        let entries = submodules.iter().flat_map(|(hash, path)| {
            let mut entry = OsString::from(format!("160000,{hash},"));
            entry.push(path);
            ["--cacheinfo".into(), entry]
        });
        git(&["update-index", "--add"]).args(entries).run()?;
        let paths = submodules.iter().map(|(_, path)| path);
        git(&["update-index", "--skip-worktree", "--"])
            .args(paths)
            .run()
    }

    /// Whether `path` in the directory `files` is a link that leads to where the one in `index`
    /// does. This needs no object of the project.
    pub(super) fn is_link_as_in(
        &self,
        files: &Path,
        index: &Path,
        path: &Path,
    ) -> Result<bool, Error> {
        let Ok(target) = fs::read_link(files.join(path)) else {
            return Ok(false);
        };
        let file = self.scratch.join("file");
        fs::write(&file, target.as_os_str().as_bytes())
            .map_err(|error| file_error(&file, &error))?;
        let hash = self.run(files, index, ["hash-object", "--no-filters", "--"]);
        let hash = hash.args([&file]).text()?;
        let entry = self.run(files, index, ["--literal-pathspecs", "ls-files", "--stage"]);
        let entry = entry.args([Path::new("--"), path]).text()?;
        Ok(entry.starts_with(&format!("120000 {} ", hash.trim())))
    }

    /// The paths that `git ls-files` lists with `options`.
    pub(super) fn list(
        &self,
        files: &Path,
        index: &Path,
        options: &[&str],
    ) -> Result<Vec<PathBuf>, Error> {
        let list = self.run(files, index, ["ls-files", "-z"]).args(options);
        Ok(paths(&list.bytes()?))
    }
}

#[cfg(test)]
mod tests;
