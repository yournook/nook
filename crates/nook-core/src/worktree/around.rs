//! Finding the worktree that a folder is in, also if Git cannot use that worktree.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::canonical;
use crate::Error;
use crate::git::git;
use crate::project::{Found, look_for_repository};

/// The root of the worktree around `folder`, if it is one of the repository that `dir` is in.
///
/// A worktree is one of the repository if its `.git` leads there. Git is not asked about
/// `folder`, because it fails in the same way in a folder that has nothing to do with the
/// repository. So it does not matter who owns the worktree, or whether it was moved.
/// `None` also if `dir` is in no repository.
///
/// # Errors
///
/// Fails if Git fails in `dir`, if a `.git` there is a link to something that is gone, and if the
/// repository lists a worktree around `folder` whose `.git` leads to no repository. It can be
/// broken, or another folder can be in its place.
pub fn worktree_around(dir: &Path, folder: &Path) -> Result<Option<PathBuf>, Error> {
    let repository = match look_for_repository(dir)? {
        Found::Repository(git_dir) => git_dir,
        Found::Bare(git_dir) => canonical(&git_dir),
        Found::Nothing => return without_repository(dir),
    };
    // Before 2.46, Git in a linked worktree does not say that the repository is bare if that is
    // in its `config.worktree`, as after `git sparse-checkout set`. So it is named here.
    let list = git(dir, [OsStr::new("--git-dir"), repository.as_os_str()]);
    let list = list.args(["worktree", "list", "--porcelain", "-z"]);
    let list = list.bytes()?;
    let fields = || list.split(|&byte| byte == 0);
    // Git lists the repository itself first, which is no worktree if it is bare.
    let is_bare = fields().any(|field| field == b"bare");
    let listed = fields().filter_map(|field| field.strip_prefix(b"worktree "));
    let listed = listed.map(|path| canonical(Path::new(OsStr::from_bytes(path))));
    let listed: Vec<_> = listed.skip(usize::from(is_bare)).collect();
    let linked = repository.join("worktrees");
    for root in canonical(folder).ancestors() {
        let git_dir = git_dir_of(root);
        let git_dir = git_dir.as_deref();
        let is_main = !is_bare && git_dir == Some(&*repository);
        if is_main || git_dir.and_then(Path::parent) == Some(&*linked) {
            return Ok(Some(root.to_owned()));
        }
        // Another repository can be where a worktree was.
        let is_another = git_dir.is_some_and(|git_dir| git_dir.join("HEAD").exists());
        if !is_another && listed.iter().any(|listed| listed == root) {
            return Err(Error::other(format!(
                "Git lists {} as a worktree, but the `.git` there leads to no repository; run \
                 `git worktree repair` if it is one, or `git worktree prune` if it is not anymore",
                root.display()
            )));
        }
    }
    Ok(None)
}

/// The answer for a `dir` in which Git finds no repository. It passes over a link that leads
/// nowhere, for example while its disk is away.
fn without_repository(dir: &Path) -> Result<Option<PathBuf>, Error> {
    let mut links = dir.ancestors().map(|dir| dir.join(".git"));
    match links.find(|link| link.is_symlink() && !link.exists()) {
        Some(link) => Err(Error::other(format!(
            "{} is a link to something that is not there",
            link.display()
        ))),
        None => Ok(None),
    }
}

