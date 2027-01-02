//! A file that an update adds, changes, or deletes, and what was there before.

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, BufRead as _, BufReader, Read};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nook_protocol::text::shell_word;
use serde::{Deserialize, Serialize};

use super::raw::Raw;
use crate::Error;
use crate::repository::git::{Git, Hooks, PROTOCOLS};
use crate::system::below::{Below, Kind, Spot, copy};
use crate::system::environment::Environment;
use crate::system::files::file_error;

pub(super) const MISSING: &str = "000000";
const SUBMODULE: &str = "160000";

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Touched {
    /// Relative to the worktree.
    pub(super) path: Raw,
    pub(super) was: Was,
    /// The mode and the blob in the commit that the branch moves to.
    pub(super) to: (String, String),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Was {
    Missing,
    /// Of a submodule, or of the person.
    Dir,
    Link(Raw),
    File(Stamp),
    /// Git changes nothing if it is in the way.
    Other,
}

/// Another one says that the file may have changed. The second number is the size.
type Stamp = [i64; 5];

/// Who has made what is there now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Now {
    AsBefore,
    /// With the time of a file.
    ByGit(Option<SystemTime>),
    ByOthers,
}

/// What tells whether a file is from Git.
#[derive(Debug, Clone, Copy)]
pub(super) struct Made<'a> {
    pub(super) place: &'a Path,
    pub(super) environment: &'a Environment,
    /// The commit that the branch moves to.
    pub(super) to: &'a str,
}

impl Touched {
    /// Without a copy.
    pub(super) fn read(below: &Below, path: &Path, to: (String, String)) -> io::Result<Self> {
        let was = match below.find(path)? {
            None => Was::Missing,
            Some(spot) => match spot.kind()? {
                None => Was::Missing,
                Some(Kind::Dir) => Was::Dir,
                Some(Kind::Link) => Was::Link(spot.target()?.into()),
                Some(Kind::File) => Was::File(stamp(&spot.open()?.metadata()?)),
                Some(Kind::Other) => Was::Other,
            },
        };
        Ok(Self {
            path: path.to_path_buf().into(),
            was,
            to,
        })
    }

    pub(super) fn size(&self) -> u64 {
        match self.was {
            Was::File([_, size, ..]) => size.cast_unsigned(),
            _ => 0,
        }
    }

    pub(super) fn keep(&mut self, below: &Below, to: &Path) -> io::Result<()> {
        if matches!(self.was, Was::File(_)) {
            let spot = { below.find(&self.path)? }.ok_or(io::ErrorKind::NotFound)?;
            let from = spot.open()?;
            self.was = Was::File(stamp(&from.metadata()?));
            copy(&from, &File::create_new(to)?)?;
        }
        Ok(())
    }

    /// `kept` is the copy, if there is one.
    pub(super) fn is_as_before(&self, below: &Below, kept: &Path) -> io::Result<bool> {
        let spot = below.find(&self.path)?;
        let now = spot.as_ref().map_or(Ok(None), Spot::kind)?;
        Ok(match (&self.was, spot, now) {
            (Was::Other, ..) | (Was::Missing, _, None) | (Was::Dir, _, Some(Kind::Dir)) => true,
            (Was::Link(target), Some(spot), Some(Kind::Link)) => spot.target()? == **target,
            (Was::File(before), Some(spot), Some(Kind::File)) => {
                let file = spot.open()?;
                let now = file.metadata()?;
                stamp(&now) == *before || is_copy(&file, &now, kept)?
            }
            _ => false,
        })
    }

    /// `all` are those of the same update.
    pub(super) fn now(
        &self,
        below: &Below,
        kept: &Path,
        all: &[Self],
        made: Made<'_>,
    ) -> Result<Now, Error> {
        let failed = |error| file_error(&self.path, &error);
        if self.is_as_before(below, kept).map_err(failed)? {
            return Ok(Now::AsBefore);
        }
        // Git deletes a file before it writes the new one.
        let Some(spot) = below.find(&self.path).map_err(failed)? else {
            return Ok(Now::ByGit(None));
        };
        let (mode, blob) = &self.to;
        let (is_by_git, at) = match spot.kind().map_err(failed)? {
            None => (true, None),
            Some(Kind::Dir) => {
                let is_in_it = |it: &Self| it.path != self.path && it.path.starts_with(&*self.path);
                (mode == SUBMODULE || all.iter().any(is_in_it), None)
            }
            Some(Kind::Link) if mode != MISSING => {
                let target = spot.target().map_err(failed)?;
                let written = made.git().args(["cat-file", "blob", blob]).bytes()?;
                (target.as_os_str().as_bytes() == written, None)
            }
            Some(Kind::File) if mode != MISSING => {
                let at = spot.open().and_then(|file| file.metadata()?.modified());
                (self.is_from_git(&spot, made)?, Some(at.map_err(failed)?))
            }
            Some(_) => (false, None),
        };
        Ok(if is_by_git {
            Now::ByGit(at)
        } else {
            Now::ByOthers
        })
    }

