//! What the next step does after a daemon was killed, or after somebody deleted something.
//!
//! Whatever the state is, nothing that the lead may have written is lost, and what is certainly
//! from Nook is no change.

use super::*;

/// What the lead can write while Nook makes the copy, and which paths are shown then.
const WRITTEN: [(&str, &str, &str); 5] = [
    // Another content than in any commit.
    ("readme", "of the lead\n", "readme"),
    ("src/notes", "of the lead\n", "src/notes"),
    ("ignored", "of the lead\n", "ignored"),
    ("a/b/c", "of the lead\n", "a/"),
    ("src/.git/HEAD", "of the lead\n", "src/.git/"),
];

fn making(to: &str, from: Option<&str>) -> State {
    State::Making {
        to: to.to_owned(),
        from: from.map(str::to_owned),
    }
}

/// Lets the lead write each of [`WRITTEN`] in the state that `prepare` makes, and expects that the
/// next step keeps it and nothing else, and brings the copy to the first commit.
#[track_caller]
fn assert_keeps_what_the_lead_wrote(prepare: impl Fn(&Fixture)) {
    let fixture = Fixture::at_one();
    prepare(&fixture);
    // Without anything of the lead, there is no change.
    let settled = fixture.settle(Some(&fixture.one)).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    assert_eq!(fixture.changes(), []);
    fixture.assert_at(&fixture.one);

    for (path, text, shown) in WRITTEN {
        prepare(&fixture);
        fixture.write(path, text);
        let settled = fixture.settle(Some(&fixture.one)).unwrap();
        assert_eq!(settled.caught.len(), 1, "{path}");
        assert_eq!(settled.caught[0].paths, [shown]);
        assert_eq!(settled.caught[0].not_compared, None);
        let kept = path.replace(".git/", ".git.kept/");
        assert_eq!(read(settled.caught[0].files.join(kept)), text);
        fixture.assert_at(&fixture.one);
    }
}

#[test]
fn before_the_copy_was_first_made() {
    let begun: [(&str, Step); 6] = [
        ("nothing is there", |fixture| {
            fs::remove_dir_all(fixture.at("")).unwrap();
            fs::remove_dir_all(fixture.of_lead("git")).unwrap();
        }),
        ("the directory", |fixture| {
            fs::remove_dir_all(fixture.at("")).unwrap();
            fs::remove_dir_all(fixture.of_lead("git")).unwrap();
            fs::create_dir(fixture.at("")).unwrap();
        }),
        ("the Git directory", |fixture| {
            fs::remove_dir_all(fixture.at("")).unwrap();
            fs::create_dir(fixture.at("")).unwrap();
            fs::remove_file(fixture.of_lead("git/index")).unwrap();
        }),
        ("some of the files", |fixture| {
            fs::remove_dir_all(fixture.at("src")).unwrap();
            fs::remove_dir_all(fixture.at(".git")).unwrap();
            // Git writes the index last, and was killed too.
            let index = fixture.of_lead("git/index");
            fs::rename(&index, fixture.of_lead("git/index.lock")).unwrap();
        }),
        ("all files", |fixture| {
            fs::remove_dir_all(fixture.at(".git")).unwrap();
        }),
        ("everything", |_| {}),
    ];
    for (what, leave) in begun {
        let fixture = Fixture::at_one();
        leave(&fixture);
        fixture.killed_at(making(&fixture.one, None));
        let settled = fixture.settle(Some(&fixture.one)).unwrap();
        assert_eq!(settled, fixture.quiet(&fixture.one), "{what}");
        fixture.assert_at(&fixture.one);
        assert_eq!(fixture.changes(), [], "{what}");

        // A later talk can begin with another commit, and a daemon asks for none.
        leave(&fixture);
        fixture.killed_at(making(&fixture.one, None));
        let settled = fixture.settle(Some(&fixture.two)).unwrap();
        assert_eq!(settled, fixture.quiet(&fixture.two), "{what}");
        leave(&fixture);
        fixture.killed_at(making(&fixture.two, None));
        let settled = fixture.settle(None).unwrap();
        assert_eq!(settled, fixture.quiet(&fixture.two), "{what}");
        assert_eq!(fixture.changes(), [], "{what}");
    }
}

#[test]
fn while_the_copy_was_made() {
    assert_keeps_what_the_lead_wrote(|fixture| {
        fixture.killed_at(making(&fixture.one, None));
        fs::remove_file(fixture.at("link")).unwrap();
        fs::remove_dir_all(fixture.at(".git")).unwrap();
    });
    // Before there was any file.
    let fixture = Fixture::at_one();
    fs::remove_dir_all(fixture.at("")).unwrap();
    fs::remove_dir_all(fixture.of_lead("git")).unwrap();
    fixture.killed_at(making(&fixture.one, None));
    fixture.write("readme", "of the lead\n");
    let change = fixture.catch(&fixture.one);
    // The Git directory is gone, so nobody can tell.
    assert!(change.not_compared.is_some());
    assert_eq!(read(change.files.join("readme")), "of the lead\n");
}

