//! What nook puts back after Git has failed, and what it leaves alone.

use std::os::unix::fs::symlink;

use super::*;

/// A hook refuses after Git has written everything.
const REFUSES: &str = "exit 1";

impl Fixture {
    /// The `script` runs before the hook refuses.
    async fn refuses_after(&self, script: &str) -> Option<WhyNotUpdated> {
        self.before_it_moves(&format!("{script}\n{REFUSES}"));
        self.moves(LIMIT).await
    }

    fn shared(&self) -> String {
        fs::read_to_string(self.home.path().join("shared/file")).unwrap()
    }
}

/// Git refuses because of the link. What it leads to is outside of the clone.
#[tokio::test]
async fn nothing_behind_a_link_is_changed() {
    let adds = "rm -rf dir; mkdir dir; echo theirs > dir/file; git add -f dir; echo theirs > code";
    for (ours, makes_link) in [
        ("ln -s ../shared dir", false),
        ("true", true),
        ("echo dir > .gitignore", true),
    ] {
        let fixture = Fixture::with(ours, adds);
        let shared = fixture.home.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::write(shared.join("file"), "mine\n").unwrap();
        if makes_link {
            symlink("../shared", fixture.path("dir")).unwrap();
        }
        fixture.repo.write("code", "mine\n");
        let why = fixture.moves(LIMIT).await;
        assert!(
            matches!(why, Some(WhyNotUpdated::InTheWay { .. })),
            "{why:?}"
        );
        assert_eq!(fixture.shared(), "mine\n", "{ours}");
        assert_eq!(fixture.read("code"), "mine\n");
        assert!(!fixture.dir().exists());
    }
}

/// Somebody replaces a directory with a link while Git works.
#[tokio::test]
async fn nothing_is_written_or_deleted_through_a_link_that_is_new() {
    let fixture = Fixture::with(
        "mkdir dir; echo ours > dir/file",
        "echo theirs > dir/file; echo theirs > dir/new; echo theirs > code",
    );
    let shared = fixture.home.path().join("shared");
    fs::create_dir(&shared).unwrap();
    for file in ["file", "new"] {
        fs::write(shared.join(file), "theirs\n").unwrap();
    }
    let why = fixture
        .refuses_after("rm -r dir; ln -s ../shared dir")
        .await;
    assert_eq!(left_by(why).1, ["dir/file"]);
    assert_eq!(fixture.shared(), "theirs\n");
    assert!(shared.join("new").exists());
    assert_eq!(fixture.read("code"), "ours\n");
}

/// Git then says that they have another content than it has written.
#[tokio::test]
async fn files_that_git_reads_otherwise_than_it_wrote_them_are_put_back() {
    let line_ends = (
        "printf 'ours\\r\\n' > crlf; git -c core.autocrlf=false add crlf; \
         git commit -q -m crlf; echo '* text=auto' > .gitattributes",
        "printf 'theirs\\r\\n' > crlf; \
         git update-index --cacheinfo 100644,$(git hash-object -w --no-filters crlf),crlf; \
         git commit -q -m crlf; git checkout -q -- crlf",
    );
    let filter = (
        "git config filter.up.smudge 'tr t T'; git config filter.up.clean cat; \
         echo 'crlf filter=up' > .gitattributes; echo ours > crlf",
        "echo theirs > crlf",
    );
    for (ours, theirs) in [line_ends, filter] {
        let fixture = Fixture::with(ours, theirs);
        fixture
            .repo
            .git(&["checkout", "-q", "theirs", "--", "crlf"]);
        let new = fixture.read("crlf");
        fixture.repo.git(&["reset", "-q", "--hard"]);
        let before = fixture.read("crlf");
        let saves = format!("cp crlf '{}'", fixture.home.path().join("seen").display());

        let why = fixture.refuses_after(&saves).await;

        let seen = fs::read_to_string(fixture.home.path().join("seen")).unwrap();
        assert_eq!(seen, new, "Git had written it");
        assert_ne!(before, new);
        assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
        assert_eq!(fixture.read("crlf"), before);
        assert!(!fixture.dir().exists());
    }
}

