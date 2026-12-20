//! The Git repositories that a person may want to register as projects.
//!
//! [`find`] looks where repositories usually are: beside the ones that are
//! registered, and below the home directory. It reads folders only and never
//! runs Git, so it is cheap enough to run when a list is opened.
//!
//! A repository is a folder with a `.git` directory. A linked worktree has a
//! `.git` file, and a submodule is inside a repository, so neither is offered.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// How many levels below the home directory are searched. A repository at
/// `~/work/company/team/app` is found, which is deeper than most people keep
/// them, and the search stays short in a home that holds more than code.
const MAX_DEPTH: usize = 4;

/// How many folders are read in all. Without a limit, a home with a huge tree of
/// folders, or a slow network disk in it, would keep the list from opening for
/// a long time. A home with a few hundred repositories stays far below it,
/// because a repository is not entered.
const MAX_DIRECTORIES: usize = 5_000;

/// Folders that never hold a repository that a person works in, at any depth.
/// They hold a copy of other people's code, or what a build wrote, and can be
/// huge.
const SKIPPED: [&str; 2] = ["node_modules", "target"];

/// Folders of the home directory that are not searched. macOS asks the user
/// before a program may read some of them, which would show a question that
/// has nothing to do with the list, and the others hold no code. A folder of
/// the same name deeper down is searched.
const SKIPPED_IN_HOME: [&str; 9] = [
    "Library",
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

/// The Git repositories to offer, sorted by path.
///
/// `registered` are the Git directories of the projects. A project is not
/// offered, and the folders next to its repository are, even outside `home`,
/// because a person who keeps one repository in a folder keeps others there.
/// The folders below `home` are searched down to a depth of four, breadth
/// first. Hidden folders, symbolic links, `node_modules` and `target` are
/// skipped, and so are the folders of `home` that macOS guards or that hold no
/// code, such as `Library` and `Documents`. A repository is not entered, so a
/// repository inside another one is not offered. At most 5,000 folders are
/// read, and one that cannot be read is skipped.
#[must_use]
pub fn find(home: &Path, registered: &[PathBuf]) -> Vec<PathBuf> {
    find_with(home, registered, MAX_DIRECTORIES)
}

/// [`find`], with the number of folders to read given.
fn find_with(home: &Path, registered: &[PathBuf], max_directories: usize) -> Vec<PathBuf> {
    let mut search = Search {
        found: BTreeMap::new(),
        remaining: max_directories,
    };
    // The neighbours first, so that the limit never leaves them out.
    let neighbours: BTreeSet<&Path> = registered
        .iter()
        .filter_map(|git_dir| git_dir.parent()?.parent())
        .collect();
    // The registry holds paths with their links resolved.
    let resolved_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    for folder in neighbours {
        for child in search.children(folder, folder == resolved_home) {
            if is_repository(&child) {
                search.found(child);
            }
        }
    }
    // Level by level, so that the nearest repositories are found before the
    // limit is reached.
    let mut level = vec![home.to_path_buf()];
    for depth in 1..=MAX_DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            for child in search.children(folder, depth == 1 && folder == home) {
                if is_repository(&child) {
                    search.found(child);
                } else {
                    next.push(child);
                }
            }
        }
        level = next;
    }
    let mut folders: Vec<PathBuf> = search
        .found
        .into_values()
        .filter(|folder| !is_registered(folder, registered))
        .collect();
    folders.sort();
    folders
}

/// The folders found so far, and how many more may be read.
struct Search {
    /// The repositories by their path with the links resolved, so that one that
    /// is reached by two paths is offered once, as the first one found.
    found: BTreeMap<PathBuf, PathBuf>,
    remaining: usize,
}

impl Search {
    fn found(&mut self, folder: PathBuf) {
        let key = fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        self.found.entry(key).or_insert(folder);
    }

