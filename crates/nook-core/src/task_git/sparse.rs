//! Files that a sparse checkout leaves out of the worktree.
//!
//! An index that is filled from a commit does not say that a file is left out, so Git takes each
//! one that is not there for deleted. The bit `skip-worktree` in the index says it. Git then says
//! nothing about the file.
//!
//! Only a file that is outside the patterns and not there gets the bit here. One that is there all
//! the same is compared like any other, because it would be lost with the worktree. The bits that
//! an index has already do not count, because an agent can set them on any file. The patterns are
//! one of the [settings](crate::refs::GitSettings) that must not change while a task runs.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::{collections::HashSet, ffi::OsStr};

use rustix::io::Errno;

use super::{MAX_LISTED, TaskGit, file_error, read_if_exists, remove};
use crate::Error;

/// The file with the patterns, in the Git directory of each worktree.
pub(crate) const PATTERNS: &str = "info/sparse-checkout";

/// How `git ls-files -t` begins the line of a file in conflict.
const IN_CONFLICT: &[u8] = b"M ";

impl TaskGit {
    /// Gives the bit in `index` to each file that is outside the patterns and not there, and takes
    /// it from every other one. Returns these files, also those in conflict, which cannot get it.
    ///
    /// # Errors
    ///
    /// Fails if git fails, or if nobody can tell whether a file is there.
    pub(super) fn mark_left_out(&self, index: &Path) -> Result<HashSet<Vec<u8>>, Error> {
        if !self.has_patterns()? {
            return Ok(HashSet::new());
        }
        let entries = self.git_in(&self.worktree, index, ["ls-files", "-t", "-z"]);
        let entries = entries.bytes()?;
        // A letter and a space are before each path.
        let entries = entries.split(|&byte| byte == 0);
        let files: Vec<_> = entries.filter_map(|it| it.split_at_checked(2)).collect();
        if files.is_empty() {
            // Git would refuse to look for any.
            return Ok(HashSet::new());
        }
        let marked = files.iter().filter(|(kind, _)| *kind == b"S ");
        let marked: Vec<_> = marked.map(|&(_, path)| path).collect();
        // Git takes each file with the bit for one outside.
        self.set_bits(index, "--no-skip-worktree", &marked)?;
        let inside = self.printed_inside(index)?;
        let inside: HashSet<&[u8]> = inside.split(|&byte| byte == b'\n').collect();
        let (mut left_out, mut to_mark) = (HashSet::new(), Vec::new());
        for (kind, path) in files {
            if inside.contains(&*[b"rm '", path, b"'"].concat()) {
                continue;
            }
            let file = Path::new(OsStr::from_bytes(path));
            // It is on several lines.
            let is_unclear = path.contains(&b'\n');
            if self.is_gone(file)? && !(is_unclear && self.is_in_sparse_checkout(index, file)?) {
                left_out.insert(path.to_vec());
                if kind != IN_CONFLICT {
                    to_mark.push(path);
                }
            }
        }
        self.set_bits(index, "--skip-worktree", &to_mark)?;
        Ok(left_out)
    }

    /// Fills the index with `HEAD`, for a commit after which the index replaces that of the
    /// worktree itself.
    ///
    /// Of a file that is left out, only that index has what somebody staged, for example a merge
    /// that is not committed. A commit of the files in the worktree would not have it, and it
    /// would be gone. So this fails then, unless it is as in one of `known`, which are commits.
    pub(crate) fn read_to_replace(&self, known: &[&str]) -> Result<(), Error> {
        self.git(["read-tree", "--reset", "HEAD"]).run()?;
        // Also a file that somebody staged as deleted.
        let left_out = self.mark_left_out(&self.index)?;
        let copy = self.index.with_extension("own");
        let staged = self.staged_left_out(&copy, left_out, known);
        remove(&copy)?;
        let Some(path) = staged?.into_iter().min() else {
            return Ok(());
        };
        let path = String::from_utf8_lossy(&path).replace(char::is_control, "?");
        Err(Error::other(format!(
            "a change of {path} is staged but not committed, and the file is outside the patterns \
             of the sparse checkout, so the change would be lost; commit it yourself with git \
             commit, or give it up with git reset"
        )))
    }