/// Git reads them from the new commit, and here they are not in the worktree at the end.
#[tokio::test]
async fn the_attributes_of_the_new_commit_say_how_git_has_written_a_file() {
    let fixture = Fixture::with(
        "printf 'ours\\n' > text",
        "echo '* text eol=crlf' > .gitattributes; echo theirs > text",
    );
    let why = fixture.refuses_after("rm .gitattributes").await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    fixture.assert_as_before();
}

/// As on a full disk, or if somebody kills Git while it writes.
#[tokio::test]
async fn a_file_that_ends_early_is_from_git() {
    for cut in ["printf the > code", ": > code"] {
        let fixture = Fixture::new();
        let why = fixture.refuses_after(cut).await;
        assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
        fixture.assert_as_before();
    }
    let fixture = Fixture::new();
    let why = fixture.refuses_after("echo theirs, and mine > code").await;
    assert_eq!(left_by(why).1, ["code"], "Git has written less");
}

#[tokio::test]
async fn what_somebody_makes_at_the_place_of_a_deleted_file_stays() {
    let fixture = Fixture::with("echo ours > gone", "rm gone");
    let why = fixture.refuses_after(": > gone").await;
    assert_eq!(left_by(why).1, ["gone"]);
    assert_eq!(fixture.read("gone"), "");
}

#[tokio::test]
async fn an_empty_directory_of_the_person_stays() {
    let fixture = Fixture::with("true", "mkdir -p a/b c; : > a/b/new; : > c/new");
    fs::create_dir(fixture.path("a")).unwrap();
    let why = fixture.refuses_after("true").await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    fixture.assert_as_before();
    let is_there = ["a", "a/b", "c"].map(|dir| fixture.path(dir).exists());
    assert_eq!(is_there, [true, false, false]);
}

#[tokio::test]
async fn without_a_reason_of_git_the_first_line_says_why() {
    let fixture = Fixture::new();
    let says = "echo >&2; echo 'ask me first.' >&2; echo 'or not' >&2; kill -9 $PPID";
    let said = "ask me first".to_owned();
    let why = fixture.refuses_after(says).await;
    assert_eq!(why, Some(WhyNotUpdated::Git { said }));
}

/// Git makes an empty directory for it.
#[tokio::test]
async fn the_directory_of_a_new_submodule_goes_again() {
    let fixture = Fixture::with(
        "true",
        "mkdir sub; git update-index --add --cacheinfo 160000,$(git rev-parse HEAD),sub",
    );
    let seen = fixture.home.path().join("seen");
    let why = fixture
        .refuses_after(&format!("ls -d sub > '{}'", seen.display()))
        .await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    assert_eq!(fs::read_to_string(seen).unwrap(), "sub\n");
    assert!(!fixture.path("sub").exists());
    fixture.assert_as_before();
}

/// Here, two of the copies are not there anymore or not whole.
#[tokio::test]
async fn one_file_that_cannot_be_put_back_does_not_keep_the_others() {
    let fixture = Fixture::with(
        "for it in a b c d; do echo ours > $it; done",
        "for it in a b c d new; do echo theirs > $it; done",
    );
    let copies = fixture.dir().join("copies");
    let breaks = format!("rm '{0}/0'; printf o > '{0}/2'", copies.display());
    let why = fixture.refuses_after(&breaks).await;
    assert_eq!(left_by(why).1, ["a", "c"]);
    let now = ["a", "b", "c", "d"].map(|file| fixture.read(file));
    assert_eq!(now, ["theirs\n", "ours\n", "theirs\n", "ours\n"]);
    assert!(!fixture.path("new").exists());
    assert!(copies.join("1").exists(), "the copies stay");
}