    /// The folders in `folder` that are worth looking at, sorted by name.
    /// `in_home` says that `folder` is the home directory. Nothing is returned
    /// if `folder` cannot be read or the limit is reached.
    fn children(&mut self, folder: &Path, in_home: bool) -> Vec<PathBuf> {
        if self.remaining == 0 {
            return Vec::new();
        }
        self.remaining -= 1;
        let Ok(entries) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            // The type of the link itself, so that a link is not followed.
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter(|entry| !is_skipped(&entry.file_name(), in_home))
            .map(|entry| entry.path())
            .collect();
        children.sort();
        children
    }
}

/// Whether a folder of this name is not looked at.
fn is_skipped(name: &OsStr, in_home: bool) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.')
        || SKIPPED.contains(&&*name)
        || (in_home && SKIPPED_IN_HOME.contains(&&*name))
}

/// Whether `folder` has a `.git` directory.
fn is_repository(folder: &Path) -> bool {
    fs::symlink_metadata(folder.join(".git")).is_ok_and(|found| found.is_dir())
}

/// Whether the Git directory of `folder` is one of `registered`. The registered
/// paths have their links resolved, and the folder may be reached through one.
fn is_registered(folder: &Path, registered: &[PathBuf]) -> bool {
    let git_dir = folder.join(".git");
    registered.contains(&git_dir)
        || fs::canonicalize(&git_dir).is_ok_and(|resolved| registered.contains(&resolved))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use nook_test_support::TempHome;

    use super::*;

    /// A temporary folder with a home in it, and a folder next to the home.
    struct Fixture {
        temp: TempHome,
        home: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = TempHome::new();
            let home = temp.path().join("home");
            fs::create_dir(&home).unwrap();
            Self { temp, home }
        }

        /// A folder below the home with a `.git` directory.
        fn repository(&self, path: &str) -> PathBuf {
            let folder = self.home.join(path);
            fs::create_dir_all(folder.join(".git")).unwrap();
            folder
        }

        fn folder(&self, path: &str) -> PathBuf {
            let folder = self.home.join(path);
            fs::create_dir_all(&folder).unwrap();
            folder
        }

        fn found(&self) -> Vec<PathBuf> {
            find(&self.home, &[])
        }
    }

    #[test]
    fn repositories_are_found_sorted_by_path() {
        let fixture = Fixture::new();
        let b = fixture.repository("work/b");
        let a = fixture.repository("work/a");
        let c = fixture.repository("c");

        assert_eq!(fixture.found(), [c, a, b]);
    }

    #[test]
    fn a_repository_inside_a_repository_is_not_offered() {
        let fixture = Fixture::new();
        let outer = fixture.repository("outer");
        fixture.repository("outer/vendor/inner");

        assert_eq!(fixture.found(), [outer]);
    }

    #[test]
    fn a_linked_worktree_is_not_offered_but_its_folder_is_searched() {
        let fixture = Fixture::new();
        let worktree = fixture.folder("worktree");
        fs::write(
            worktree.join(".git"),
            "gitdir: /elsewhere/.git/worktrees/w\n",
        )
        .unwrap();
        let inside = fixture.repository("worktree/inside");

        assert_eq!(fixture.found(), [inside]);
    }

    #[test]
    fn a_symbolic_link_is_not_followed() {
        let fixture = Fixture::new();
        let real = fixture.temp.path().join("real");
        fs::create_dir_all(real.join(".git")).unwrap();
        fs::create_dir_all(real.join("sub/deep/.git")).unwrap();
        symlink(&real, fixture.home.join("link")).unwrap();
        let kept = fixture.repository("kept");

        assert_eq!(fixture.found(), [kept]);
    }

    #[test]
    fn a_hidden_folder_is_skipped() {
        let fixture = Fixture::new();
        fixture.repository(".dotfiles");
        fixture.repository("work/.cache/app");
        let shown = fixture.repository("work/app");

        assert_eq!(fixture.found(), [shown]);
    }

    #[test]
    fn node_modules_and_target_are_skipped_at_every_depth() {
        let fixture = Fixture::new();
        fixture.repository("node_modules/package");
        fixture.repository("work/node_modules/package");
        fixture.repository("target/checkout");
        fixture.repository("work/target/checkout");
        let shown = fixture.repository("work/app");

        assert_eq!(fixture.found(), [shown]);
    }

    #[test]
    fn the_folders_that_macos_guards_are_skipped_in_the_home_only() {
        let fixture = Fixture::new();
        let names = [
            "Library",
            "Applications",
            "Desktop",
            "Documents",
            "Downloads",
            "Movies",
            "Music",
            "Pictures",
            "Public",
        ];
        let mut deeper = Vec::new();
        for name in names {
            fixture.repository(&format!("{name}/app"));
            deeper.push(fixture.repository(&format!("work/{name}/app")));
        }
        deeper.sort();

        assert_eq!(fixture.found(), deeper);
    }

    #[test]
    fn the_guarded_folders_are_skipped_next_to_a_registered_repository_in_the_home() {
        let fixture = Fixture::new();
        let registered = fixture.repository("app").join(".git");
        fixture.repository("Documents");
        let shown = fixture.repository("other");
        let linked_home = fixture.temp.path().join("linked-home");
        symlink(&fixture.home, &linked_home).unwrap();

        for home in [&fixture.home, &linked_home] {
            assert_eq!(
                find(home, std::slice::from_ref(&registered)),
                std::slice::from_ref(&shown)
            );
        }
    }

    #[test]
    fn a_repository_four_levels_down_is_found_and_one_five_levels_down_is_not() {
        let fixture = Fixture::new();
        let found = fixture.repository("a/b/c/d");
        fixture.repository("a/b/c/e/f");

        assert_eq!(fixture.found(), [found]);
    }

    #[test]
    fn a_registered_repository_is_not_offered_but_its_neighbours_are_even_outside_the_home() {
        let fixture = Fixture::new();
        let outside = fixture.temp.path().join("outside");
        let registered = outside.join("app");
        let neighbour = outside.join("neighbour");
        fs::create_dir_all(registered.join(".git")).unwrap();
        fs::create_dir_all(neighbour.join(".git")).unwrap();
        fs::create_dir_all(outside.join("plain/deep/.git")).unwrap();
        let in_home = fixture.repository("work/in-home");
        let also_registered = fixture.repository("work/known");

        let found = find(
            &fixture.home,
            &[registered.join(".git"), also_registered.join(".git")],
        );

        assert_eq!(found, [in_home, neighbour]);
    }

    #[test]
    fn a_registered_repository_is_recognised_through_a_link_to_the_home() {
        let fixture = Fixture::new();
        fixture.repository("app");
        let kept = fixture.repository("other");
        // The registry holds the path with its links resolved.
        let registered = fixture.home.join("app/.git");
        let linked_home = fixture.temp.path().join("linked-home");
        symlink(&fixture.home, &linked_home).unwrap();

        // Found once, through the neighbours of the registered repository.
        assert_eq!(find(&linked_home, &[registered]), [kept]);
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_skipped() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new();
        let locked = fixture.folder("locked");
        fixture.repository("locked/hidden-from-us");
        let shown = fixture.repository("open");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        // The super-user reads it anyway.
        let readable = fs::read_dir(&locked).is_ok();

        let found = fixture.found();

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert_eq!(found, [shown]);
        }
    }

    #[test]
    fn only_as_many_folders_as_the_limit_are_read() {
        let fixture = Fixture::new();
        for name in ["d1", "d2", "d3", "d4", "d5"] {
            fixture.repository(&format!("{name}/app"));
        }

        // The home, then the first two of its folders, in the order of their names.
        let found = find_with(&fixture.home, &[], 3);

        assert_eq!(
            found,
            [fixture.home.join("d1/app"), fixture.home.join("d2/app")]
        );
        assert_eq!(find_with(&fixture.home, &[], 0), Vec::<PathBuf>::new());
        assert_eq!(find_with(&fixture.home, &[], 6).len(), 5);
    }

    #[test]
    fn a_missing_home_offers_nothing() {
        let fixture = Fixture::new();

        assert_eq!(find(&fixture.home.join("gone"), &[]), Vec::<PathBuf>::new());
    }
}
