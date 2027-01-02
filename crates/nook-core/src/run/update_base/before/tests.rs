//! Protects `docs/task-model.md#updating-the-base-branch-here`.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Command;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, run_until_stopped, wait_until, write_executable};

use crate::run::update_base::LIMIT;
use crate::run::update_base::record::Name;
use crate::run::update_base::tests::Fixture;
use crate::system::spawn::output;

use super::*;

/// Keeps the `repo` and the `update` as they are now, for [`killed`].
fn keeps(fixture: &Fixture) -> String {
    let home = fixture.home.path().display();
    format!("(cd '{home}' && mkdir kept && cp -Rp repo update kept)")
}

/// As if nook and Git had been killed when the script with [`keeps`] ran.
fn killed(fixture: &Fixture) {
    let (home, kept) = (fixture.home.path(), fixture.home.path().join("kept"));
    fs::remove_dir_all(home.join("repo")).unwrap();
    assert!(!home.join("update").exists());
    for dir in ["repo", "update"] {
        fs::rename(kept.join(dir), home.join(dir)).unwrap();
    }
    for of_git in [
        "hooks/reference-transaction",
        "HEAD.lock",
        "refs/heads/main.lock",
    ] {
        let _ = fs::remove_file(home.join("repo/.git").join(of_git));
    }
}

async fn in_the_middle(fixture: &Fixture) {
    fixture.before_it_moves(&format!("{}; exit 1", keeps(fixture)));
    assert!(fixture.moves(LIMIT).await.is_some());
    killed(fixture);
    assert_eq!(fixture.read("code"), "theirs\n");
}

/// Everything that Git can do to a file.
fn of_each_kind() -> Fixture {
    let ours = |repo: &TestRepo| {
        for file in [
            "deleted/file",
            "becomes-a-file/file",
            "becomes-a-directory",
            "run",
        ] {
            repo.write(file, "ours\n");
        }
        chmod(repo, 0o700);
        symlink("code", repo.path().join("link")).unwrap();
    };
    let fixture = Fixture::with_more(ours, |repo| {
        repo.git(&[
            "rm",
            "-rq",
            "deleted",
            "becomes-a-file",
            "becomes-a-directory",
        ]);
        for file in [
            "becomes-a-file",
            "becomes-a-directory/file",
            "new-dir/a/file",
            "run",
        ] {
            repo.write(file, "theirs\n");
        }
        fs::remove_file(repo.path().join("link")).unwrap();
        symlink("run", repo.path().join("link")).unwrap();
    });
    // Git keeps only whether it can be run.
    chmod(&fixture.repo, 0o700);
    fixture
}

fn chmod(repo: &TestRepo, mode: u32) {
    let run = repo.path().join("run");
    fs::set_permissions(run, fs::Permissions::from_mode(mode)).unwrap();
}

fn is_of_each_kind_as_before(fixture: &Fixture) {
    fixture.is_as_before();
    let repo = fixture.repo.path();
    assert_eq!(fs::read_link(repo.join("link")).unwrap(), Path::new("code"));
    let mode = fs::metadata(repo.join("run")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(!repo.join("new-dir").exists());
}

#[tokio::test]
async fn the_next_nook_puts_back_what_one_that_was_killed_had_changed() {
    let fixture = of_each_kind();
    in_the_middle(&fixture).await;
    // From an earlier try that was killed too.
    let record = Record::read(&fixture.dir()).unwrap().unwrap();
    let beside = format!(".nook-{}-0", record.id);
    fixture.repo.write(&beside, "half");
    assert_eq!(fixture.finish().await, None);
    is_of_each_kind_as_before(&fixture);
    assert_eq!(fixture.finish().await, None);
}

#[tokio::test]
async fn the_commands_in_the_list_put_each_file_back() {
    let fixture = of_each_kind();
    in_the_middle(&fixture).await;
    let list = fixture.dir().join("put-back.txt");
    // Git has made a directory of one, and a file of another.
    for path in ["becomes-a-directory", "becomes-a-file"] {
        let path = fixture.repo.path().join(path);
        let _ = fs::remove_dir_all(&path);
        let _ = fs::remove_file(&path);
    }
    let mut sh = Command::new("sh");
    let output = output(sh.arg(list)).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.finish().await, None);
    fixture.is_as_before();
}