    fn is_from_git(&self, spot: &Spot<'_>, made: Made<'_>) -> Result<bool, Error> {
        let open = || spot.open().map_err(|error| file_error(&self.path, &error));
        let (_, blob) = &self.to;
        let hash = made
            .git()
            .args(["hash-object", "--stdin", "--path"])
            .args([&*self.path])
            .input(open()?)
            .output()?;
        if hash.status.success() && hash.stdout.trim_ascii() == blob.as_bytes() {
            return Ok(true);
        }
        // Not every filter gives back what it was made from. And if Git was killed, or the disk was
        // full, the file ends early.
        let filtered = made.git().args(["cat-file", "--filters", "--path"]);
        for written in [
            made.git().args(["cat-file", "blob", blob]),
            filtered.args([&*self.path]).args([blob]),
        ] {
            let written = written.env(PROTOCOLS, "").stream(u64::MAX, "")?;
            // A filter that fails now has not made the file either.
            if begins(written, open()?).unwrap_or(false) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn put_back(&self, below: &Below, kept: &Path, beside: &OsStr) -> io::Result<()> {
        let spot = below.make_way(&self.path)?;
        match &self.was {
            Was::Other => Ok(()),
            Was::Missing => match spot.kind()? {
                Some(Kind::Dir) => spot.remove_dir(),
                _ => spot.remove(),
            },
            Was::Dir => {
                spot.remove()?;
                spot.make_dir()
            }
            Was::Link(target) => {
                let beside = spot.beside(beside)?;
                beside.link_to(target)?;
                beside.rename(&spot).inspect_err(|_| drop(beside.remove()))
            }
            Was::File([_, size, ..]) => {
                let copy = File::open(kept)?;
                if copy.metadata()?.size().cast_signed() != *size {
                    return Err(io::Error::other("the copy of the file is not whole"));
                }
                let beside = spot.beside(beside)?;
                { beside.copy_from(&copy).and_then(|()| beside.rename(&spot)) }
                    .inspect_err(|_| drop(beside.remove()))
            }
        }
    }

    /// The command for a shell that brings it back. What is in the way moves aside, so that the
    /// command never writes through a link.
    pub(super) fn command(&self, below: &Below, place: &Path, kept: &Path) -> Option<String> {
        let at = place.join(&*self.path);
        let word = |path: &Path| path.to_str().map(shell_word);
        let puts = match &self.was {
            Was::File(_) => format!("cp -p {} {}", word(kept)?, word(&at)?),
            Was::Link(target) => format!("ln -s {} {}", word(target)?, word(&at)?),
            Was::Missing | Was::Dir | Was::Other => return None,
        };
        let mut steps = Vec::new();
        if let Some(blocking) = self.blocking(below) {
            let blocking = place.join(blocking);
            let aside = blocking.with_added_extension("aside");
            steps.push(format!("mv {} {}", word(&blocking)?, word(&aside)?));
        }
        let parent = self.path.parent()?;
        if below.find(&self.path).ok()?.is_none() {
            steps.push(format!("mkdir -p {}", word(&place.join(parent))?));
        }
        steps.push(puts);
        Some(steps.join(" && "))
    }

    /// The first part of the path that has something else than what was there.
    fn blocking(&self, below: &Below) -> Option<PathBuf> {
        let mut above: Vec<_> = self.path.ancestors().collect();
        above.reverse();
        let is_file = matches!(self.was, Was::File(_));
        let blocking = above.into_iter().skip(1).find(|part| {
            let kind = below.find(part).ok().flatten();
            match kind.and_then(|spot| spot.kind().ok().flatten()) {
                None => false,
                Some(Kind::Dir) => **part == *self.path,
                Some(Kind::File) => **part != *self.path || !is_file,
                Some(Kind::Link | Kind::Other) => true,
            }
        });
        blocking.map(Path::to_owned)
    }
}

impl Made<'_> {
    /// The `.gitattributes` are those that Git has used, also if it has not written them yet.
    fn git(&self) -> Git {
        Git::new(Hooks::Off, Some(self.environment), self.place).attributes_from(self.to)
    }
}

/// Whether `written` begins with the whole `file`.
fn begins(mut written: impl Read, file: File) -> io::Result<bool> {
    let mut file = BufReader::new(file);
    loop {
        let part = file.fill_buf()?;
        if part.is_empty() {
            return Ok(true);
        }
        let mut same = vec![0; part.len()];
        match written.read_exact(&mut same) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            read => read?,
        }
        if same != part {
            return Ok(false);
        }
        file.consume(same.len());
    }
}

fn is_copy(file: &File, now: &Metadata, kept: &Path) -> io::Result<bool> {
    let copy = match File::open(kept) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        copy => copy?,
    };
    let before = copy.metadata()?;
    Ok(
        before.size() == now.size() && before.mode() == now.mode() && {
            begins(copy, file.try_clone()?)?
        },
    )
}

fn stamp(now: &Metadata) -> Stamp {
    [
        now.ino().cast_signed(),
        now.size().cast_signed(),
        now.mtime(),
        now.mtime_nsec(),
        now.ctime_nsec() ^ now.ctime(),
    ]
}
