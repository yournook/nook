//! An update that nobody has finished, because the daemon was killed. Here, Git runs as in an update,
//! and then nothing of nook does.

use crate::repository::git::STARTS;
use crate::system::paths::is_there;

use super::*;

const KILLS_GIT: &str = "kill -9 $PPID; exit 1";

impl Fixture {
    /// The `script` runs once Git has written the files.
    async fn interrupted(&self, script: &str) {
        self.before_it_moves(script);
        let place = self.repo.path().to_owned();
        let begins = self.works(LIMIT, move |update, to| {
            let from = resolve_branch(update.repo, "main").unwrap();
            let mut before = Before::look(&place, "main", (&from, to)).unwrap();
            before.keep(Dir(update.dir)).unwrap();
            update.merge_with_git(&place, to).unwrap();
        });
        begins.await;
        fs::remove_file(self.path(".git/hooks/reference-transaction")).unwrap();
    }

    async fn finish(&self) -> Earlier {
        let finish = self.works(LIMIT, |update, _| finish(update.dir, update.environment));
        finish.await.unwrap()
    }

    #[track_caller]
    fn left(&self) -> Vec<String> {
        let left = left(&self.dir()).unwrap();
        let files = left.into_iter().flat_map(|left| left.files);
        files.map(|file| file.path).collect()
    }

    async fn is_finished(&self) {
        assert_eq!(self.finish().await, Earlier::Done);
        self.assert_as_before();
        assert!(!self.path(".git/refs/heads/main.lock").exists());
        assert_eq!(self.moves(LIMIT).await, None, "nothing is in the way");
        assert_eq!(
            (self.main(), self.status()),
            (self.to.clone(), String::new())
        );
    }
}

#[tokio::test]
async fn the_files_of_an_update_that_was_interrupted_are_put_back() {
    for script in ["exit 1", KILLS_GIT] {
        let fixture = Fixture::with(
            "mkdir dir; echo ours > dir/file; echo ours > gone; ln -s code link",
            "echo theirs > dir/file; rm gone link; echo theirs > link; mkdir a; echo theirs > a/b; \
             echo theirs > code",
        );
        fixture.interrupted(script).await;
        assert_eq!(fixture.left(), ["a/b", "code", "dir/file", "gone", "link"]);
        fixture.is_finished().await;
    }
}

/// Git had deleted one file, made a directory, written a part of another file, and had the index for
/// itself. A nook that was killed too has left a file beside one.
#[tokio::test]
async fn the_files_of_a_git_that_was_killed_while_it_wrote_are_put_back() {
    let fixture = Fixture::with(
        "echo ours > gone",
        "mkdir dir; echo theirs > dir/new; echo theirs > gone",
    );
    let index = fixture.path(".git/index");
    fs::copy(&index, fixture.home.path().join("index")).unwrap();
    fixture.interrupted(KILLS_GIT).await;
    fs::rename(fixture.home.path().join("index"), &index).unwrap();
    fs::write(fixture.path(".git/index.lock"), "").unwrap();
    fs::remove_file(fixture.path("dir/new")).unwrap();
    fs::remove_file(fixture.path("gone")).unwrap();
    fs::write(fixture.path(".nook-puts-back-1"), "ou").unwrap();
    // The clock of a disk goes on in steps, so this one is not older than the lock.
    fixture.repo.write("gone", "the");
    fixture.is_finished().await;
    assert!(fixture.path("dir/new").exists());
}

/// The lock of a program of the person is newer than the last file of Git, and has something else.
#[tokio::test]
async fn the_index_stays_as_long_as_somebody_else_has_its_lock() {
    let fixture = Fixture::new();
    fixture.interrupted("exit 1").await;
    let lock = fixture.path(".git/index.lock");
    let write_lock = |text: &[u8]| {
        fs::write(&lock, text).unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(later)
            .unwrap();
    };
    write_lock(b"");
    let index = fixture.path(".git/index").display().to_string();
    for of_others in [&b""[..], b"DIRC of somebody else"] {
        write_lock(of_others);
        let Earlier::Left(left) = fixture.finish().await else {
            panic!("the index cannot be put back");
        };
        let files: Vec<_> = left.files.iter().map(|file| &*file.path).collect();
        assert_eq!(files, ["code", "new", &index]);
        assert!(lock.exists());
        assert_eq!(fixture.read("code"), "theirs\n", "it belongs together");
    }

    // This one is from a nook that was killed while it wrote the index.
    let copy = fs::read(fixture.dir().join("copies/index")).unwrap();
    write_lock(&copy[..copy.len() / 2]);
    fixture.is_finished().await;
}

