//! Going on with an update that stopped halfway, because a filter failed, the disk was full, or
//! somebody killed Git.
//!
//! Git deletes files first, then writes the new ones, then the index, and moves the branch last. So
//! if it stops early, the next update takes the files that are new already for changes of the
//! person. No file has to change for that: with an entry in the index that says the same as the
//! file, Git lets it be.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::Path;

use super::Update;
use crate::Error;
use crate::repository::git::{Git, Hooks, git};
use crate::system::files::file_error;

/// The mode of a file that is not there.
const MISSING: &[u8] = b"000000";

impl Update<'_> {
    /// The tree of `from` with each file that is already as in `to`. `None` if there is none, or if
    /// the person has staged something else for a file of the update.
    pub(super) fn halfway(
        self,
        place: &Path,
        from: &str,
        to: &str,
    ) -> Result<Option<String>, Error> {
        let index = git(
            place,
            ["rev-parse", "--path-format=absolute", "--git-path", "index"],
        );
        let index = index.path()?;
        let copy = self.dir.join("index");
        fs::copy(&index, &copy).map_err(|error| file_error(&index, &error))?;
        // With a copy of it, Git reads only files that changed. The `.gitattributes` are those that
        // Git has used, also if it has not written them yet.
        let on_copy = |args: &[&str]| {
            let git = Git::new(Hooks::Off, Some(self.environment), place).attributes_from(to);
            git.env("GIT_INDEX_FILE", &copy).args(args)
        };
        if !on_copy(&["read-tree", "-i", "-m", from, to])
            .output()?
            .status
            .success()
        {
            return Ok(None);
        }
        // This runs the filters of the person.
        self.run(on_copy(&["update-index", "-q", "--refresh"]).without_prompt())?;
        let others = on_copy(&["diff-files", "--name-only", "-z"]).bytes()?;
        let others: HashSet<_> = others.split(|byte| *byte == 0).collect();

        let changes = git(place, ["diff-tree", "-r", "-z", "--no-renames", from, to]).bytes()?;
        let mut fields = changes.split(|byte| *byte == 0);
        let (mut entries, mut is_halfway) = (Vec::new(), false);
        while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
            let change: Vec<_> = change.split(|byte| *byte == b' ').collect();
            let &[_, mode, _, blob, _] = &change[..] else {
                return Err(Error::git("diff-tree", "unexpected output"));
            };
            if !others.contains(path) {
                is_halfway |= mode != MISSING;
                entries.extend([mode, b" ", blob, b" 0\t", path, b"\0"].concat());
            }
        }
        if !is_halfway {
            return Ok(None);
        }
        let list = self.dir.join("entries");
        let list = fs::write(&list, entries).and_then(|()| File::open(&list));
        let list = list.map_err(|error: io::Error| file_error(self.dir, &error))?;
        on_copy(&["read-tree", from]).run()?;
        let put = on_copy(&["update-index", "-z", "--index-info"]);
        put.input(list).run()?;
        on_copy(&["write-tree", "--missing-ok"]).line()
    }
}

/// Changes the entries of the index that differ between the two trees, and no file. Changes nothing
/// and returns false if one of them is not as in `from`.
pub(super) fn stage(place: &Path, from: &str, to: &str) -> Result<bool, Error> {
    let staged = git(place, ["read-tree", "-i", "-m", from, to]).output()?;
    Ok(staged.status.success())
}
