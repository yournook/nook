use std::os::unix::fs::symlink;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::lock::ProjectLock;

/// Of a repository that is no project.
fn worktree_around(dir: &Path, folder: &Path) -> Result<Option<PathBuf>, Error> {
    super::worktree_around(&NookDir::new("/nowhere"), dir, folder)
}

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
    // Nobody can tell whether this is another repository.
    fs::create_dir_all(tree.join(".git")).unwrap();
    symlink("HEAD", tree.join(".git/HEAD")).unwrap();
    let error = fixture.around("tree/sub").unwrap_err().to_string();
    assert!(error.starts_with("could not find out whether "), "{error}");
    fs::remove_dir_all(&tree).unwrap();
    fixture.repo.git(&["init", "-q", tree.to_str().unwrap()]);
    fixture.assert_root("tree/sub", None);
}

/// The time that passes is that of the pauses, so nothing here depends on how fast Git is.
#[test]
fn a_worktree_that_is_half_made_is_waited_for_and_a_broken_one_is_an_error() {
    let fixture = Fixture::new();
    fixture.add("other");
    let nook = NookDir::new(fixture.home.nook_dir());
    let entry = fixture.at("repo/.git/worktrees/other");
    // Git has just created this file, and writes into it next.
    let half_made = entry.join("commondir");
    let whole = fs::read(&half_made).unwrap();
    let folder = fixture.at("tree");
    let find = |pause: &mut dyn FnMut()| find(&nook, fixture.repo.path(), &folder, pause);
    let git_failed = |error: Error| {
        let error = error.to_string();
        assert!(error.contains("worktree list --porcelain -z"), "{error}");
        assert!(error.contains("/worktrees/other/commondir"), "{error}");
    };

    // The repository is no project, as also if that is on another machine.
    fs::write(&half_made, "").unwrap();
    git_failed(find(&mut || ()).unwrap_err());
    let found = find(&mut || fs::write(&half_made, &whole).unwrap());
    assert_eq!(found.unwrap().as_ref(), Some(&folder));
    assert!(!nook.root().exists());

    fixture.home.register_project("app", fixture.repo.path());
    let lock = nook.project_lock(&"app".parse().unwrap());
    // Whoever makes it does not have the lock, for example a person.
    fs::write(&half_made, "").unwrap();
    let found = find(&mut || fs::write(&half_made, &whole).unwrap());
    assert_eq!(found.unwrap().as_ref(), Some(&folder));
    fs::write(&half_made, "").unwrap();
    git_failed(find(&mut || ()).unwrap_err());
    let held = ProjectLock::acquire(&lock).unwrap();
    let error = find(&mut || ()).unwrap_err();
    assert!(matches!(error, Error::WorktreesChange { .. }), "{error}");
    // A lock that is held for long does not matter once the entry is whole, or gone.
    let found = find(&mut || fs::write(&half_made, &whole).unwrap());
    assert_eq!(found.unwrap().as_ref(), Some(&folder));
    fs::write(&half_made, "").unwrap();
    let found = find(&mut || fs::remove_dir_all(&entry).unwrap());
    assert_eq!(found.unwrap().as_ref(), Some(&folder));
    drop(held);
}

/// If it were taken for one outside of the repository, or of the main worktree, its tasks would be
/// created a second time.
#[test]
fn a_folder_whose_worktree_is_removed_meanwhile_is_still_known_or_an_error() {
    for (place, had_git, stays) in [
        ("tree", true, true),
        ("tree", true, false),
        ("tree", false, false),
        ("repo/inner", true, true),
        ("repo/inner", false, false),
    ] {
        let fixture = Fixture::new();
        fixture.add("repo/inner");
        let tree = fixture.at(place);
        let entries = fixture.at("repo/.git/worktrees");
        let entry = entries.join(tree.file_name().unwrap());
        fs::write(entry.join("commondir"), "").unwrap();
        if !had_git {
            fs::remove_file(tree.join(".git")).unwrap();
        }
        let remove = || {
            if !entry.exists() {
                return;
            }
            if stays {
                fs::remove_file(tree.join(".git")).unwrap();
            } else {
                fs::remove_dir_all(&tree).unwrap();
            }
            fs::remove_dir_all(&entry).unwrap();
        };
        let nook = NookDir::new("/nowhere");
        let found = find(&nook, fixture.repo.path(), &tree, remove);
        if stays {
            assert_eq!(found.unwrap(), Some(tree));
        } else {
            let error = found.unwrap_err();
            assert!(matches!(error, Error::WorktreesChange { .. }), "{error}");
            let says = format!(": {} is gone", tree.display());
            let error = crate::error::describe(&error);
            assert!(error.ends_with(&says), "{error}");
        }
    }
}

#[test]
fn a_folder_whose_worktree_is_put_back_meanwhile_is_known() {
    let fixture = Fixture::new();
    let half_made = fixture.at("repo/.git/worktrees/tree/commondir");
    let whole = fs::read(&half_made).unwrap();
    fs::write(&half_made, "").unwrap();
    let [tree, away] = ["tree", "away"].map(|name| fixture.at(name));
    fs::rename(&tree, &away).unwrap();
    let put_back = || {
        fs::rename(&away, &tree).unwrap();
        fs::write(&half_made, &whole).unwrap();
    };
    let nook = NookDir::new("/nowhere");
    let found = find(&nook, fixture.repo.path(), &tree, put_back);
    assert_eq!(found.unwrap().as_ref(), Some(&tree));
}

#[test]
fn a_worktree_without_its_link_can_be_one_that_nook_removes_now() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.at("tree/.git")).unwrap();
    fixture.home.register_project("app", fixture.repo.path());
    let nook = NookDir::new(fixture.home.nook_dir());
    let find = || find(&nook, fixture.repo.path(), &fixture.at("tree"), || ());
    let assert_broken = || {
        let error = find().unwrap_err().to_string();
        assert!(error.starts_with("Git lists "), "{error}");
    };
    assert_broken();
    let lock = nook.project_lock(&"app".parse().unwrap());
    let _held = ProjectLock::acquire(&lock).unwrap();
    let error = find().unwrap_err();
    assert!(matches!(error, Error::WorktreesChange { .. }), "{error}");
    // Nook leaves none that leads somewhere else, so this one is broken whatever Nook does.
    fs::write(fixture.at("tree/.git"), "gitdir: /nowhere\n").unwrap();
    assert_broken();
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
            for (around, root) in [(main.join("sub"), Some(&main)), (fixture.at(folder), None)] {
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
