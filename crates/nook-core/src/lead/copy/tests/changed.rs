//! What counts as a change of the lead, and that nothing which it has written runs.

use nook_test_support::write_executable;

use super::*;

/// A kind of change: what it is, how the lead makes it, which paths are shown, and what can still
/// be read of it.
type Kind = (
    &'static str,
    Step,
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

/// Lets Git start the program with this path.
type Trap = fn(&Fixture, &str);

fn run(fixture: &Fixture, args: &[&str]) {
    run_git(&fixture.at(""), args);
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

const KINDS: &[Kind] = &[
    (
        "a tracked file is changed",
        |lead| lead.write("readme", "of the lead\n"),
        &["readme"],
        &[("readme", "of the lead\n"), ("src/main", "main\n")],
    ),
    (
        "one is changed and has the same length",
        |lead| lead.write("readme", "One\n"),
        &["readme"],
        &[("readme", "One\n")],
    ),
    (
        "one is deleted",
        |lead| fs::remove_file(lead.at("src/main")).unwrap(),
        &["src/main"],
        &[("readme", "one\n")],
    ),
    (
        "all are deleted",
        |lead| {
            for name in ["readme", "link", ".gitignore"] {
                fs::remove_file(lead.at(name)).unwrap();
            }
            for name in ["src", "gone"] {
                fs::remove_dir_all(lead.at(name)).unwrap();
            }
        },
        &[".gitignore", "gone/last", "link", "readme", "src/main"],
        &[],
    ),
    (
        "one can be executed",
        |lead| set_mode(&lead.at("readme"), 0o755),
        &["readme"],
        &[("readme", "one\n")],
    ),
    (
        "a file is a directory",
        |lead| {
            fs::remove_file(lead.at("readme")).unwrap();
            lead.write("readme/inner", "of the lead\n");
        },
        &["readme"],
        &[("readme/inner", "of the lead\n")],
    ),
    (
        "a link leads elsewhere",
        |lead| {
            fs::remove_file(lead.at("link")).unwrap();
            symlink("src/main", lead.at("link")).unwrap();
        },
        &["link"],
        &[("link", "main\n")],
    ),
    (
        "a file is new",
        |lead| lead.write("src/notes", "of the lead\n"),
        &["src/notes"],
        &[("src/notes", "of the lead\n")],
    ),
    (
        "a directory is new",
        |lead| {
            lead.write("a/b/c", "of the lead\n");
            lead.write("a/d", "of the lead\n");
        },
        &["a/"],
        &[("a/b/c", "of the lead\n"), ("a/d", "of the lead\n")],
    ),
    (
        "ignored files are new",
        |lead| {
            lead.write("ignored", "of the lead\n");
            lead.write("build/output", "of the lead\n");
        },
        &["build/", "ignored"],
        &[
            ("ignored", "of the lead\n"),
            ("build/output", "of the lead\n"),
        ],
    ),
    (
        "a repository is new",
        |lead| {
            lead.write("nested/work", "of the lead\n");
            run_git(&lead.at("nested"), &["init", "--quiet"]);
        },
        &["nested/"],
        &[
            ("nested/work", "of the lead\n"),
            ("nested/.git.kept/HEAD.kept", "ref: refs/heads/master\n"),
        ],
    ),
    (
        // Git does not say that it is there.
        "a repository is new in a directory of the commit",
        |lead| {
            run_git(&lead.at("src"), &["init", "--quiet"]);
        },
        &["src/.git/"],
        &[("src/.git.kept/HEAD.kept", "ref: refs/heads/master\n")],
    ),
    (
        "a name differs only in case",
        |lead| fs::rename(lead.at("src"), lead.at("SRC")).unwrap(),
        // A disk that takes both for the same one still has the file of the commit.
        &["SRC/"],
        &[("SRC/main", "main\n")],
    ),
];

#[test]
fn every_kind_of_change_is_kept_and_the_copy_is_as_before() {
    let fixture = Fixture::at_one();
    let mut caught = Vec::new();
    for (what, make, shown, kept) in KINDS {
        make(&fixture);
        let change = fixture.catch(&fixture.one);
        let mut paths = change.paths.clone();
        // On a disk that tells the names apart, the file of the commit is gone as well.
        paths.retain(|path| *what != "a name differs only in case" || path != "src/main");
        assert_eq!(paths, *shown, "{what}");
        assert_eq!(change.not_compared, None, "{what}");
        let nested = match *what {
            "a repository is new" => Some("nested/.git.kept"),
            "a repository is new in a directory of the commit" => Some("src/.git.kept"),
            _ => None,
        };
        let repositories: Vec<_> = [".git.kept"].into_iter().chain(nested).collect();
        assert_eq!(change.repositories, repositories, "{what}");
        for (path, text) in *kept {
            assert_eq!(read(change.files.join(path)), *text, "{what}: {path}");
        }
        caught.push(change);
    }
    assert!(caught.iter().map(|change| change.number).eq(1..=13));
    assert_eq!(fixture.changes(), caught);
}

#[test]
fn a_directory_that_nobody_can_read_is_kept() {
    let fixture = Fixture::at_one();
    fixture.write("hidden/work", "of the lead\n");
    set_mode(&fixture.at("hidden"), 0o300);
    let change = fixture.catch(&fixture.one);
    set_mode(&change.files.join("hidden"), 0o700);
    assert_eq!(read(change.files.join("hidden/work")), "of the lead\n");
    // The superuser can read it.
    if let Some(why) = change.not_compared {
        assert!(
            why.contains(fixture.at("hidden").to_str().unwrap()),
            "{why}"
        );
        assert_eq!(change.paths, Vec::<String>::new());
    } else {
        assert_eq!(change.paths, ["hidden/"]);
    }
}

#[test]
fn whoever_only_looks_changes_nothing() {
    let fixture = Fixture::at_one();
    // With these, it would make files besides the index.
    let settings = "[core]\n\tsplitIndex = true\n";
    fs::write(fixture.home.path().join("gitconfig"), settings).unwrap();
    let monitor = ["config", "--type=bool", "core.fsmonitor"];
    let monitor = fixture.trusting_git(&fixture.at(""), &monitor);
    assert_eq!(monitor.as_deref(), Some("false\n"));
    // Git writes the index then.
    put_back(&fixture.at("readme"));
    let index = fixture.at(".git/index");
    let before = fs::read(&index).unwrap();
    run(&fixture, &["status"]);
    run(&fixture, &["log"]);
    run(&fixture, &["diff"]);
    assert_ne!(fs::read(&index).unwrap(), before);
    // It can be about to do that.
    fixture.write(".git/index.lock", "half");
    // Git has no empty directories.
    fs::create_dir_all(fixture.at("empty/inner")).unwrap();
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    assert_eq!(fixture.changes(), []);
}

/// Claude Code makes these whenever it starts a command, and another set of them each time.
#[test]
fn directories_without_a_file_are_no_change_and_hold_up_no_update() {
    const MADE: [&str; 6] = [
        ".git/worktrees",
        ".git/branches",
        ".git/remotes",
        ".git/glab-cli",
        ".git/objects/info/commit-graphs",
        ".claude/.cc-writes",
    ];
    let fixture = Fixture::at_one();
    let make = || {
        for dir in MADE {
            fs::create_dir_all(fixture.at(dir)).unwrap();
        }
    };
    make();
    // They stay, because a program can be about to use them.
    for commit in [&fixture.one, &fixture.two] {
        let settled = fixture.settle(Some(commit)).unwrap();
        assert_eq!(settled, fixture.quiet(commit));
        fixture.assert_at(commit);
        for dir in MADE {
            assert!(fixture.at(dir).is_dir(), "{dir}");
        }
    }
    // Also not if a daemon was killed in the middle of an update.
    fixture.killed_at(State::Making {
        to: fixture.one.clone(),
        from: Some(fixture.two.clone()),
    });
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    // A commit can have a file in the place of one.
    make();
    let three = { fixture.repo.write(".claude/.cc-writes", "a file\n") }.commit("three");
    let settled = fixture.settle(Some(&three)).unwrap();
    assert_eq!(settled, fixture.quiet(&three));
    fixture.assert_at(&three);
    assert_eq!(fixture.changes(), []);
}

#[test]
fn what_the_lead_changes_in_its_repository_is_kept() {
    let fixture = Fixture::at_one();
    let changes: [(&str, Step, &str); 10] = [
        (
            "a commit",
            |lead| {
                lead.write("readme", "of the lead\n");
                run(lead, &["commit", "--quiet", "--all", "--message=mine"]);
                // The files are as before, so only the repository has it.
                run(lead, &["checkout", "--quiet", "--detach", &lead.one]);
            },
            "logs/HEAD",
        ),
        (
            "something staged",
            |lead| {
                lead.write("readme", "of the lead\n");
                run(lead, &["add", "readme"]);
                lead.write("readme", "one\n");
            },
            "objects",
        ),
        (
            "another commit is checked out",
            |lead| lead.write(".git/HEAD", &format!("{}\n", lead.two)),
            "HEAD.kept",
        ),
        (
            "a branch",
            |lead| run(lead, &["branch", "mine"]),
            "refs/heads/mine",
        ),
        (
            "a setting",
            |lead| run(lead, &["config", "alias.x", "!x"]),
            "config",
        ),
        (
            "a hook",
            |lead| lead.write(".git/hooks/pre-commit", ""),
            "hooks/pre-commit",
        ),
        (
            "a link in the place of a file",
            |lead| {
                fs::remove_file(lead.at(".git/config")).unwrap();
                symlink("HEAD", lead.at(".git/config")).unwrap();
            },
            "config",
        ),
        (
            "a directory in the place of the index",
            |lead| {
                fs::remove_file(lead.at(".git/index")).unwrap();
                lead.write(".git/index/work", "of the lead\n");
            },
            "index/work",
        ),
        (
            "something is deleted",
            |lead| fs::remove_dir_all(lead.at(".git/refs")).unwrap(),
            "HEAD.kept",
        ),
        (
            "an empty file in a new directory",
            |lead| lead.write(".git/worktrees/a/locked", ""),
            "worktrees/a/locked",
        ),
    ];
    for (what, make, kept) in changes {
        make(&fixture);
        let change = fixture.catch(&fixture.one);
        assert_eq!(change.paths, [".git"], "{what}");
        let kept = change.files.join(".git.kept").join(kept);
        assert!(kept.symlink_metadata().is_ok(), "{what}");
    }
    fs::remove_dir_all(fixture.at(".git")).unwrap();
    assert_eq!(fixture.catch(&fixture.one).paths, [".git"]);
    // One that is a link to a repository of the person.
    fs::rename(fixture.at(".git"), fixture.home.path().join("away")).unwrap();
    let of_person = fixture.repo.path().join(".git");
    let before = tree(&of_person);
    symlink(&of_person, fixture.at(".git")).unwrap();
    assert_eq!(fixture.catch(&fixture.one).paths, [".git"]);
    assert_eq!(tree(&of_person), before);
}

/// Each trap is also shown to work for a Git that trusts the repository of the lead.
#[test]
fn nothing_that_the_lead_writes_for_git_runs() {
    let traps: [(&str, Trap); 6] = [
        ("a hook", |lead, program| {
            let hook = lead.at(".git/hooks/post-index-change");
            fs::create_dir_all(hook.parent().unwrap()).unwrap();
            write_executable(&hook, &format!("#!/bin/sh\nexec '{program}'\n"));
        }),
        ("core.fsmonitor", |lead, program| {
            run(lead, &["config", "core.fsmonitor", program]);
        }),
        ("a filter of the lead", |lead, program| {
            run(lead, &["config", "filter.trap.clean", program]);
            lead.write(".git/info/attributes", "* filter=trap\n");
        }),
        ("a filter of the person", |lead, program| {
            let settings = format!("[filter \"theirs\"]\n\tclean = {program}\n");
            fs::write(lead.home.path().join("gitconfig"), settings).unwrap();
            lead.write(".gitattributes", "* filter=theirs\n");
            // Else the attributes of Nook are still there for whoever trusts it.
            fs::remove_file(lead.at(".git/info/attributes")).unwrap();
        }),
        ("an included file", |lead, program| {
            let settings = format!("[core]\n\tfsmonitor = {program}\n");
            let included = lead.home.path().join("included");
            fs::write(&included, settings).unwrap();
            run(
                lead,
                &["config", "include.path", included.to_str().unwrap()],
            );
        }),
        ("objects elsewhere", |lead, _| {
            let other = lead.home.path().join("other");
            fs::create_dir_all(&other).unwrap();
            let line = format!("{}\n", other.display());
            lead.write(".git/objects/info/alternates", &line);
        }),
    ];
    for (what, set) in traps {
        let fixture = Fixture::at_one();
        let ran = fixture.home.path().join("ran");
        let program = fixture.home.path().join("trap");
        write_executable(
            &program,
            &format!("#!/bin/sh\necho x >> '{}'\ncat\n", ran.display()),
        );
        set(&fixture, program.to_str().unwrap());
        // Git has to read the file.
        fixture.write("readme", "One\n");
        let change = fixture.catch(&fixture.one);
        assert!(change.paths.contains(&"readme".to_owned()), "{what}");
        assert!(change.paths.contains(&".git".to_owned()), "{what}");
        assert_eq!(read(change.files.join("readme")), "One\n", "{what}");
        assert!(!ran.exists(), "{what}");

        // Also not if a daemon was killed, and where a file is to be written.
        set(&fixture, program.to_str().unwrap());
        fixture.write("readme", "One\n");
        fixture.killed_at(State::Making {
            to: fixture.two.clone(),
            from: Some(fixture.one.clone()),
        });
        let settled = fixture.settle(Some(&fixture.two)).unwrap();
        assert_eq!(settled.caught.len(), 1, "{what}");
        assert!(!ran.exists(), "{what}");

        // Also not for whoever only goes into what is kept.
        put_back(&change.files.join("src/main"));
        for dir in ["", ".git.kept"] {
            let printed = fixture.trusting_git(&change.files.join(dir), &["status"]);
            assert_eq!(printed, None, "{what}");
        }
        assert!(!ran.exists(), "{what}");

        unhide(&change.files);
        let printed = fixture.trusting_git(&change.files, &["log", "--patch"]);
        fixture.trusting_git(&change.files, &["status"]);
        if what == "objects elsewhere" {
            assert_eq!(printed, None, "the commit is not there");
        } else {
            assert!(ran.exists(), "{what} is no trap");
        }
    }
}

#[test]
fn a_filter_of_the_commit_does_not_run_either() {
    let fixture = Fixture::empty();
    let ran = fixture.home.path().join("ran");
    let settings = format!(
        "[filter \"lfs\"]\n\tsmudge = \"echo x >> '{0}'; cat\"\n\tclean = \"echo x >> '{0}'; cat\"\n",
        ran.display()
    );
    fs::write(fixture.home.path().join("gitconfig"), settings).unwrap();
    fixture.repo.write(".gitattributes", "*.bin filter=lfs\n");
    let commit = fixture.repo.write("a.bin", "a pointer\n").commit("one");
    fixture.settle(Some(&commit)).unwrap();
    // Neither for Nook nor for the lead, which would see the content as a change of the pointer.
    put_back(&fixture.at("a.bin"));
    let diff = fixture.trusting_git(&fixture.at(""), &["diff"]);
    assert_eq!(diff.as_deref(), Some(""));
    fixture.assert_at(&commit);
    assert!(!ran.exists());
    // But it does in a worktree of the project.
    let worktree = fixture.home.path().join("worktree");
    let add = ["worktree", "add", "--detach", worktree.to_str().unwrap()];
    fixture.trusting_git(fixture.repo.path(), &add).unwrap();
    assert!(ran.exists());
}

#[test]
fn a_directory_of_the_person_is_never_changed_through_a_link() {
    let fixture = Fixture::at_one();
    let person = fixture.home.path().join("person");
    let states: [Step; 3] = [
        |_| {},
        |lead| {
            lead.killed_at(State::Making {
                to: lead.two.clone(),
                from: Some(lead.one.clone()),
            });
        },
        |lead| {
            lead.killed_at(State::Moving {
                conversation: CONVERSATION,
                change: 3,
                found: Found::Paths(vec!["src".to_owned()]),
                to: Some(lead.one.clone()),
                stuck: None,
            });
        },
    ];
    for state in states {
        // The files are as in the commit, so only the link itself is a change.
        fs::create_dir_all(person.join("empty")).unwrap();
        fs::write(person.join("main"), "main\n").unwrap();
        fs::write(person.join("work"), "work\n").unwrap();
        let before = tree(&person);
        fs::remove_dir_all(fixture.at("src")).unwrap();
        symlink(&person, fixture.at("src")).unwrap();
        fixture.write("a/b", "");
        symlink(&person, fixture.at("a/inner")).unwrap();
        state(&fixture);

        let mut settled = fixture.settle(Some(&fixture.one)).unwrap();
        fixture.assert_at(&fixture.one);
        let change = settled.caught.remove(0);
        assert!(change.paths.contains(&"src".to_owned()), "{change:?}");
        for link in ["src", "a/inner"] {
            assert_eq!(fs::read_link(change.files.join(link)).unwrap(), person);
        }
        assert_eq!(tree(&person), before);
        assert!(person.join("empty").is_dir());
    }
    fixture.remove().unwrap();
    assert!(person.join("work").exists());
}

#[test]
fn names_that_the_disk_takes_for_one_are_no_change() {
    let fixture = Fixture::empty();
    let names = ["File", "file", "Dir/a", "dir/b", "A/x", "a"];
    fixture.repo.write("other", "other\n").commit("a commit");
    let commit = |text: &str| {
        for name in names {
            // Else they would have the same content.
            fixture.repo.write("blob", format!("{name} {text}\n"));
            let hash = fixture.repo.git(&["hash-object", "-w", "blob"]);
            let entry = format!("100644,{hash},{name}");
            let add = ["update-index", "--add", "--cacheinfo", &entry];
            fixture.repo.git(&add);
        }
        fixture.repo.git(&["commit", "--quiet", "--message", text]);
        fixture.repo.head()
    };
    let (one, two) = (commit("one"), commit("two"));
    // Every file differs, and Git refuses to replace those that are not as in the index.
    for commit in [&one, &two, &one] {
        let settled = fixture.settle(Some(commit)).unwrap();
        assert_eq!(settled, fixture.quiet(commit));
        assert_eq!(fixture.settle(None).unwrap(), fixture.quiet(commit));
        assert_eq!(fixture.changes(), []);
    }
    // Under whichever name the lead changes one, it is found.
    for name in ["file", "Dir/a", "dir/b", "a"] {
        fixture.write(name, "of the lead\n");
        let settled = fixture.settle(None).unwrap();
        assert_eq!(settled.caught[0].paths, [name]);
        let kept = settled.caught[0].files.join(name);
        assert_eq!(read(kept), "of the lead\n");
    }
    fixture.write("Dir/new", "of the lead\n");
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled.caught[0].paths, ["Dir/new"]);
}

/// Two links to one file stand for two names that the disk takes for one, which not every disk does.
#[test]
fn another_name_of_a_file_is_found_after_the_checkout() {
    let fixture = Fixture::at_one();
    fs::remove_file(fixture.at("src/main")).unwrap();
    fs::hard_link(fixture.at("readme"), fixture.at("src/main")).unwrap();
    let copy = fixture.copy();
    let git = copy.git().unwrap();
    let same = look::same_files(&git, &copy.copy()).unwrap();
    assert_eq!(same, ["src/main"]);
}

#[test]
fn only_what_was_no_change_after_the_checkout_is_none_later() {
    let fixture = Fixture::at_one();
    let at = |same_file: &[&str]| State::At {
        commit: fixture.one.clone(),
        same_file: same_file.iter().map(|&name| name.to_owned()).collect(),
    };
    assert_eq!(fixture.record().copy, Some(at(&[])));

    fixture.killed_at(at(&["readme", "src/main"]));
    fixture.write("readme", "another name of it\n");
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));

    fixture.write("new", "of the lead\n");
    let settled = fixture.settle(None).unwrap();
    assert_eq!(settled.caught.len(), 1, "{settled:?}");
    assert_eq!(settled.caught[0].paths, ["new"]);
}

#[test]
fn a_lock_of_the_index_that_cannot_be_removed_is_the_reason_why_nothing_was_compared() {
    let fixture = Fixture::at_one();
    let lock = fixture.of_lead("git/index.lock");
    fs::create_dir(&lock).unwrap();
    let settled = fixture.settle(None).unwrap();
    // Git would say it in another way.
    let begins = format!("could not use {}: ", lock.display());
    let why = settled.caught[0].not_compared.as_ref().unwrap();
    assert!(why.starts_with(&begins), "{why}");
}
