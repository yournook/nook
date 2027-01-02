use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::*;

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
    let registered = fixture.home.join("app/.git");
    let linked_home = fixture.temp.path().join("linked-home");
    symlink(&fixture.home, &linked_home).unwrap();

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

#[test]
fn a_registered_repository_is_not_offered_if_its_folder_was_moved_behind_a_link() {
    let fixture = Fixture::new();
    let outside = fixture.temp.path().join("outside");
    let registered = outside.join("app/.git");
    let moved = fixture.temp.path().join("moved");
    fs::create_dir_all(moved.join("app/.git")).unwrap();
    fs::create_dir_all(moved.join("other/.git")).unwrap();
    symlink(&moved, &outside).unwrap();

    assert_eq!(find(&fixture.home, &[registered]), [outside.join("other")]);
}