#[tokio::test]
async fn an_update_that_was_complete_stays_when_nook_is_killed_after_it() {
    let fixture = Fixture::new();
    let hook = fixture.repo.path().join(".git/hooks/post-merge");
    write_executable(&hook, &format!("#!/bin/sh\n{}\n", keeps(&fixture)));
    assert_eq!(fixture.moves(LIMIT).await, None);
    killed(&fixture);
    assert_eq!(fixture.finish().await, None);
    assert!(!fixture.dir().exists());
    assert_eq!(
        (fixture.main(), fixture.status()),
        (fixture.to.clone(), String::new())
    );
}

#[tokio::test]
async fn a_git_that_runs_on_after_nook_was_killed_is_stopped_first() {
    let fixture = Fixture::new();
    let (pid, runs) = (fixture.home.path().join("pid"), run_until_stopped());
    let leaves = format!("({runs}) & echo $! > '{}'", pid.display());
    fixture.before_it_moves(&format!("{}; {leaves}; exit 1", keeps(&fixture)));
    assert!(fixture.moves(LIMIT).await.is_some());
    killed(&fixture);
    let pid = fs::read_to_string(pid).unwrap();
    let runs = || {
        let pid = pid
            .trim()
            .parse()
            .ok()
            .and_then(rustix::process::Pid::from_raw);
        rustix::process::test_kill_process(pid.unwrap()).is_ok()
    };
    assert!(runs());
    assert_eq!(fixture.finish().await, None);
    fixture.is_as_before();
    wait_until(LIMIT, || if runs() { Err("it still runs") } else { Ok(()) });
}

/// Nobody can say what belongs to the commit that is there now.
#[tokio::test]
async fn nothing_is_put_back_once_the_branch_is_elsewhere() {
    for (elsewhere, is_solved) in [
        (&["commit", "-q", "--allow-empty", "-m", "mine"][..], false),
        (&["symbolic-ref", "HEAD", "refs/heads/theirs"], true),
        (&["commit", "-qam", "mine"], true),
    ] {
        let fixture = Fixture::new();
        in_the_middle(&fixture).await;
        if !is_solved {
            fixture.repo.git(&["reset", "-q"]);
        }
        fixture.repo.git(elsewhere);
        let left = fixture.finish().await;
        assert_eq!(fixture.read("code"), "theirs\n");
        if is_solved {
            assert_eq!(left, None, "{elsewhere:?}");
            assert!(!fixture.dir().exists());
            continue;
        }
        assert_eq!(left.unwrap().files, ["code", "new"]);
        fixture.repo.write("code", "mine\n");
        assert_eq!(fixture.finish().await.unwrap().files, ["new"]);
        assert!(fixture.dir().join("copies/0").exists());
    }
}

#[tokio::test]
async fn a_new_file_that_somebody_deletes_on_another_branch_is_not_left_by_the_update() {
    let fixture = Fixture::new();
    in_the_middle(&fixture).await;
    let repo = &fixture.repo;
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/theirs"]);
    fs::remove_file(repo.path().join("new")).unwrap();
    assert!(fixture.status().contains("new"), "{}", fixture.status());
    assert_eq!(fixture.finish().await, None);
}

#[tokio::test]
async fn a_directory_that_somebody_makes_in_the_place_of_a_new_file_stays() {
    let fixture = Fixture::new();
    fixture.before_it_moves("rm new; mkdir new; exit 1");
    assert_eq!(fixture.leaves().await.files, ["new"]);
    assert!(fixture.repo.path().join("new").is_dir());
    assert_eq!(fixture.read("code"), "ours\n");
}

#[tokio::test]
async fn a_worktree_that_is_gone_has_nothing_to_put_back() {
    let fixture = Fixture::new();
    fixture.repo.git(&["checkout", "-q", "--detach"]);
    fixture
        .repo
        .git(&["worktree", "add", "-q", "../linked", "main"]);
    fixture.before_it_moves(&format!("{}; exit 1", keeps(&fixture)));
    assert!(fixture.moves(LIMIT).await.is_some());
    killed(&fixture);
    let (linked, away) = (
        fixture.home.path().join("linked"),
        fixture.home.path().join("away"),
    );
    fs::rename(&linked, &away).unwrap();
    let finished = fixture.with(LIMIT, |update, _| update.finish_earlier());
    assert!(finished.await.is_err(), "its disk can come back");
    assert!(fixture.dir().join("copies/0").exists());

    fixture.repo.git(&["worktree", "prune"]);
    assert_eq!(fixture.finish().await, None);
    assert!(!fixture.dir().exists());
}

#[tokio::test]
async fn copies_stay_if_nobody_can_read_what_they_are_of() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.dir().join("copies")).unwrap();
    fs::write(fixture.dir().join("copies/0"), "ours\n").unwrap();
    fs::write(fixture.dir().join("record.json"), "{").unwrap();
    let finished = fixture.with(LIMIT, |update, _| update.finish_earlier());
    let error = finished.await.unwrap_err();
    assert!(error.to_string().contains("record.json"), "{error}");
    assert!(fixture.dir().join("copies/0").exists());
}