    /// The files of `left_out`, and of those that the index of the worktree itself has, for which
    /// that index has something that is in none of the commits `known`. Uses `copy` for it.
    fn staged_left_out(
        &self,
        copy: &Path,
        mut left_out: HashSet<Vec<u8>>,
        known: &[&str],
    ) -> Result<HashSet<Vec<u8>>, Error> {
        let Some(more) = self.copy_marked(copy)? else {
            return Ok(HashSet::new());
        };
        left_out.extend(more);
        for commit in known {
            let differs = [
                "diff-index",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
            ];
            let differs = self.git_in(&self.worktree, copy, differs);
            let differs = differs.args(["--ignore-submodules=dirty", commit, "--"]);
            let differs = differs.bytes()?;
            let differs: HashSet<&[u8]> = differs.split(|&byte| byte == 0).collect();
            left_out.retain(|path| differs.contains(&**path));
        }
        Ok(left_out)
    }

    /// Writes the index of the worktree itself to `copy`, with the bits as
    /// [`mark_left_out`](Self::mark_left_out) sets them, and returns what that does. Returns
    /// `None` without a copy if there is no sparse checkout, or no such index.
    pub(super) fn copy_marked(&self, copy: &Path) -> Result<Option<HashSet<Vec<u8>>>, Error> {
        if !self.has_patterns()? {
            return Ok(None);
        }
        let own = self.git_dir.join("index");
        // Before the content, so that it is never too new.
        let modified = fs::metadata(&own).and_then(|found| found.modified());
        let Some(content) = read_if_exists(&own)? else {
            return Ok(None);
        };
        // Left by a crash of the machine. Git would refuse to change the copy.
        remove(&copy.with_extension("own.lock"))?;
        // Git reads a file again if it is as new as the index, so the copy must not look newer.
        modified
            .and_then(|modified| {
                fs::write(copy, content)?;
                File::options()
                    .write(true)
                    .open(copy)?
                    .set_modified(modified)
            })
            .map_err(|error| file_error(copy, &error))?;
        self.mark_left_out(copy).map(Some)
    }

    /// Why Nook has not committed one of `changes`, entries of `git status`, as the end of an error
    /// that lists them. Empty if none of the first ones is a tracked file outside the patterns.
    pub(crate) fn why_not_committed(&self, changes: &[String]) -> String {
        let can_tell = self.has_patterns().unwrap_or_default() && self.read("HEAD").is_ok();
        if !can_tell {
            return String::new();
        }
        let mut paths = changes.iter().take(MAX_LISTED).filter_map(|it| it.get(3..));
        let is_outside = |path: &&str| {
            let is_inside = self.is_in_sparse_checkout(&self.index, Path::new(path));
            is_inside.is_ok_and(|is_inside| !is_inside)
        };
        paths.find(is_outside).map_or_else(String::new, |path| {
            format!(
                "\n{} is outside the patterns of the sparse checkout, so Git leaves it out of a \
                 commit; commit it yourself with git add --sparse, or delete it if you do not need \
                 the change",
                path.replace(char::is_control, "?")
            )
        })
    }