/// Where the `.git` in `root` leads, also if nothing is there.
fn git_dir_of(root: &Path) -> Option<PathBuf> {
    let link = root.join(".git");
    if link.is_dir() {
        return Some(canonical(&link));
    }
    let text = fs::read(link).ok()?;
    let path = text.strip_prefix(b"gitdir: ")?.trim_ascii_end();
    Some(canonical(&root.join(OsStr::from_bytes(path))))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    struct Fixture {
        home: TempHome,
        repo: TestRepo,
    }

    impl Fixture {
        /// The repository `repo` with the worktree `tree` beside it.
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write("file", "x").commit("a commit");
            let fixture = Self { home, repo };
            fixture.add("tree");
            fixture
        }

        fn at(&self, path: &str) -> PathBuf {
            self.home.path().canonicalize().unwrap().join(path)
        }

        fn add(&self, path: &str) {
            let path = self.at(path);
            let add = ["worktree", "add", "-q", "--detach", path.to_str().unwrap()];
            self.repo.git(&add);
        }

        /// The root around `folder`, which is made if it is not there.
        fn around(&self, folder: &str) -> Result<Option<PathBuf>, Error> {
            fs::create_dir_all(self.at(folder)).unwrap();
            worktree_around(self.repo.path(), &self.at(folder))
        }

        #[track_caller]
        fn assert_root(&self, folder: &str, root: Option<&str>) {
            let found = self.around(folder).unwrap();
            assert_eq!(found, root.map(|root| self.at(root)), "{folder}");
        }

        #[track_caller]
        fn assert_unclear(&self, folder: &str, root: &str) {
            let error = self.around(folder).unwrap_err().to_string();
            let says = format!("Git lists {} as a worktree", self.at(root).display());
            assert!(error.starts_with(&says), "{error}");
        }
    }

    #[test]
    fn the_nearest_worktree_of_the_repository_counts_however_the_folder_is_written() {
        let fixture = Fixture::new();
        fixture.add("repo/trees/inner");
        for (folder, root) in [
            ("repo", Some("repo")),
            ("repo/sub/deep", Some("repo")),
            ("repo/trees", Some("repo")),
            ("repo/trees/inner/sub", Some("repo/trees/inner")),
            ("tree/sub", Some("tree")),
            ("tree-2", None),
            ("", None),
        ] {
            fixture.assert_root(folder, root);
        }
        symlink(fixture.at("tree"), fixture.at("link")).unwrap();
        fixture.assert_root("link/sub", Some("tree"));
        fixture.assert_root("link/../repo/sub", Some("repo"));
        // It is the same from every worktree.
        let found = worktree_around(&fixture.at("tree"), &fixture.at("repo/sub")).unwrap();
        assert_eq!(found, Some(fixture.at("repo")));
    }

    #[test]
    fn a_worktree_that_was_moved_or_forgotten_is_still_one() {
        let fixture = Fixture::new();
        fs::rename(fixture.at("tree"), fixture.at("moved")).unwrap();
        fixture.assert_root("moved/sub", Some("moved"));
        // Git forgets one while its disk is away. The last one takes the directory `worktrees`
        // with it.
        fs::rename(fixture.at("moved"), fixture.at("away")).unwrap();
        fixture.repo.git(&["worktree", "prune"]);
        assert!(!fixture.at("repo/.git/worktrees").exists());
        fixture.assert_root("away/sub", Some("away"));
    }

    #[test]
    fn a_listed_worktree_whose_link_broke_is_an_error_until_git_repairs_it() {
        let fixture = Fixture::new();
        fixture.add("repo/trees/inner");
        for root in ["tree", "repo/trees/inner"] {
            let link = fixture.at(root).join(".git");
            for text in [
                Some("gitdir: /nowhere/.git/worktrees/tree\n"),
                Some(""),
                None,
            ] {
                fs::remove_file(&link).unwrap();
                if let Some(text) = text {
                    fs::write(&link, text).unwrap();
                }
                fixture.assert_unclear(&format!("{root}/sub"), root);
                fixture.repo.git(&["worktree", "repair"]);
                fixture.assert_root(&format!("{root}/sub"), Some(root));
            }
        }
        // The others are found meanwhile. Without the link, it can also be a folder of its own.
        fs::remove_file(fixture.at("tree/.git")).unwrap();
        fixture.assert_root("repo/sub", Some("repo"));
        fixture.assert_unclear("tree", "tree");
        fixture.repo.git(&["worktree", "prune"]);
        fixture.assert_root("tree", None);
    }

    #[test]
    fn a_folder_of_another_repository_or_of_none_is_passed_over() {
        let fixture = Fixture::new();
        for outer in ["", "repo/"] {
            let root = (!outer.is_empty()).then_some("repo");
            let folder = |name: &str| format!("{outer}{name}");
            for (name, text) in [("lost", "gitdir: /nowhere\n"), ("no-link", "nothing")] {
                fs::create_dir(fixture.at(&folder(name))).unwrap();
                fs::write(fixture.at(&folder(name)).join(".git"), text).unwrap();
                fixture.assert_root(&folder(name), root);
            }
            fs::create_dir_all(fixture.at(&folder("empty")).join(".git")).unwrap();
            fixture.assert_root(&folder("empty"), root);
            for (name, bare) in [("other", &[][..]), ("bare/.git", &["--bare"])] {
                let path = fixture.at(&folder(name));
                let init = [&["init", "-q"], bare, &[path.to_str().unwrap()]].concat();
                fixture.repo.git(&init);
            }
            fixture.assert_root(&folder("other/sub"), root);
            fixture.assert_root(&folder("bare/sub"), root);
        }
        // Git still lists the worktree that was in the place of this one.
        fs::remove_dir_all(fixture.at("tree")).unwrap();
        let tree = fixture.at("tree");
        fixture.repo.git(&["init", "-q", tree.to_str().unwrap()]);
        fixture.assert_root("tree/sub", None);
    }

    /// For example a bare `~/.git` for dotfiles, and a folder in the home directory.
    #[test]
    fn nothing_is_a_worktree_if_git_finds_no_repository_around_the_directory() {
        let fixture = Fixture::new();
        let plans = fixture.at("plans/sub");
        fs::create_dir_all(&plans).unwrap();
        let link = fixture.at("plans/.git");
        let around = || worktree_around(&plans, &plans);
        assert_eq!(around().unwrap(), None);
        fs::create_dir(&link).unwrap();
        assert_eq!(around().unwrap(), None);
        fixture
            .repo
            .git(&["init", "-q", "--bare", link.to_str().unwrap()]);
        assert_eq!(around().unwrap(), None);
        fs::remove_dir_all(&link).unwrap();

        symlink("/nowhere", &link).unwrap();
        let error = around().unwrap_err().to_string();
        assert!(error.ends_with("plans/.git is a link to something that is not there"));
        fs::remove_file(&link).unwrap();
        symlink(fixture.at("repo/.git"), &link).unwrap();
        assert_eq!(around().unwrap(), Some(fixture.at("plans")));
        fs::remove_file(&link).unwrap();
        fs::write(&link, "gitdir: /nowhere\n").unwrap();
        around().unwrap_err();
    }

    #[test]
    fn a_submodule_is_a_repository_of_its_own() {
        let fixture = Fixture::new();
        let source = fixture.at("tree");
        fixture.repo.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            source.to_str().unwrap(),
            "module",
        ]);
        fixture.assert_root("repo/module/sub", Some("repo"));
        let module = fixture.at("repo/module");
        let found = worktree_around(&module, &module.join("sub")).unwrap();
        assert_eq!(found, Some(module.clone()));
        let found = worktree_around(&module, fixture.repo.path()).unwrap();
        assert_eq!(found, None);
    }

    #[test]
    fn only_the_worktrees_of_a_bare_repository_are_some() {
        let fixture = Fixture::new();
        for (folder, bare) in [
            ("app.git", "app.git"),
            ("app", "app/.bare"),
            ("in", "in/.git"),
        ] {
            let bare = fixture.at(bare);
            let (from, to) = (fixture.repo.path(), bare.to_str().unwrap());
            let clone = ["clone", "-q", "--bare", from.to_str().unwrap(), to];
            fixture.repo.git(&clone);
            let main = fixture.at(folder).join("main");
            let add = ["-C", to, "worktree", "add", "-q", "--detach"];
            fixture
                .repo
                .git(&[&add[..], &[main.to_str().unwrap()]].concat());
            if folder == "app" {
                fs::write(fixture.at("app/.git"), "gitdir: ./.bare\n").unwrap();
            }
            let check = || {
                for (around, root) in [(main.join("sub"), Some(&main)), (fixture.at(folder), None)]
                {
                    fs::create_dir_all(&around).unwrap();
                    // It is the same from the directory of the bare one.
                    for dir in [&main, &fixture.at(folder)] {
                        let found = worktree_around(dir, &around).unwrap();
                        assert_eq!(found.as_ref(), root, "{}", around.display());
                    }
                }
            };
            check();
            // Only `config.worktree` of the bare one says then that it is bare.
            let sparse = ["-C", main.to_str().unwrap(), "sparse-checkout", "set", "a"];
            fixture.repo.git(&sparse);
            check();
        }
    }
}