#[test]
fn in_the_middle_of_an_update() {
    /// Puts what only the second commit has into the copy.
    fn some_of_two(fixture: &Fixture) {
        fixture.write("new/file", "new\n");
        fs::remove_dir_all(fixture.at("gone")).unwrap();
    }
    fn update(fixture: &Fixture) {
        fixture.killed_at(making(&fixture.two, Some(&fixture.one)));
    }
    let point = |fixture: &Fixture, dir: PathBuf| {
        fs::write(dir.join("HEAD"), format!("{}\n", fixture.two)).unwrap();
    };
    // Before Git began, in the middle of the files, and between the steps after them.
    assert_keeps_what_the_lead_wrote(update);
    assert_keeps_what_the_lead_wrote(|fixture| {
        some_of_two(fixture);
        let index = fixture.of_lead("git/index");
        fs::copy(&index, fixture.of_lead("git/index.lock")).unwrap();
        update(fixture);
    });
    assert_keeps_what_the_lead_wrote(|fixture| {
        some_of_two(fixture);
        fixture.write("readme", "two\n");
        point(fixture, fixture.of_lead("git"));
        update(fixture);
    });
    assert_keeps_what_the_lead_wrote(|fixture| {
        some_of_two(fixture);
        fixture.write("readme", "two\n");
        point(fixture, fixture.of_lead("git"));
        point(fixture, fixture.at(".git"));
        update(fixture);
    });

    // The next daemon asks for no commit, and goes on to the new one.
    let fixture = Fixture::at_one();
    some_of_two(&fixture);
    update(&fixture);
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.two));
    fixture.assert_at(&fixture.two);

    // A commit of the lead is kept too, and so is a file of the old commit that it has changed.
    let fixture = Fixture::at_one();
    fixture.write("gone/last", "of the lead\n");
    let commit = ["commit", "--quiet", "--all", "--message=mine"];
    run_git(&fixture.at(""), &commit);
    update(&fixture);
    let change = fixture.catch(&fixture.two);
    assert_eq!(change.paths, [".git", "gone/last"]);
    unhide(&change.files);
    let show = run_git(&change.files, &["show", "HEAD:gone/last"]);
    assert_eq!(show, "of the lead");

    // So is a directory where both commits have a file.
    let fixture = Fixture::at_one();
    fs::remove_file(fixture.at("readme")).unwrap();
    fixture.write("readme/inner", "of the lead\n");
    update(&fixture);
    let change = fixture.catch(&fixture.two);
    assert_eq!(change.paths, ["readme"]);
    assert_eq!(read(change.files.join("readme/inner")), "of the lead\n");
}

#[test]
fn in_an_update_from_a_directory_to_a_file() {
    let fixture = Fixture::empty();
    let repo = &fixture.repo;
    let one = repo.write("x/inner", "inner\n").commit("a directory");
    fs::remove_dir_all(repo.path().join("x")).unwrap();
    let two = repo.write("x", "file\n").commit("a file");
    // Before Git began and after it was done, in both directions.
    for (has, from, to) in [
        (&one, &one, &two),
        (&two, &one, &two),
        (&two, &two, &one),
        (&one, &two, &one),
    ] {
        fixture.settle(Some(has)).unwrap();
        fixture.killed_at(making(to, Some(from)));
        let settled = fixture.settle(None).unwrap();
        assert_eq!(settled, fixture.quiet(to));
        fixture.assert_at(to);
    }
    assert_eq!(fixture.changes(), []);
    // What the lead wrote is still found.
    for (has, path) in [(&one, "x/notes"), (&two, "x")] {
        fixture.settle(Some(has)).unwrap();
        fixture.write(path, "of the lead\n");
        fixture.killed_at(making(&two, Some(&one)));
        let change = fixture.catch(&two);
        assert_eq!(change.paths, [path]);
        assert_eq!(read(change.files.join(path)), "of the lead\n");
    }
}