/// The person can copy the command, whatever the file is called and whatever is there now.
#[tokio::test]
async fn the_command_that_is_named_brings_a_file_back() {
    let name = "it's here; $(id)";
    let ours = format!(
        "mkdir dir; echo ours > \"$(printf '%s' 'dir/it'\\''s here; $(id)')\"; \
         ln -s code link; echo ours > x; chmod 755 x; test -e \"dir/{}\"",
        name.replace('$', "\\$")
    );
    let theirs = "for it in dir/*; do echo theirs > \"$it\"; done; rm link; echo theirs > link; \
                  echo theirs > x; echo theirs > new";
    let outside = "mkdir ../outside; echo outside > ../outside/x; echo outside > ../outside/link";
    for (changes, is_left) in [
        (
            "for it in dir/*; do echo mine > \"$it\"; done; echo mine > link; echo mine > x",
            3,
        ),
        (
            "rm -r dir; echo mine > dir; rm link; mkdir link; rm x; mkdir x",
            3,
        ),
        (
            "rm -r dir link x; ln -s ../outside dir; ln -s ../outside/link link; ln -s ../outside/x x",
            3,
        ),
        (
            "rm -r dir; mkdir dir; echo mine > dir/it\\'s\\ here\\;\\ \\$\\(id\\); echo mine > new",
            2,
        ),
    ] {
        let fixture = Fixture::with(&ours, theirs);
        let why = fixture
            .refuses_after(&format!("{outside}\n{changes}"))
            .await;
        let Some(WhyNotUpdated::Unfinished { left, .. }) = why else {
            panic!("{why:?}");
        };
        assert_eq!(left.files.len(), is_left, "{left:?}");
        for file in &left.files {
            let Some(back) = &file.back else {
                assert_eq!(file.path, "new", "only this one was not there");
                continue;
            };
            let mut shell = Command::new("/bin/sh");
            // Not in the clone, because the person can be anywhere.
            let ran = shell.args(["-c", back]).current_dir(fixture.home.path());
            let ran = crate::system::spawn::output(ran).unwrap();
            assert!(ran.status.success(), "{back}: {ran:?}");
        }
        assert_eq!(fixture.read(&format!("dir/{name}")), "ours\n");
        assert_eq!(
            fs::read_link(fixture.path("link")).unwrap(),
            Path::new("code")
        );
        assert_eq!(fixture.repo.git(&["diff", "--name-only"]), "");
        let outside = ["x", "link"].map(|it| fixture.home.path().join("outside").join(it));
        for file in outside {
            assert_eq!(fs::read_to_string(file).unwrap(), "outside\n");
        }
    }
}

#[test]
fn no_command_has_a_path_that_nobody_can_copy() {
    assert_eq!(word(Path::new("a b ")).unwrap(), "'a b '");
    for path in ["a\nb", "a\u{1b}b", "a\u{202e}b"] {
        assert_eq!(word(Path::new(path)), None);
    }
}

#[tokio::test]
async fn an_update_that_does_not_fit_on_the_disk_does_not_begin() {
    // 5 bytes each: `code` here, and `code` and `new` there.
    let theirs = "echo more > code; echo more > new";
    let sizes = Fixture::with("true", theirs);
    let index = fs::metadata(sizes.path(".git/index")).unwrap().len();
    for (kept_elsewhere, free, other, is_full) in [
        (false, 15 + index, 0, None),
        (false, 14 + index, 0, Some("update")),
        (true, 10, 5 + index, None),
        (true, 9, 5 + index, Some("repo")),
        (true, 10, 4 + index, Some("update")),
    ] {
        let fixture = Fixture::with("true", theirs);
        let fake = Fake::new();
        fake.says().free = free;
        if kept_elsewhere {
            fake.says().others = vec![(7, fixture.dir(), other)];
        }
        fixture.room.measure_with(fake);
        let why = fixture.moves(LIMIT).await;
        let Some(is_full) = is_full else {
            assert_eq!(why, None);
            continue;
        };
        let Some(WhyNotUpdated::NoRoom { needs, free, place }) = why else {
            panic!("{why:?}");
        };
        assert_eq!(needs, free + 1);
        assert_eq!(Path::new(&place), fixture.home.path().join(is_full));
        fixture.assert_as_before();
    }
}

/// Git has no such files, so it refuses, and nothing of them is copied.
#[tokio::test]
async fn something_that_is_no_file_stays() {
    let fixture = Fixture::new();
    let mut makes = Command::new("mkfifo");
    let made = crate::system::spawn::output(makes.arg(fixture.path("new")));
    assert!(made.unwrap().status.success());
    let why = fixture.moves(LIMIT).await;
    assert!(
        matches!(why, Some(WhyNotUpdated::InTheWay { .. })),
        "{why:?}"
    );
    fixture.repo.git(&["clean", "-q", "-n"]);
    assert!(fixture.path("new").exists());
    assert!(!fixture.dir().exists());
}