/// The files are as before, but not the index, and the person can copy that command too.
#[tokio::test]
async fn an_index_that_is_left_is_named_until_it_is_put_back() {
    let fixture = Fixture::with("true", "echo theirs > code");
    fixture.interrupted("exit 1").await;
    fs::write(fixture.path(".git/index.lock"), "of somebody else").unwrap();
    fixture.repo.write("code", "ours\n");
    let Earlier::Left(left) = fixture.finish().await else {
        panic!("the index cannot be put back");
    };
    let [index] = &left.files[..] else {
        panic!("{left:?}");
    };
    assert_eq!(
        fixture.left(),
        std::slice::from_ref(&index.path),
        "the next daemon knows it"
    );
    fs::remove_file(fixture.path(".git/index.lock")).unwrap();
    let mut shell = Command::new("/bin/sh");
    let ran = shell.args(["-c", index.back.as_ref().unwrap()]);
    assert!(crate::system::spawn::output(ran).unwrap().status.success());
    assert_eq!(fixture.left(), Vec::<String>::new());
    fixture.assert_as_before();
}

/// Only who has moved the branch to this commit can have made it.
#[tokio::test]
async fn the_lock_of_a_branch_stays_if_somebody_else_has_it() {
    let fixture = Fixture::new();
    fixture.interrupted("exit 1").await;
    let locks = ["refs/heads/main.lock", "HEAD.lock"].map(|lock| fixture.path(".git").join(lock));
    fs::write(&locks[0], format!("{}\n", fixture.from)).unwrap();
    fs::write(&locks[1], "").unwrap();
    assert_eq!(fixture.finish().await, Earlier::Done);
    assert!(locks.iter().all(|lock| is_there(lock).unwrap()));

    let fixture = Fixture::new();
    fixture.interrupted(KILLS_GIT).await;
    let head = fixture.path(".git/HEAD.lock");
    assert!(head.exists());
    fs::write(&head, "ref: refs/heads/other").unwrap();
    assert_eq!(fixture.finish().await, Earlier::Done);
    assert!(head.exists());
    assert!(!fixture.path(".git/refs/heads/main.lock").exists());
}

#[tokio::test]
async fn nothing_is_put_back_while_git_still_runs() {
    let fixture = Fixture::new();
    fixture.interrupted("exit 1").await;
    let git = File::open(fixture.dir().join("said")).unwrap();
    git.lock().unwrap();
    assert_eq!(fixture.finish().await, Earlier::StillRuns);
    assert_eq!(fixture.left(), ["code", "new"]);
    let why = fixture.moves(LIMIT).await;
    assert_eq!(why, Some(WhyNotUpdated::StillRuns));
    assert_eq!(fixture.read("code"), "theirs\n");

    // It has written nothing yet, so nothing is left, but it can still do so.
    fixture.repo.git(&["reset", "-q", "--hard"]);
    fs::remove_file(fixture.path("new")).ok();
    assert_eq!(fixture.left(), Vec::<String>::new());
    assert!(fixture.dir().exists());
    drop(git);
    assert_eq!(fixture.left(), Vec::<String>::new());
    assert!(!fixture.dir().exists());
}

/// Git inherits the lock that says so, and everything that it starts.
#[tokio::test]
async fn an_update_that_runs_says_so_to_the_next_daemon() {
    let fixture = Fixture::new();
    let said = fixture.dir().join("said");
    fixture.before_it_moves(&format!(
        "flock -n '{}' true && : > ../is-free; exit 1",
        said.display()
    ));
    fixture.moves(LIMIT).await.unwrap();
    assert!(!fixture.home.path().join("is-free").exists());
}