#[test]
fn while_a_change_was_moved() {
    let moved: [(&str, &[&str]); 4] = [
        ("nothing", &[]),
        ("some", &["readme", ".git"]),
        ("others", &["src", "notes"]),
        (
            "everything",
            &[
                ".git",
                ".gitignore",
                "gone",
                "link",
                "notes",
                "readme",
                "src",
            ],
        ),
    ];
    for (what, names) in moved {
        let fixture = Fixture::at_one();
        fixture.write("readme", "of the lead\n");
        fixture.write("notes", "of the lead\n");
        fixture.write("src/main", "of the lead\n");
        let paths = ["notes", "readme", "src/main"].map(str::to_owned);
        fixture.killed_at(State::Moving {
            // Another conversation can have begun since.
            conversation: 7,
            change: 4,
            found: Found::Paths(paths.to_vec()),
            to: Some(fixture.one.clone()),
            stuck: None,
        });
        let files = fixture.of_lead("conversations/7/changes/4/files");
        if !names.is_empty() {
            fs::create_dir_all(&files).unwrap();
        }
        for name in names {
            fs::rename(fixture.at(name), files.join(name)).unwrap();
        }
        let change = fixture.catch(&fixture.one);
        assert_eq!((change.number, &change.files), (4, &files), "{what}");
        assert_eq!(change.paths, paths, "{what}");
        for path in paths {
            assert_eq!(read(files.join(path)), "of the lead\n", "{what}");
        }
        assert!(files.join(".git.kept/HEAD.kept").exists(), "{what}");
        assert_eq!(fixture.changes(), [], "{what}");
        let of_that = fixture.copy().changes(7).unwrap();
        assert_eq!(of_that, [change], "{what}");
    }
}

/// By then, the repositories in it have other names, and nobody could compare it anymore.
#[test]
fn after_a_change_was_compared_and_before_it_was_written_down() {
    let fixture = Fixture::at_one();
    fixture.write("notes", "of the lead\n");
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Unfinished {
            commits: vec![fixture.one.clone()],
        },
        to: Some(fixture.one.clone()),
        stuck: None,
    });
    let change = fixture.of_lead("conversations/1/changes/1");
    fs::create_dir_all(change.join("change.json/in the way")).unwrap();
    fixture.settle(None).unwrap_err();
    assert!(change.join("files/.git.kept").exists());
    fs::remove_dir_all(change.join("change.json")).unwrap();

    let change = fixture.catch(&fixture.one);

    assert_eq!(
        (change.number, &*change.paths),
        (1, &["notes".to_owned()][..])
    );
    assert_eq!(change.not_compared, None);
    assert_eq!(change.repositories, [".git.kept"]);
}

#[test]
fn what_was_moved_is_not_replaced_by_what_came_after_it() {
    let fixture = Fixture::at_one();
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Paths(vec!["notes".to_owned()]),
        to: Some(fixture.one.clone()),
        stuck: None,
    });
    let files = fixture.of_lead("conversations/1/changes/1/files");
    for (name, text) in [("notes", "first\n"), ("notes.2", "second\n")] {
        fs::create_dir_all(&files).unwrap();
        fs::write(files.join(name), text).unwrap();
    }
    // A job of the lead went on.
    fixture.write("notes", "third\n");
    fixture.catch(&fixture.one);
    for (name, text) in [
        ("notes", "first\n"),
        ("notes.2", "second\n"),
        ("notes.3", "third\n"),
    ] {
        assert_eq!(read(files.join(name)), text);
    }
}

/// The next daemon has to compare again then, because a job of the lead can have gone on.
#[test]
fn after_only_files_of_nook_were_found_and_before_they_were_deleted() {
    let fixture = Fixture::at_one();
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Unfinished {
            commits: vec![fixture.one.clone()],
        },
        to: Some(fixture.one.clone()),
        stuck: None,
    });
    let changes = fixture.of_lead("conversations/1/changes");
    fs::create_dir_all(changes.join("1/files")).unwrap();
    let allow = |mode| fs::set_permissions(&changes, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    fixture.settle(None).unwrap_err();
    allow(0o700);
    fixture.write("notes", "of the lead\n");

    let change = fixture.catch(&fixture.one);

    assert_eq!(change.paths, ["notes"]);
    assert_eq!(read(change.files.join("notes")), "of the lead\n");
}

#[test]
fn after_everything_was_moved_and_before_the_files_were_there_again() {
    let fixture = Fixture::at_one();
    fs::remove_dir_all(fixture.at("")).unwrap();
    fs::create_dir(fixture.at("")).unwrap();
    fixture.killed_at(making(&fixture.one, None));
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    fixture.assert_at(&fixture.one);
}