    /// Whether the worktree may have a sparse checkout. A setting can still turn it off, and then
    /// Git takes every file for one inside.
    fn has_patterns(&self) -> Result<bool, Error> {
        let patterns = self.git_dir.join(PATTERNS);
        match fs::metadata(&patterns) {
            Ok(found) if found.is_file() => Ok(true),
            // Git would wait for somebody who writes to a FIFO.
            Ok(_) => Err(Error::other(format!(
                "could not use {}: it is not a file",
                patterns.display()
            ))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(file_error(&patterns, &error)),
        }
    }

    /// What Git prints about the files in `index` that are inside the patterns: `rm '<path>'` on a
    /// line for each. This removes nothing. It goes by the rule by which `git add` stages a file,
    /// and every Git that has the rule has it. `git sparse-checkout check-rules` needs Git 2.41.
    fn printed_inside(&self, index: &Path) -> Result<Vec<u8>, Error> {
        let list = ["rm", "-r", "--cached", "--dry-run", "--force", "--", ":/"];
        // Not in the worktree, where Git refuses this if there are submodules and somebody has
        // changed the `.gitmodules`. The directory with the patterns has none.
        let elsewhere = self.git_dir.join("info");
        // It ends with 1 if everything is outside.
        let inside = self.git_in(&elsewhere, index, list).find()?;
        Ok(inside.unwrap_or_default())
    }

    /// Whether nothing is at `path`, relative to the worktree.
    fn is_gone(&self, path: &Path) -> Result<bool, Error> {
        let path = self.worktree.join(path);
        let Err(error) = fs::symlink_metadata(&path) else {
            return Ok(false);
        };
        match Errno::from_io_error(&error) {
            // The last two are for a name that the file system cannot have.
            Some(Errno::NOENT | Errno::NOTDIR | Errno::NAMETOOLONG | Errno::ILSEQ) => Ok(true),
            _ => Err(file_error(&path, &error)),
        }
    }

    /// Changes the bit of `paths` in `index` as `option` says.
    fn set_bits(&self, index: &Path, option: &str, paths: &[&[u8]]) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        // They can be more than fit into arguments.
        let list = index.with_extension("paths");
        let input = fs::write(&list, paths.join(&0)).and_then(|()| File::open(&list));
        let set = input
            .map_err(|error| file_error(&list, &error))
            .and_then(|input| {
                let set = ["update-index", option, "-z", "--stdin"];
                self.git_in(&self.worktree, index, set).input(input).run()
            });
        remove(&list)?;
        set
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::os::unix::fs::{MetadataExt as _, symlink};
    use std::path::PathBuf;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::super::fixture::Fixture;
    use super::*;
    use crate::bases::Bases;
    use crate::changes::{Changes, Compared};
    use crate::prepared::made::LeftOut;

    /// What puts only `app` and the files at the root in the worktree, with cone mode and without.
    /// With a sparse index, that of the worktree has one entry for all of `other`.
    const MODES: [&[&str]; 3] = [
        &["sparse-checkout", "set", "--cone", "app"],
        &["sparse-checkout", "set", "--cone", "--sparse-index", "app"],
        &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
    ];

    const NONE: [&str; 0] = [];

    /// A worktree of a repository with the files `code`, `app/code`, and `other/file`.
    struct Sparse {
        home: TempHome,
        repo: TestRepo,
        worktree: PathBuf,
    }

    impl Sparse {
        fn new(mode: &[&str]) -> Self {
            Self::with(mode, |_| {})
        }

        /// With what `add` adds to the first commit.
        fn with(mode: &[&str], add: impl FnOnce(&TestRepo)) -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.set_user();
            for path in ["code", "app/code", "other/file"] {
                repo.write(path, "x\n");
            }
            repo.git(&["add", "--all"]);
            add(&repo);
            repo.git(&["commit", "--quiet", "--message", "initial commit"]);
            let worktree = home.path().join("worktree");
            let add = ["worktree", "add", "--quiet", "--no-checkout", "-b", "task"];
            repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
            let sparse = Self {
                home,
                repo,
                worktree,
            };
            sparse.git(mode);
            sparse.git(&["reset", "--quiet", "--hard"]);
            sparse
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.worktree, args)
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.worktree.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn delete(&self, path: &str) {
            fs::remove_file(self.worktree.join(path)).unwrap();
        }

        fn open(&self) -> TaskGit {
            TaskGit::open(&self.worktree, self.home.path().join("index")).unwrap()
        }

        /// What differs from the commit before a check, and before the worktree goes, which has to
        /// be the same.
        fn changes(&self) -> Vec<String> {
            let git = self.open();
            let mut changes = git.uncommitted().unwrap().changes;
            changes.sort();
            let matches = git.ensure_matches(&git.head().unwrap(), &LeftOut::default());
            let error = matches.map_or_else(|error| error.to_string(), |()| String::new());
            assert_eq!(error.is_empty(), changes.is_empty(), "{error}\n{changes:?}");
            for change in &changes {
                assert!(error.contains(&format!("\n{change}")), "{error}");
            }
            let left =
                ["own", "paths"].map(|name| self.home.path().join("index").with_extension(name));
            assert!(!left.iter().any(|left| left.exists()));
            changes
        }

        fn commit(&self) {
            let git = self.open();
            git.read("HEAD").unwrap();
            git.add_changes(&LeftOut::default()).unwrap();
            let commit = ["commit", "--quiet", "--allow-empty", "--message", "all"];
            git.git(commit).run().unwrap();
            git.publish_index().unwrap();
        }
    }