/// What Git changed is theirs then.
#[tokio::test]
async fn what_the_person_has_gone_on_with_stays() {
    for goes_on in [
        &["commit", "-q", "-a", "-m", "mine"][..],
        &["checkout", "-q", "-b", "mine"],
        &["update-ref", "refs/heads/main", "theirs"],
    ] {
        for looks_only in [false, true] {
            let fixture = Fixture::new();
            fixture.interrupted("exit 1").await;
            fixture.repo.git(goes_on);
            if looks_only {
                assert_eq!(fixture.left(), Vec::<String>::new());
            } else {
                assert_eq!(fixture.finish().await, Earlier::Done);
            }
            assert_eq!(fixture.read("code"), "theirs\n", "{goes_on:?}");
            assert!(!fixture.dir().exists());
        }
    }
}

#[tokio::test]
async fn the_copies_stay_until_the_person_has_solved_what_is_left() {
    let fixture = Fixture::with(
        "echo ours > run; chmod 755 run",
        "echo theirs > run; echo theirs > code",
    );
    fixture.before_it_moves("echo mine > run; exit 1");
    let why = fixture.moves(LIMIT).await;
    assert_eq!(left_by(why).1, ["run"]);
    assert_eq!(fixture.read("code"), "ours\n");
    for _ in 0..2 {
        // The next update does not begin, and deletes no copies.
        let (said, files) = left_by(fixture.moves(LIMIT).await);
        assert_eq!((said, files), (None, vec!["run".to_owned()]));
        assert_eq!(fixture.left(), ["run"]);
    }

    let began = STARTS.get();
    assert_eq!(fixture.left(), ["run"]);
    assert_eq!(STARTS.get(), began, "no Git runs again and again");

    fixture.repo.write("run", "ours\n");
    fs::set_permissions(fixture.path("run"), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(fixture.left(), ["run"], "it is not executable");
    fs::set_permissions(fixture.path("run"), Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fixture.left(), Vec::<String>::new());
    fixture.assert_as_before();
}

#[tokio::test]
async fn a_worktree_that_is_gone_is_settled() {
    let fixture = Fixture::new();
    fixture.repo.git(&["checkout", "-q", "theirs"]);
    let other = fixture.home.path().join("other");
    let add = ["worktree", "add", "-q", other.to_str().unwrap(), "main"];
    fixture.repo.git(&add);
    fixture.before_it_moves("echo mine > code; exit 1");
    let why = fixture.moves(LIMIT).await;
    assert_eq!(left_by(why).1, ["code"]);
    fs::remove_dir_all(other).unwrap();
    assert_eq!(fixture.left(), Vec::<String>::new());
    assert!(!fixture.dir().exists());
}

/// It was killed before the record, which comes last, or has written one that nobody can read.
#[tokio::test]
async fn without_a_record_nothing_was_changed() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.dir().join("copies")).unwrap();
    assert_eq!(fixture.left(), Vec::<String>::new());
    assert_eq!(fixture.finish().await, Earlier::Done);
    assert!(!fixture.dir().exists());

    fixture.interrupted("exit 1").await;
    fs::write(fixture.dir().join("record.json"), "{}").unwrap();
    left(&fixture.dir()).unwrap_err();
    let moves = fixture.works(LIMIT, |update, to| move_to(update, "main", to));
    let error = moves.await.unwrap_err().to_string();
    assert!(error.contains("record.json"), "{error}");
    assert!(fixture.dir().join("copies").exists());
}

/// The file with its lock cannot be opened at first. Without that file, Git has not started.
#[tokio::test]
async fn nothing_is_put_back_unless_it_is_known_that_git_has_ended() {
    let fixture = Fixture::new();
    fixture.interrupted("exit 1").await;
    let said = Dir(&fixture.dir()).said();
    fs::remove_file(&said).unwrap();
    std::os::unix::fs::symlink(&said, &said).unwrap();
    let finish = fixture.works(LIMIT, |update, _| finish(update.dir, update.environment));
    let error = finish.await.unwrap_err().to_string();
    assert!(error.contains(&said.display().to_string()), "{error}");
    assert_eq!(fixture.read("code"), "theirs\n");

    fs::remove_file(&said).unwrap();
    fixture.is_finished().await;
}

/// Not every disk takes such a name.
#[test]
fn a_path_that_is_no_text_is_recorded_as_it_is() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let path = Path::new(OsStr::from_bytes(b"a\xff/b")).to_owned();
    let raw = raw::Raw::from(path.clone());
    let json = serde_json::to_string(&raw).unwrap();
    let again: raw::Raw = serde_json::from_str(&json).unwrap();
    assert_eq!(*again, *path);
}
