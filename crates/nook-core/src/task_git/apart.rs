//! Git that works on the files of a worktree and changes nothing in its repository.
//!
//! It has a Git directory of its own, with a copy of the index, and reads the objects of the
//! repository. So it takes no lock there, and an agent notices nothing of it. Of the settings, it
//! has only those that say how a file is read and merged. None that names a program is among them:
//! no hook, no filter, no merge driver, and no other one can run, whatever an agent writes to the
//! repository meanwhile. An object that is missing is not fetched either.

use std::os::unix::fs::symlink;
use std::path::Path;
use std::{fs, io};

use super::sparse::PATTERNS;
use super::{TaskGit, alternate, file_error, read_if_exists};
use crate::Error;
use crate::git::{Git, Hooks, PROTOCOLS};

/// The settings that count, as `git config` writes their names. `merge.default` is only the name of a
/// driver. Without the program of that one, which is not here, Git merges as text.
const SETTINGS: &str = concat!(
    "^(core[.](autocrlf|eol|ignorecase|filemode|symlinks|precomposeunicode|excludesfile|",
    "attributesfile|sparsecheckout|sparsecheckoutcone)|",
    "merge[.](default|renormalize|renames|renamelimit|directoryrenames)|",
    "diff[.](algorithm|renames|renamelimit)|extensions[.]objectformat)$"
);

/// The directory for objects next to the Git directories that share it.
const OBJECTS: &str = "objects";

/// How large a file of Git may be that Nook copies. The index has about 100 bytes for each file.
const MAX_BYTES: u64 = 200_000_000;

/// Creates the directory for the objects that are made apart, in `dir`. Git there finds those of the
/// repository `common_dir` too.
pub(crate) fn share_objects(dir: &Path, common_dir: &Path) -> Result<(), Error> {
    let info = dir.join(OBJECTS).join("info");
    fs::create_dir_all(&info).map_err(|error| file_error(&info, &error))?;
    let mut path = alternate(&common_dir.join("objects"));
    path.push('\n');
    write(&info.join("alternates"), path.as_bytes())
}

/// Creates the Git directory `own`, next to the [shared objects](share_objects), with the settings
/// that `git` finds and what `common_dir` says for all worktrees.
pub(crate) fn create_dir(own: &Path, git: Git, common_dir: &Path) -> Result<(), Error> {
    for dir in ["refs", "info"].map(|name| own.join(name)) {
        fs::create_dir_all(&dir).map_err(|error| file_error(&dir, &error))?;
    }
    let objects = own.join(OBJECTS);
    symlink(Path::new("..").join(OBJECTS), &objects)
        .map_err(|error| file_error(&objects, &error))?;
    let found = git
        .args(["config", "-z", "--get-regexp", SETTINGS])
        .find()?;
    let config = config(&String::from_utf8_lossy(&found.unwrap_or_default()));
    write(&own.join("config"), config.as_bytes())?;
    write(&own.join("HEAD"), b"ref: refs/heads/none\n")?;
    for name in ["info/exclude", "info/attributes", "shallow"] {
        copy(&common_dir.join(name), &own.join(name))?;
    }
    Ok(())
}

/// What a file has to say for the settings in `found`, as `git config -z` prints them.
fn config(found: &str) -> String {
    let mut config = "[core]\n\trepositoryformatversion = 1\n".to_owned();
    for entry in found.split_terminator('\0') {
        // One without a value is on.
        let (name, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        let Some((section, name)) = name.split_once('.') else {
            continue;
        };
        let value = value.replace('\\', r"\\").replace('"', r#"\""#);
        let value = value.replace('\n', r"\n");
        config.extend(["[", section, "]\n\t", name, " = \"", &value, "\"\n"]);
    }
    config
}

fn write(path: &Path, content: &[u8]) -> Result<(), Error> {
    fs::write(path, content).map_err(|error| file_error(path, &error))
}

/// What says how Git reads and merges files in the directory `own` that [`create_dir`] made.
pub(crate) fn settings_of(own: &Path) -> Result<Vec<u8>, Error> {
    let mut settings = Vec::new();
    for name in ["config", "info/attributes"] {
        settings.extend(read_file(&own.join(name))?.unwrap_or_default());
        settings.push(0);
    }
    Ok(settings)
}

/// Fails if there is something at `path` that is no file or too large to be read. An agent can put a
/// link to a device there, which has no end.
fn ensure_file(path: &Path) -> Result<(), Error> {
    let why = match fs::metadata(path) {
        Ok(found) if !found.is_file() => "it is no file",
        Ok(found) if found.len() > MAX_BYTES => "it is too large",
        // Whoever reads it says what is wrong.
        _ => return Ok(()),
    };
    Err(file_error(path, &io::Error::other(why)))
}

/// The content of the file at `path`, or `None` if there is none.
pub(crate) fn read_file(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    ensure_file(path)?;
    read_if_exists(path)
}

/// Copies the file `from`, if there is one.
fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    match read_file(from)? {
        Some(content) => write(to, &content),
        None => Ok(()),
    }
}

/// `git` in a directory that [`create_dir`] made, which reads no settings from elsewhere.
pub(super) fn alone(git: Git) -> Git {
    git.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env(PROTOCOLS, "")
}

/// Git in the directory `own` that [`create_dir`] made, without a worktree.
pub(crate) fn git_at(own: &Path) -> Git {
    alone(Git::new(Hooks::Off, None, own)).env("GIT_DIR", own)
}

impl TaskGit {
    /// Git on the files of this worktree that works apart, in the new directory `own` next to the
    /// [shared objects](share_objects). `head` is the commit that is checked out.
    pub(crate) fn apart(&self, own: &Path, head: &str) -> Result<Self, Error> {
        create_dir(own, self.git([""; 0]), &self.common_dir)?;
        write(&own.join("HEAD"), format!("{head}\n").as_bytes())?;
        copy(&self.git_dir.join(PATTERNS), &own.join(PATTERNS))?;
        let index = own.join("index");
        ensure_file(&self.git_dir.join("index"))?;
        let has_index = self.copy_own(&index)?;
        self.copy_shared_indexes(own)?;
        let apart = Self {
            worktree: self.worktree.clone(),
            git_dir: own.to_owned(),
            common_dir: own.to_owned(),
            index,
            objects: None,
            filled_in: Vec::new(),
            is_apart: true,
        };
        if !has_index {
            apart.git(["read-tree", head]).run()?;
        }
        Ok(apart)
    }

    /// Copies the files to `own` that have most of the index if it is split. Git writes such a file
    /// before an index that needs it, so this comes after the copy of the index.
    fn copy_shared_indexes(&self, own: &Path) -> Result<(), Error> {
        let dir = &self.git_dir;
        for entry in fs::read_dir(dir).map_err(|error| file_error(dir, &error))? {
            let entry = entry.map_err(|error| file_error(dir, &error))?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with("sharedindex.") {
                copy(&entry.path(), &own.join(name))?;
            }
        }
        Ok(())
    }

    /// Fails if the index says of a file that Git is not to look at it, or that a merge has left it
    /// in conflict. What Git says does not tell then what is in the worktree.
    pub(crate) fn ensure_shows_all(&self) -> Result<(), Error> {
        let is_sparse = self.has_patterns()?;
        for entry in self.git(["ls-files", "-v", "-z"]).entries()? {
            let (tag, path) = entry.split_at_checked(2).unwrap_or_default();
            let why = match tag {
                "H " => continue,
                "S " if is_sparse => continue,
                "M " => "is in conflict",
                _ => "is hidden from Git",
            };
            return Err(Error::other(format!("{path} {why}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
