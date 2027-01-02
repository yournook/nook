//! Which files a worktree has now, as far as they are work of the task.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{Compared, GITLINK, TaskGit, gitlinks, known_path};
use crate::Error;
use crate::repository::prepared::made::{LeftOut, is_below};

#[derive(Debug)]
pub(crate) struct FilesNow {
    /// The tracked files, also those that are not there, and the untracked ones that Git does not
    /// ignore. Of a submodule, only those that are not as in its commit.
    pub(crate) files: BTreeSet<PathBuf>,
    /// The submodules that are filled in.
    pub(crate) submodules: BTreeSet<PathBuf>,
}

impl TaskGit {
    /// Without what is `left_out` and what macOS writes by itself.
    pub(crate) fn files_now(&self, left_out: &LeftOut) -> Result<FilesNow, Error> {
        self.read("HEAD")?;
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        let mut files = BTreeSet::new();
        for entry in entries.split_terminator('\0') {
            if let Some((fields, path)) = entry.split_once('\t')
                && !fields.starts_with(GITLINK)
            {
                files.insert(known_path(path)?.to_owned());
            }
        }
        let others = ["ls-files", "--others", "--exclude-standard", "-z"];
        let left_out = left_out.paths_in(&self.worktree);
        for path in self.git(others).entries()? {
            let path = known_path(&path)?;
            if is_below(&left_out, path) || is_from_system(path) {
                continue;
            }
            if self.worktree.join(path).is_dir() {
                // A repository of its own.
                files.extend(self.files_without_repository(path)?);
            } else {
                files.insert(path.to_owned());
            }
        }
        let mut changes = Vec::new();
        for (path, commit) in gitlinks(&entries) {
            self.compare_submodule(known_path(path)?, commit, Compared::All, &mut changes)?;
        }
        for change in &changes {
            // Two letters and a space are before the path.
            let (kind, path) = change.split_at(3);
            let path = Path::new(path);
            if kind != "?? " || !is_from_system(path) {
                files.insert(path.to_owned());
            }
        }
        let has_submodules = gitlinks(&entries).next().is_some();
        let submodules = has_submodules.then(|| self.submodules()).transpose()?;
        Ok(FilesNow {
            files,
            submodules: submodules.into_iter().flatten().collect(),
        })
    }
}

/// The Finder writes `.DS_Store`, and macOS writes `._name` beside a file on a disk that cannot keep
/// its attributes.
fn is_from_system(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name == ".DS_Store" || name.starts_with("._"))
}
