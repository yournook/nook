//! Bringing the copy to another commit.

use std::os::unix::fs::MetadataExt as _;

use super::*;

/// Deletes an object of the project.
fn lose(fixture: &Fixture, object: &str) {
    let hash = fixture.repo.git(&["rev-parse", object]);
    let (dir, file) = hash.split_at(2);
    let objects = fixture.repo.path().join(".git/objects");
    fs::remove_file(objects.join(dir).join(file)).unwrap();
}

#[test]
fn an_update_writes_only_what_differs() {
    let fixture = Fixture::at_one();
    let number = |name: &str| fixture.at(name).metadata().unwrap().ino();
    let before = ["", "src/main", ".git"].map(number);
    // The lead has only touched it, which Git would take for a change.
    fixture.write("readme", "one\n");
    let settled = fixture.settle(Some(&fixture.two)).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.two));
    fixture.assert_at(&fixture.two);
    assert_eq!(read(fixture.at("readme")), "two\n");
    assert_eq!(read(fixture.at("new/file")), "new\n");
    assert!(!fixture.at("gone").exists());
    assert_eq!(["", "src/main", ".git"].map(number), before);

    // Back again, and once more to the same one.
    for _ in 0..2 {
        let settled = fixture.settle(Some(&fixture.one)).unwrap();
        assert_eq!(settled, fixture.quiet(&fixture.one));
        fixture.assert_at(&fixture.one);
    }
    assert_eq!(fixture.changes(), []);
}

#[test]
fn the_directory_stays_when_a_change_is_taken_out() {
    let fixture = Fixture::at_one();
    let number = || fixture.at("").metadata().unwrap().ino();
    let before = number();
    fixture.write("readme", "of the lead\n");
    fixture.catch(&fixture.one);
    assert_eq!(number(), before, "the program of the lead works in it");
}

#[test]
fn a_change_is_kept_before_an_update() {
    let fixture = Fixture::at_one();
    fixture.write("new/file", "of the lead\n");
    let settled = fixture.settle(Some(&fixture.two)).unwrap();
    assert_eq!(settled.commit.as_deref(), Some(&*fixture.two));
    assert_eq!(settled.caught[0].paths, ["new/"]);
    let kept = settled.caught[0].files.join("new/file");
    assert_eq!(read(kept), "of the lead\n");
    fixture.assert_at(&fixture.two);
}

#[test]
fn a_copy_that_cannot_get_the_new_commit_keeps_the_old_one() {
    // Git finds out before it changes a file, or after it has changed some.
    for lost in ["main^{tree}", "main:new/file"] {
        let fixture = Fixture::at_one();
        lose(&fixture, lost);
        for _ in 0..2 {
            let settled = fixture.settle(Some(&fixture.two)).unwrap();
            assert_eq!(settled.commit.as_deref(), Some(&*fixture.one), "{lost}");
            assert_eq!(settled.caught, [], "{lost}");
            let said = settled.behind.unwrap();
            let begins = format!(
                "The lead still reads the commit {}, because Nook could not bring its copy to {}: \
                 git ",
                fixture.one, fixture.two
            );
            assert!(said.starts_with(&begins), "{said}");
            fixture.assert_at(&fixture.one);
        }
        // The same if something else has to be done first.
        fixture.write("notes", "of the lead\n");
        let settled = fixture.settle(Some(&fixture.two)).unwrap();
        assert_eq!(settled.commit.as_deref(), Some(&*fixture.one), "{lost}");
        assert_eq!(settled.caught[0].paths, ["notes"], "{lost}");
        assert!(settled.behind.is_some(), "{lost}");
        fixture.assert_at(&fixture.one);
    }
}

#[test]
fn a_first_talk_fails_if_the_commit_cannot_be_checked_out() {
    let fixture = Fixture::new();
    lose(&fixture, "main:new/file");
    let error = fixture.settle(Some(&fixture.two)).unwrap_err().to_string();
    assert!(error.starts_with("git read-tree"), "{error}");
    assert_eq!(fixture.changes(), []);
    // It goes on with a commit that can be.
    let settled = fixture.settle(Some(&fixture.one)).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    fixture.assert_at(&fixture.one);
}