/// A filter runs in the middle of it, while Git holds the lock of the index.
#[tokio::test]
async fn a_git_that_is_killed_while_it_writes_leaves_nothing() {
    let fixture = Fixture::new();
    let attributes = fixture.repo.path().join(".git/info/attributes");
    fs::create_dir_all(attributes.parent().unwrap()).unwrap();
    fs::write(attributes, "new filter=kills\n").unwrap();
    let keeps = keeps(&fixture);
    let kills = format!("{keeps}; kill -9 $PPID");
    fixture.repo.git(&["config", "filter.kills.smudge", &kills]);
    let why = fixture.moves(LIMIT).await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    fixture.is_as_before();
    let lock = fixture.repo.path().join(".git/index.lock");
    assert!(!lock.exists());

    // The next nook does not know whether it is that of another Git.
    killed(&fixture);
    let left = fixture.finish().await.unwrap();
    assert_eq!(left.files, [lock.display().to_string()]);
    assert!(lock.exists());
    fs::remove_file(lock).unwrap();
    assert_eq!(fixture.finish().await, None);
    fixture.is_as_before();
}

#[tokio::test]
async fn the_lock_of_somebody_else_stays() {
    let fixture = Fixture::new();
    fixture.repo.write(".git/index.lock", "");
    let why = fixture.moves(LIMIT).await;
    assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
    let lock = fixture.repo.path().join(".git/index.lock");
    assert!(lock.exists());
    fs::remove_file(lock).unwrap();
    fixture.is_as_before();
}

#[tokio::test]
async fn nothing_is_written_through_a_link_that_is_there_only_now() {
    let fixture = Fixture::with_more(
        |repo| {
            repo.write("dir/file", "ours\n");
        },
        |repo| {
            repo.write("dir/file", "theirs\n")
                .write("dir/added", "theirs\n");
        },
    );
    fixture.before_it_moves("mv dir ../elsewhere; ln -s ../elsewhere dir; exit 1");
    let left = fixture.leaves().await;
    assert_eq!(left.files, ["dir/file"]);
    let elsewhere = fixture.home.path().join("elsewhere");
    for file in ["file", "added"] {
        let text = fs::read_to_string(elsewhere.join(file)).unwrap();
        assert_eq!(text, "theirs\n", "{file}");
    }
    assert_eq!(fixture.read("code"), "ours\n");

    let repo = fixture.repo.path();
    fs::remove_file(repo.join("dir")).unwrap();
    assert_eq!(fixture.finish().await, None);
    assert_eq!(fixture.read("dir/file"), "ours\n");
    fixture.is_as_before();
}

/// Needs a normal user, because `root` can write everywhere.
#[tokio::test]
async fn an_error_for_one_file_does_not_keep_the_others_from_being_put_back() {
    let fixture = Fixture::with_more(
        |repo| {
            repo.write("closed/file", "ours\n");
        },
        |repo| {
            repo.write("closed/file", "theirs\n").write("z", "theirs\n");
        },
    );
    fixture.before_it_moves("chmod 555 closed; exit 1");
    let left = fixture.leaves().await;
    assert_eq!(left.files, ["closed/file"]);
    assert_eq!(fixture.read("code"), "ours\n");
    assert!(!fixture.repo.path().join("z").exists());
    assert_eq!(fixture.status(), "M closed/file");
    let copy = fixture.dir().join("copies/0");
    assert!(
        left.command.contains(&copy.display().to_string()),
        "{left:?}"
    );

    let closed = fixture.repo.path().join("closed");
    fs::set_permissions(closed, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fixture.finish().await, None);
    assert_eq!(fixture.read("closed/file"), "ours\n");
    fixture.is_as_before();
}

#[tokio::test]
async fn a_change_of_only_the_permissions_stays_too() {
    let fixture = Fixture::new();
    fixture.before_it_moves("echo ours > code; chmod 755 code; exit 1");
    assert_eq!(fixture.leaves().await.files, ["code"]);
}