    #[test]
    fn only_a_file_that_is_outside_and_not_there_is_no_change() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            assert!(!sparse.worktree.join("other").exists());
            assert_eq!(sparse.changes(), NONE);
            sparse.write("app/code", "changed\n");
            sparse.commit();
            assert_eq!(sparse.changes(), NONE);
            assert_eq!(sparse.git(&["status", "--porcelain"]), "");

            sparse.delete("app/code");
            assert_eq!(sparse.changes(), [" D app/code"]);
            sparse.write("app/code", "changed\n");

            sparse.write("other/file", "x\n");
            assert_eq!(sparse.changes(), NONE, "it is as in the commit");
            sparse.write("other/file", "mine\n");
            assert_eq!(sparse.changes(), [" M other/file"]);
            sparse.write("other/new", "mine\n");
            assert_eq!(sparse.changes(), [" M other/file", "?? other/new"]);
            // With this, Git does not look whether a file with the bit is there.
            sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
            sparse.git(&["update-index", "--skip-worktree", "other/file"]);
            assert_eq!(sparse.changes(), [" M other/file", "?? other/new"]);
        }
    }

    /// Nook made such an index before it knew about sparse checkouts, and an agent can too.
    #[test]
    fn the_bits_in_the_index_of_the_worktree_do_not_count() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            sparse.git(&["read-tree", "--empty"]);
            sparse.git(&["read-tree", "HEAD"]);
            let status = sparse.git(&["status", "--porcelain"]);
            assert!(status.contains("D other/file"), "{status}");
            assert_eq!(sparse.changes(), NONE);

            sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
            sparse.git(&["update-index", "--skip-worktree", "app/code", "code"]);
            sparse.write("app/code", "changed\n");
            sparse.delete("code");
            let status = sparse.git(&["status", "--porcelain"]);
            assert!(!status.contains("code"), "{status}");
            assert_eq!(sparse.changes(), [" D code", " M app/code"]);
        }
    }

    /// What somebody has staged is nowhere else.
    #[test]
    fn what_is_staged_outside_the_patterns_or_in_conflict_is_a_change() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            sparse.write("other/file", "staged\n");
            sparse.git(&["add", "--sparse", "other/file"]);
            sparse.delete("other/file");
            let uncommitted = || sparse.open().uncommitted().unwrap().changes;
            assert_eq!(uncommitted(), ["M  other/file"]);
            sparse.git(&["reset", "--quiet", "--hard"]);
            assert_eq!(uncommitted(), NONE);

            let blob = sparse.git(&["rev-parse", "HEAD:code"]);
            let mut stages = format!("0 {} 0\tother/file\n", "0".repeat(40));
            for stage in 1..=3 {
                let _ = writeln!(stages, "100644 {blob} {stage}\tother/file");
            }
            index_info(&sparse.worktree, &stages);
            let conflict = uncommitted();
            assert!(
                conflict.contains(&"UU other/file".to_owned()),
                "{conflict:?}"
            );

            // Without an index, everything is staged as deleted.
            let own = sparse.git(&["rev-parse", "--path-format=absolute", "--git-path", "index"]);
            fs::remove_file(own).unwrap();
            assert!(uncommitted().contains(&"D  code".to_owned()));
            sparse.git(&["read-tree", "--empty"]);
            assert!(uncommitted().contains(&"D  code".to_owned()));
        }
    }

    /// A commit of the files in the worktree would not have it.
    #[test]
    fn an_index_with_something_that_nothing_else_has_is_not_replaced() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            let git = sparse.open();
            let replace = || {
                let error = git.read_to_replace(&["HEAD"]).err();
                assert!(!sparse.home.path().join("index.own").exists());
                error.map(|error| error.to_string())
            };
            let refused = |path: &str| {
                let error = replace().unwrap();
                let says = format!("a change of {path} is staged but not committed, ");
                assert!(error.starts_with(&says), "{error}");
                sparse.git(&["reset", "--quiet"]);
                assert_eq!(replace(), None);
            };
            assert_eq!(replace(), None);
            for path in ["other/file", "other/new"] {
                sparse.write(path, "staged\n");
                sparse.git(&["add", "--sparse", path]);
                assert_eq!(replace(), None, "it is there, and compared later");
                sparse.delete(path);
                refused(path);
            }
            sparse.git(&["rm", "--quiet", "--cached", "--sparse", "other/file"]);
            refused("other/file");
            let blob = sparse.git(&["rev-parse", "HEAD:code"]);
            let stages = [1, 3].map(|stage| format!("100644 {blob} {stage}\tother/theirs\n"));
            index_info(&sparse.worktree, &stages.concat());
            refused("other/theirs");

            // What is in the worktree counts inside, as without a sparse checkout.
            sparse.write("app/code", "staged\n");
            sparse.git(&["add", "app/code"]);
            sparse.delete("app/code");
            assert_eq!(replace(), None);
        }
    }

    /// The commit would have both parents, and take the changes of one of them back.
    #[test]
    fn a_merge_that_is_not_committed_is_not_replaced() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            sparse.repo.git(&["switch", "--quiet", "--create", "newer"]);
            sparse.repo.write("other/file", "newer\n").commit("newer");
            sparse.git(&["merge", "--quiet", "--no-ff", "--no-commit", "newer"]);
            assert!(!sparse.worktree.join("other").exists());

            let error = sparse.open().read_to_replace(&["HEAD"]).unwrap_err();

            assert!(error.to_string().contains("other/file"), "{error}");
            sparse.git(&["commit", "--quiet", "--message", "merged"]);
            sparse.open().read_to_replace(&["HEAD"]).unwrap();
            assert_eq!(sparse.changes(), NONE);
        }
    }

    #[test]
    fn patterns_that_cannot_be_read_are_an_error() {
        let sparse = Sparse::new(MODES[0]);
        let patterns = sparse.git(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            PATTERNS,
        ]);
        let patterns = Path::new(&patterns);
        let error = || sparse.open().uncommitted().unwrap_err().to_string();
        fs::remove_file(patterns).unwrap();
        fs::create_dir(patterns).unwrap();
        assert!(error().ends_with("sparse-checkout: it is not a file"));
        fs::remove_dir(patterns).unwrap();
        let made = crate::spawn::output(Command::new("mkfifo").arg(patterns)).unwrap();
        assert!(made.status.success());
        assert!(error().ends_with("sparse-checkout: it is not a file"));

        let info = patterns.parent().unwrap();
        fs::remove_dir_all(info).unwrap();
        fs::write(info, "").unwrap();
        assert!(error().starts_with("could not use "), "{}", error());
    }

    #[test]
    fn what_a_crash_left_beside_the_index_does_not_matter() {
        let sparse = Sparse::new(MODES[0]);
        // Something has to be changed in the copy.
        sparse.git(&["read-tree", "--empty"]);
        sparse.git(&["read-tree", "HEAD"]);
        for name in ["own", "own.lock", "paths"] {
            let left = sparse.home.path().join("index").with_extension(name);
            fs::write(left, "from before the crash").unwrap();
        }
        assert_eq!(sparse.changes(), NONE);
    }

    /// Changes the index of the worktree `dir` as `lines` say.
    fn index_info(dir: &Path, lines: &str) {
        let input = dir.with_extension("input");
        fs::write(&input, lines).unwrap();
        let input = File::open(input).unwrap();
        let change = crate::git::git(dir, ["update-index", "--index-info"]);
        change.input(input).run().unwrap();
    }

    #[test]
    fn patterns_that_change_or_are_turned_off_count_as_they_are_now() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            // The same index is filled again, as during a conversation.
            let git = sparse.open();
            let differing = || {
                git.read("HEAD").unwrap();
                git.paths_that_differ("HEAD").unwrap().tracked
            };
            assert_eq!(differing(), NONE);
            sparse.write("other/file", "mine\n");
            sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
            assert_eq!(differing(), ["other/file"]);
            sparse.delete("other/file");
            assert_eq!(differing(), NONE);

            sparse.git(&["config", "--worktree", "core.sparseCheckout", "false"]);
            assert_eq!(differing(), ["other/file"]);
            assert_eq!(sparse.changes(), [" D other/file"]);
            sparse.git(&["config", "--worktree", "core.sparseCheckout", "true"]);
            let patterns = sparse.git(&[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                PATTERNS,
            ]);
            fs::write(&patterns, "/*\n").unwrap();
            assert_eq!(sparse.changes(), [" D other/file"]);
            // With no file inside, Git prints none, and says so with its status.
            fs::write(&patterns, "/none\n").unwrap();
            for path in ["code", "app/code"] {
                sparse.delete(path);
            }
            assert_eq!(sparse.changes(), NONE);
        }
    }

    /// Git prints the path of a file as it is, and a name can be one that no file can have here.
    #[test]
    fn a_file_with_an_unusual_name_outside_the_patterns_is_no_change() {
        let long = "x".repeat(300);
        let names = [
            &b"other/a\nrm 'b"[..],
            b"other/it's",
            b"other/ \xff",
            &[b"other/", long.as_bytes()].concat(),
        ];
        for mode in MODES {
            let sparse = Sparse::with(mode, |repo| {
                repo.write("app/line\nbreak", "x\n");
                repo.git(&["add", "--all"]);
                let blob = repo.git(&["rev-parse", ":code"]);
                let entries = names.map(|name| format!("100644 {blob}\t{}\n", quoted(name)));
                index_info(repo.path(), &entries.concat());
            });
            assert_eq!(sparse.changes(), NONE);

            sparse.delete("app/line\nbreak");
            let changes = sparse.open().uncommitted().unwrap().changes;
            assert_eq!(changes, [" D app/line\nbreak"]);
        }
    }

    /// `name` as Git reads it in quotes, with each byte as a number.
    fn quoted(name: &[u8]) -> String {
        let bytes: Vec<_> = name.iter().map(|byte| format!("\\{byte:03o}")).collect();
        format!("\"{}\"", bytes.concat())
    }

    #[test]
    fn what_is_in_the_place_of_a_directory_outside_the_patterns_is_a_change() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            let other = sparse.worktree.join("other");
            sparse.write("other", "a file\n");
            assert_eq!(sparse.changes(), ["?? other"]);
            sparse.delete("other");

            // Behind it, there is a file with this name.
            symlink("app", &other).unwrap();
            assert_eq!(sparse.changes(), ["?? other"]);
            sparse.delete("other");

            // Nobody can tell what is behind it.
            symlink("other", &other).unwrap();
            let error = sparse.open().uncommitted().unwrap_err().to_string();
            assert!(error.starts_with("could not use "), "{error}");
            assert!(error.contains("other/file"), "{error}");
        }
    }

    /// Git reads only a file that is as new as the index, which the copy of the index must not hide.
    #[test]
    fn a_change_within_the_second_of_the_index_is_seen() {
        let sparse = Sparse::new(MODES[0]);
        let file = sparse.worktree.join("code");
        let index = sparse.git(&["rev-parse", "--path-format=absolute", "--git-path", "index"]);
        // Until all three are in the same second.
        let second = loop {
            sparse.write("code", "x\n");
            let before = fs::metadata(&file).unwrap().ctime();
            sparse.git(&["update-index", "--refresh"]);
            sparse.write("code", "y\n");
            let index = fs::metadata(&index).unwrap().mtime();
            let after = fs::metadata(&file).unwrap().ctime();
            if (before, index) == (after, before) {
                break before;
            }
        };
        let probe = sparse.home.path().join("probe");
        while {
            fs::write(&probe, "").unwrap();
            fs::metadata(&probe).unwrap().mtime() <= second
        } {
            sleep(Duration::from_millis(10));
        }

        assert_eq!(sparse.open().uncommitted().unwrap().changes, [" M code"]);
    }

    #[test]
    fn a_conversation_sees_only_what_changed_in_a_sparse_checkout() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            let home = sparse.home.path();
            sparse.write("app/left", "from before\n");
            let git = sparse.open();
            let base = git.head().unwrap();
            let (bases, left_out) = (Bases::default(), LeftOut::default());
            let mut changes =
                Changes::open(git, base, bases, left_out, home.join("objects")).unwrap();

            assert_eq!(changes.compare("task").unwrap(), Compared::Untouched);
            assert_eq!(changes.since(None).unwrap().1.unwrap().total, 0);

            sparse.write("other/file", "mine\n");
            assert_eq!(changes.compare("task").unwrap(), Compared::Changed);
            sparse.delete("other/file");
            assert_eq!(changes.compare("task").unwrap(), Compared::Untouched);
            sparse.delete("app/left");
            assert_eq!(changes.compare("task").unwrap(), Compared::Changed);
        }
    }

    /// As for a gate before the agent ends, whose git gets its input in another way.
    #[test]
    fn a_sparse_checkout_is_compared_also_in_a_process_group() {
        let sparse = Sparse::new(MODES[0]);
        let git = sparse.open();
        let group = rustix::process::getpgrp().as_raw_nonzero().get();
        crate::git::in_group(group.cast_unsigned(), sparse.home.path(), || {
            git.read("HEAD").unwrap();
            assert_eq!(git.paths_that_differ("HEAD").unwrap().tracked, NONE);
        });
    }

    /// As when the task gets newer changes of the tasks that it is built on.
    #[test]
    fn the_branch_of_a_sparse_checkout_moves_on() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            sparse.repo.git(&["switch", "--quiet", "--create", "newer"]);
            for path in ["app/code", "other/file", "other/new"] {
                sparse.repo.write(path, "newer\n");
            }
            let newer = sparse.repo.commit("newer");

            // The merge would overwrite this.
            sparse.write("other/file", "mine\n");
            sparse.open().move_to(&newer).unwrap_err();
            let file = sparse.worktree.join("other/file");
            assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
            sparse.git(&["add", "--sparse", "other/file"]);
            sparse.delete("other/file");
            let is_refused = || {
                let error = sparse.open().move_to(&newer).unwrap_err().to_string();
                error.starts_with("a change of other/file is staged")
            };
            assert!(is_refused());
            sparse.git(&["reset", "--quiet"]);

            let own = sparse.git(&["rev-parse", "--path-format=absolute", "--git-path", "index"]);
            let before = fs::read(&own).unwrap();
            sparse.open().move_to(&newer).unwrap();

            let is_moved = || {
                assert_eq!(sparse.git(&["rev-parse", "HEAD"]), newer);
                let code = fs::read_to_string(sparse.worktree.join("app/code")).unwrap();
                assert_eq!(code, "newer\n");
                assert!(!file.exists());
                assert_eq!(sparse.changes(), NONE);
            };
            is_moved();

            // The daemon was killed before the worktree got the index, and does it again.
            fs::write(&own, before).unwrap();
            assert_ne!(sparse.open().uncommitted().unwrap().changes, NONE);
            sparse.open().move_to(&newer).unwrap();
            is_moved();
            // Somebody staged this in the meantime.
            sparse.write("other/file", "mine\n");
            sparse.git(&["add", "--sparse", "other/file"]);
            sparse.delete("other/file");
            assert!(is_refused());
            sparse.git(&["reset", "--quiet"]);
            sparse.git(&["update-ref", "-d", "ORIG_HEAD"]);
            sparse.open().move_to(&newer).unwrap();
            is_moved();
        }
    }

    /// Git wants a changed `.gitmodules` to be staged before a submodule goes.
    #[test]
    fn a_sparse_checkout_with_submodules_is_compared_and_committed() {
        let fixture = Fixture::new();
        let repo = &fixture.repo;
        repo.write("app/code", "x\n").write("other/file", "x\n");
        repo.commit("more code");
        repo.git(&[
            "sparse-checkout",
            "set",
            "--cone",
            "--skip-checks",
            "app",
            "sub",
        ]);
        assert!(!repo.path().join("other").exists());
        assert_eq!(fixture.changes(), NONE);
        let matches = || {
            let mut git = fixture.git();
            git.remember_submodules().unwrap();
            let matches = git.ensure_matches(&repo.head(), &LeftOut::default());
            matches.map_err(|error| error.to_string())
        };
        assert_eq!(matches(), Ok(()));

        let modules = fs::read_to_string(repo.path().join(".gitmodules")).unwrap();
        repo.write(".gitmodules", modules + "# changed\n");
        assert_eq!(fixture.changes(), [" M .gitmodules"]);
        fixture.commit();
        assert_eq!(fixture.changes(), NONE);
        assert_eq!(matches(), Ok(()));

        repo.git(&["sparse-checkout", "set", "--no-cone", "/*", "!/sub"]);
        // Git leaves one that is filled in.
        assert!(repo.path().join("sub/file").exists());
        repo.write("sub/file", "y\n");
        assert_eq!(fixture.changes(), [" M sub/file"]);
        fs::remove_dir_all(repo.path().join("sub")).unwrap();
        assert_eq!(fixture.changes(), NONE);
        // With cone mode, everything at the root is inside, also a submodule.
        repo.git(&["sparse-checkout", "set", "--cone", "app"]);
        let _ = fs::remove_dir(repo.path().join("sub"));
        assert_eq!(fixture.changes(), [" D sub"]);
        repo.git(&["sparse-checkout", "disable"]);
        assert_eq!(fixture.changes(), [" D sub"]);
    }

    #[test]
    fn only_a_tracked_file_outside_the_patterns_is_explained() {
        for mode in MODES {
            let sparse = Sparse::new(mode);
            let git = sparse.open();
            let why = |changes: &[&str]| {
                let changes: Vec<_> = changes.iter().map(|&it| it.to_owned()).collect();
                git.why_not_committed(&changes)
            };
            assert_eq!(why(&[" M code", "?? app/new", "?? other/new"]), "");
            let explained = why(&[" M code", " M other/file"]);
            let says = "\nother/file is outside the patterns of the sparse checkout";
            assert!(explained.starts_with(says), "{explained}");
            // Each needs a git of its own, so only those that an error names are looked at.
            let mut many = [" M code"; MAX_LISTED];
            many[MAX_LISTED - 1] = " M other/file";
            assert_eq!(why(&many), explained);
            assert_eq!(why(&[&[" M code"][..], &many].concat()), "");
            let patterns = sparse.git(&[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                PATTERNS,
            ]);
            fs::remove_file(patterns).unwrap();
            assert_eq!(why(&[" M other/file"]), "");
        }
    }
}