#[test]
fn a_commit_that_is_gone_from_the_repository_loses_nothing() {
    let fixture = Fixture::new();
    fixture.settle(Some(&fixture.two)).unwrap();
    let forget = || {
        let amend = ["commit", "--quiet", "--amend", "--allow-empty"];
        fixture
            .repo
            .git(&[&amend[..], &["--message=another"]].concat());
        let expire = ["reflog", "expire", "--expire=now", "--all"];
        fixture.repo.git(&expire);
        fixture.repo.git(&["prune", "--expire=now"]);
        fixture.repo.head()
    };
    fixture.repo.write("readme", "three\n");
    fixture.repo.git(&["add", "readme"]);
    let three = forget();
    let object = fixture.repo.path().join(".git/objects");
    let object = object.join(&fixture.two[..2]).join(&fixture.two[2..]);
    assert!(!object.exists());

    // What the lead changes there is kept, but the commit cannot be checked out again.
    fixture.write("readme", "of the lead\n");
    fixture.settle(None).unwrap_err();
    let changes = fixture.changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].paths, ["readme"]);
    assert_eq!(read(changes[0].files.join("readme")), "of the lead\n");
    let settled = fixture.settle(Some(&three)).unwrap();
    assert_eq!(settled, fixture.quiet(&three));
    fixture.assert_at(&three);

    // Without a change, an update does not need the old one.
    fixture.repo.write("readme", "four\n");
    fixture.repo.git(&["add", "readme"]);
    let four = forget();
    let settled = fixture.settle(Some(&four)).unwrap();
    assert_eq!(settled, fixture.quiet(&four));
    fixture.assert_at(&four);
}

/// As after `git clone --depth 1` in the same place.
#[test]
fn a_repository_that_was_cloned_again_without_its_history_leaves_no_change() {
    let fixture = Fixture::at_one();
    let origin = fixture.home.path().join("origin");
    fs::rename(fixture.repo.path(), &origin).unwrap();
    let url = format!("file://{}", origin.display());
    let into = fixture.repo.path().to_str().unwrap();
    let clone = ["clone", "--quiet", "--depth=1", &url, into];
    run_git(fixture.home.path(), &clone);
    let old = ["cat-file", "-e", &fixture.one];
    assert_eq!(fixture.trusting_git(fixture.repo.path(), &old), None);

    let settled = fixture.settle(Some(&fixture.two)).unwrap();

    assert_eq!(settled, fixture.quiet(&fixture.two));
    fixture.assert_at(&fixture.two);
    assert_eq!(fixture.changes(), []);
}

#[test]
fn a_copy_whose_commit_is_nowhere_anymore_is_not_taken_for_a_good_one() {
    for wants_new in [false, true] {
        let mut fixture = Fixture::at_one();
        fixture.repo = TestRepo::init(fixture.home.path().join("another"));
        let to = if wants_new {
            &fixture.two
        } else {
            &fixture.one
        };

        fixture.settle(Some(to)).unwrap_err();

        assert_eq!(read(fixture.at("readme")), "one\n");
    }
}

/// A full disk can end an attempt after the Git directory of the lead was made.
#[test]
fn what_an_attempt_has_left_does_not_come_into_the_next_one() {
    let fixture = Fixture::new();
    let copy = fixture.copy();
    let git = copy.git().unwrap();
    let source = Source::of(fixture.repo.path()).unwrap();
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    git.renew(&source, &fixture.two).unwrap();
    git.check_out(&elsewhere, &fixture.two).unwrap();
    let left = git.make_dir(&source, &fixture.two).unwrap();
    git.make_index_for_lead(&left.join("index"), &fixture.two)
        .unwrap();

    copy.make(&git, &mut fixture.record(), &source, &fixture.one)
        .unwrap();

    fixture.assert_at(&fixture.one);
}

#[test]
fn whether_the_copy_borrows_from_a_repository_as_it_is_now_is_known() {
    let fixture = Fixture::at_one();
    let copy = fixture.copy();
    let git = copy.git().unwrap();
    let source = || Source::of(fixture.repo.path()).unwrap();
    assert!(git.is_for(&source()).unwrap());
    fs::write(fixture.repo.path().join(".git/shallow"), "").unwrap();
    assert!(!git.is_for(&source()).unwrap());
    let other = TestRepo::init(fixture.home.path().join("other"));
    assert!(!git.is_for(&Source::of(other.path()).unwrap()).unwrap());
}