#[tokio::test]
async fn files_are_known_as_from_git_also_if_filters_change_them_or_they_are_cut_off() {
    // A file with CRLF in Git, which the filters would not put there like this.
    let crlf = Fixture::with_more(
        |_| {},
        |repo| {
            repo.write("crlf", "a\r\nb\r\n");
        },
    );
    crlf.repo.git(&["config", "core.autocrlf", "input"]);
    crlf.before_it_moves("exit 1");
    assert!(matches!(
        crlf.moves(LIMIT).await,
        Some(WhyNotUpdated::Git { .. })
    ));
    crlf.is_as_before();

    let link = Fixture::with_more(
        |_| {},
        |repo| symlink("a", repo.path().join("link")).unwrap(),
    );
    link.repo.git(&["config", "core.symlinks", "false"]);
    link.before_it_moves("exit 1");
    assert!(matches!(
        link.moves(LIMIT).await,
        Some(WhyNotUpdated::Git { .. })
    ));
    link.is_as_before();

    let more = "cat; head -c 8 /dev/urandom | od -A n -t x1";
    for (smudge, clean, then) in [
        ("tr a-z A-Z", "cat", "printf THE > text"),
        // Another one each time.
        (more, "head -n 1", ""),
    ] {
        let fixture = Fixture::with_more(
            |repo| {
                repo.write(".gitattributes", "text filter=it\n");
            },
            |repo| {
                repo.write("text", "theirs\n");
            },
        );
        fixture.repo.git(&["config", "filter.it.smudge", smudge]);
        fixture.repo.git(&["config", "filter.it.clean", clean]);
        fixture.before_it_moves(&format!("{then}\nexit 1"));
        let why = fixture.moves(LIMIT).await;
        assert!(matches!(why, Some(WhyNotUpdated::Git { .. })), "{why:?}");
        fixture.is_as_before();
    }
}

#[tokio::test]
async fn a_filter_that_hangs_does_not_keep_the_update_from_ending() {
    let fixture = Fixture::with_more(
        |repo| {
            repo.write(".gitattributes", "text filter=it\n");
        },
        |repo| {
            repo.write("text", "theirs\n");
        },
    );
    fixture
        .repo
        .git(&["config", "filter.it.smudge", "tr a-z A-Z"]);
    let hangs = run_until_stopped();
    fixture.repo.git(&["config", "filter.it.clean", &hangs]);
    fixture.before_it_moves("exit 1");
    let why = fixture.moves(Duration::from_secs(2)).await;
    let Some(WhyNotUpdated::Unfinished { left, .. }) = why else {
        panic!("{why:?}");
    };
    assert_eq!(left.files, ["text"]);
    assert_eq!(fixture.read("code"), "ours\n");
}

#[tokio::test]
async fn an_orig_head_that_is_not_from_the_update_stays() {
    let fixture = Fixture::new();
    let to = fixture.to.clone();
    fixture.before_it_moves(&format!("echo {to} > .git/ORIG_HEAD; exit 1"));
    assert!(fixture.moves(LIMIT).await.is_some());
    fixture.is_as_before();
    assert_eq!(fixture.repo.git(&["rev-parse", "ORIG_HEAD"]), to);
}

#[test]
fn a_path_that_is_not_utf_8_is_written_down_as_it_is() {
    for bytes in [&b"a \xff"[..], b"text"] {
        let name: Name = Path::new(OsStr::from_bytes(bytes)).into();
        let json = serde_json::to_string(&name).unwrap();
        assert_eq!(serde_json::from_str::<Name>(&json).unwrap(), name);
    }
}

/// Somebody can write the file while nook copies the old one beside it.
#[tokio::test]
async fn a_file_that_changes_right_before_the_rename_stays_and_nothing_is_left_beside_it() {
    let fixture = Fixture::new();
    in_the_middle(&fixture).await;
    let dir = fixture.dir();
    let restore = Restore {
        record: &Record::read(&dir).unwrap().unwrap(),
        dir: &dir,
        environment: &Environment::from_iter::<[(String, String); 0]>([]),
        end: Instant::now(),
        was_killed: false,
    };
    let files = &restore.record.files;
    let code = files.iter().position(|it| &*it.path == Path::new("code"));
    let place = restore.place().unwrap();
    // No other file is the one that was seen.
    assert!(!restore.put_back(&place, code.unwrap(), None).unwrap());
    assert_eq!(fixture.read("code"), "theirs\n");
    assert!(!fixture.status().contains(".nook-"), "{}", fixture.status());
}

#[test]
fn an_index_that_is_missing_is_no_error_and_one_that_cannot_be_read_is() {
    let home = TempHome::new();
    let (index, copied) = (home.path().join("index"), home.path().join("copied"));
    assert!(keep_index(&index, &copied).unwrap().is_none());
    fs::write(&index, "").unwrap();
    let error = keep_index(&index.join("index"), &copied).err().unwrap();
    assert!(error.to_string().contains("index/index"), "{error}");
    assert!(!copied.exists());
}