#[test]
fn while_files_of_nook_were_put_away() {
    // Nothing of them is deleted yet, or a part.
    for deleted in [&[][..], &["src", ".git/refs", "readme"]] {
        for written in [None, Some("of the lead\n")] {
            let fixture = Fixture::at_one();
            let files = fixture.of_lead("conversations/1/changes/1/files");
            fs::create_dir_all(files.parent().unwrap()).unwrap();
            if let Some(text) = written {
                fixture.write("notes", text);
            }
            fs::rename(fixture.at(""), &files).unwrap();
            fs::create_dir(fixture.at("")).unwrap();
            for path in deleted {
                let path = files.join(path);
                let removed = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
                removed.unwrap();
            }
            fixture.killed_at(State::Moving {
                conversation: CONVERSATION,
                change: 1,
                found: Found::Unfinished {
                    commits: vec![fixture.two.clone(), fixture.one.clone()],
                },
                to: Some(fixture.one.clone()),
                stuck: None,
            });
            let settled = fixture.settle(None).unwrap();
            fixture.assert_at(&fixture.one);
            assert_eq!(files.exists(), written.is_some());
            assert_eq!(settled.caught.len(), usize::from(written.is_some()));
            for change in settled.caught {
                assert_eq!(change.paths, ["notes"]);
                assert_eq!(read(change.files.join("notes")), "of the lead\n");
            }
        }
    }
}

#[test]
fn while_the_lead_was_removed() {
    let fixture = Fixture::at_one();
    fixture.killed_at(making(&fixture.one, None));
    fs::remove_dir_all(fixture.at("src")).unwrap();
    fs::remove_dir_all(fixture.at(".git/refs")).unwrap();
    assert_eq!(fixture.remove().unwrap(), []);
    assert!(!fixture.at("").exists());
    // The copy goes before the Git directory, and the record last.
    fixture.killed_at(making(&fixture.one, None));
    assert_eq!(fixture.remove().unwrap(), []);
    assert!(!fixture.of_lead("git").exists());
    assert_eq!(fixture.record().copy, None);
}

#[test]
fn a_git_that_was_killed_leaves_nothing_in_the_way() {
    let fixture = Fixture::at_one();
    fs::write(fixture.of_lead("git/index.lock"), "").unwrap();
    fs::create_dir_all(fixture.of_lead("new/.git/refs")).unwrap();
    let settled = fixture.settle(Some(&fixture.two)).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.two));
    fixture.assert_at(&fixture.two);
}

#[test]
fn a_copy_that_somebody_deleted_is_made_again() {
    let delete: [Step; 2] = [
        |fixture| fs::remove_dir_all(fixture.at("")).unwrap(),
        |fixture| {
            fs::remove_dir_all(fixture.at("")).unwrap();
            fs::remove_dir_all(fixture.of_lead("git")).unwrap();
        },
    ];
    for delete in delete {
        for to in [false, true] {
            let fixture = Fixture::at_one();
            delete(&fixture);
            let to = to.then_some(&*fixture.two);
            let settled = fixture.settle(to).unwrap();
            let said = "The copy that the lead reads was gone, so Nook made it again.";
            assert_eq!(settled.said, [said]);
            assert_eq!(settled.caught, []);
            fixture.assert_at(to.unwrap_or(&fixture.one));
        }
    }
}

#[test]
fn what_nook_cannot_compare_is_kept() {
    let fixture = Fixture::at_one();
    fixture.write("notes", "of the lead\n");
    fs::remove_dir_all(fixture.of_lead("git")).unwrap();
    let change = fixture.catch(&fixture.one);
    assert_eq!(change.paths, Vec::<String>::new());
    let why = change.not_compared.unwrap();
    assert!(why.contains("not a git repository"), "{why}");
    assert_eq!(read(change.files.join("notes")), "of the lead\n");

    // Nobody has asked for a copy yet, and still there is one.
    fixture.write("notes", "of the lead\n");
    fs::remove_file(fixture.of_lead("lead.json")).unwrap();
    assert_eq!(fixture.settle(None).unwrap(), Settled::default());
    assert_eq!(read(fixture.at("notes")), "of the lead\n");
    let settled = fixture.settle(Some(&fixture.two)).unwrap();
    fixture.assert_at(&fixture.two);
    let [change] = &settled.caught[..] else {
        panic!("{settled:?}");
    };
    // The number of the first one is taken, also without a record.
    assert_eq!(change.number, 2);
    let why = change.not_compared.as_deref();
    assert_eq!(why, Some("Nook has no record of what it put there"));
    assert_eq!(read(change.files.join("notes")), "of the lead\n");

    // The same if the lead is to go.
    fixture.write("notes", "of the lead\n");
    fs::remove_file(fixture.of_lead("lead.json")).unwrap();
    let caught = fixture.remove().unwrap();
    assert_eq!(caught.len(), 1);
    assert_eq!(read(caught[0].files.join("notes")), "of the lead\n");
    assert!(!fixture.at("").exists());
}