#[test]
fn a_repository_that_was_moved_lends_its_objects_again() {
    let mut fixture = Fixture::new();
    // Git takes this name for a pattern that means `link`.
    symlink("src/main", fixture.repo.path().join(":link")).unwrap();
    let three = fixture.repo.commit("three");
    fixture.settle(Some(&three)).unwrap();
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::rename(fixture.repo.path(), &elsewhere).unwrap();
    // Nook can look without it, also at a link that is another one with the same target.
    for name in ["link", ":link"] {
        let link = fixture.at(name);
        let target = fs::read_link(&link).unwrap();
        fs::remove_file(&link).unwrap();
        symlink(target, link).unwrap();
    }
    assert_eq!(fixture.settle(None).unwrap(), fixture.quiet(&three));
    fixture.repo = TestRepo::at(&elsewhere);
    for commit in [&three, &fixture.two] {
        let settled = fixture.settle(Some(commit)).unwrap();
        assert_eq!(settled, fixture.quiet(commit));
        fixture.assert_at(commit);
    }
    assert_eq!(fixture.changes(), []);
}

#[test]
fn the_lead_of_a_shallow_repository_sees_its_history_after_an_update() {
    let mut fixture = Fixture::new();
    let url = format!("file://{}", fixture.repo.path().display());
    let clone = ["clone", "--quiet", "--depth=1", &url, "shallow"];
    run_git(fixture.home.path(), &clone);
    let origin = TestRepo::at(fixture.repo.path());
    fixture.repo = TestRepo::at(fixture.home.path().join("shallow"));
    let history = || run_git(&fixture.at(""), &["log", "--format=%H"]);
    fixture.settle(Some(&fixture.two)).unwrap();
    assert_eq!(history(), fixture.two);

    // The history ends at another commit then.
    origin.write("readme", "three\n").commit("three");
    let four = origin.write("readme", "four\n").commit("four");
    let fetch = ["fetch", "--quiet", "--depth=1", "origin", "main"];
    fixture.repo.git(&fetch);
    fixture.settle(Some(&four)).unwrap();
    assert_eq!(history(), four);
    // Or nowhere anymore.
    fixture.repo.git(&["fetch", "--quiet", "--unshallow"]);
    fixture.settle(Some(&four)).unwrap();
    assert_eq!(history().lines().count(), 4);
    fixture.assert_at(&four);
}

#[test]
fn submodules_are_left_out() {
    let fixture = Fixture::empty();
    let repo = &fixture.repo;
    let set = |commit: &str| {
        let entry = format!("160000,{commit},lib/sub");
        repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
        repo.git(&["commit", "--quiet", "--message=a submodule"]);
        repo.head()
    };
    repo.write("readme", "one\n").commit("one");
    let one = set(&"1".repeat(40));
    let two = set(&"2".repeat(40));
    repo.git(&["rm", "--quiet", "--cached", "lib/sub"]);
    let three = repo.write("lib/sub/file", "in the repository\n");
    let three = three.commit("no submodule");

    let seen = || {
        let copy = fixture.at("");
        let status = run_git(&copy, &["status", "--porcelain"]);
        (tree(&copy).into_keys().collect::<Vec<_>>(), status)
    };
    let only_readme = (vec!["readme".to_owned()], String::new());
    for commit in [&one, &two, &one] {
        let settled = fixture.settle(Some(commit)).unwrap();
        assert_eq!(settled, fixture.quiet(commit));
        assert_eq!(seen(), only_readme, "the lead sees none as deleted");

        // What the lead puts there is a change, also a repository.
        fixture.write("lib/sub/work", "of the lead\n");
        run_git(&fixture.at("lib/sub"), &["init", "--quiet"]);
        let settled = fixture.settle(None).unwrap();
        assert_eq!(settled.caught[0].paths, ["lib/"]);
        let kept = settled.caught[0].files.join("lib/sub/work");
        assert_eq!(read(kept), "of the lead\n");
        assert_eq!(seen(), only_readme);
    }
    // An update that was interrupted leaves no change behind either.
    fixture.killed_at(State::Making {
        to: two.clone(),
        from: Some(one),
    });
    let settled = fixture.settle(Some(&two)).unwrap();
    assert_eq!(settled, fixture.quiet(&two));
    fixture.settle(Some(&three)).unwrap();
    fixture.assert_at(&three);
    let settled = fixture.settle(Some(&two)).unwrap();
    assert_eq!(settled, fixture.quiet(&two));
    assert_eq!(seen(), only_readme);
}
