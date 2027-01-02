//! Protects `docs/task-model.md#updating-the-base-branch-here`.

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nook_protocol::base::{BaseRefusal, BaseUpdated, WhyNotUpdated};
use nook_test_support::{git, wait_until_exists, write_executable};

use crate::records::task::TaskId;
use crate::service::scheduler::base::fixture::OnGitHub;
use crate::service::scheduler::fixture::until;

/// Every file of the person, and what Git keeps of their work.
#[derive(Debug, PartialEq, Eq)]
struct Kept {
    files: BTreeMap<PathBuf, Vec<u8>>,
    git: [String; 4],
}

fn files_of(dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let path = entry.path();
        if entry.file_name() == ".git" {
        } else if path.is_dir() {
            files_of(&path, files);
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
}

fn kept(on: &OnGitHub) -> Kept {
    let repo = on.app.repo.path();
    let mut files = BTreeMap::new();
    files_of(repo, &mut files);
    let git = [
        &["stash", "list"][..],
        &["diff", "--cached"],
        &["status", "--porcelain", "--ignored"],
        &["rev-parse", "HEAD", "main"],
    ];
    Kept {
        files,
        git: git.map(|args| on.app.repo.git(args)),
    }
}

/// Returns why the branch stays. Nothing has changed then.
async fn refused(on: &OnGitHub) -> WhyNotUpdated {
    let before = kept(on);
    let BaseRefusal { branch, why } = on.update().await.unwrap_err();
    assert_eq!(kept(on), before, "{why:?}");
    assert_eq!(branch, "main");
    why
}

async fn updated(on: &OnGitHub) -> BaseUpdated {
    let updated = on.update().await.unwrap();
    assert_eq!(on.main(), updated.to);
    updated
}

#[tokio::test]
async fn a_branch_that_is_checked_out_gets_the_files_and_the_hooks_of_the_person_run() {
    let on = OnGitHub::new();
    let from = on.main();
    on.others_push("code", "theirs\n");
    let to = on.others_push("new", "theirs\n");
    let repo = on.app.repo.path();
    write_executable(
        &repo.join(".git/hooks/post-merge"),
        "#!/bin/sh\necho ran > .git/hook-ran\n",
    );
    let expected = BaseUpdated {
        branch: "main".to_owned(),
        from,
        to: to.clone(),
        commits: 2,
    };
    assert_eq!(updated(&on).await, expected);
    assert_eq!(fs::read_to_string(repo.join("code")).unwrap(), "theirs\n");
    assert_eq!(fs::read_to_string(repo.join("new")).unwrap(), "theirs\n");
    assert_eq!(on.app.repo.git(&["status", "--porcelain"]), "");
    assert!(repo.join(".git/hook-ran").exists());

    let again = updated(&on).await;
    assert_eq!((again.from, again.to, again.commits), (to.clone(), to, 0));
}

#[tokio::test]
async fn a_branch_that_is_checked_out_nowhere_moves_and_no_file_changes() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    on.app.repo.git(&["checkout", "-q", "-b", "mine"]);
    on.app.repo.write("code", "mine\n");
    let before = kept(&on).files;
    assert_eq!(updated(&on).await.commits, 1);
    assert_eq!(kept(&on).files, before);
    assert_eq!(on.app.repo.git(&["branch", "--show-current"]), "mine");
}

#[tokio::test]
async fn commits_of_the_person_keep_the_branch_where_it_is() {
    for theirs in [false, true] {
        let on = OnGitHub::new();
        if theirs {
            on.others_push("code", "theirs\n");
        }
        on.app.repo.write("mine", "").commit("one");
        on.app.repo.write("mine", "2").commit("two");
        assert_eq!(refused(&on).await, WhyNotUpdated::OwnCommits { count: 2 });
    }
}

#[tokio::test]
async fn a_file_of_the_person_in_the_way_is_named_and_stays() {
    type Change = fn(&OnGitHub);
    let changes: [Change; 5] = [
        |on| {
            on.app.repo.write("code", "mine\n");
        },
        |on| {
            on.app.repo.write("code", "mine\n");
            on.app.repo.git(&["add", "code"]);
        },
        // Git would put it aside and bring it back.
        |on| {
            on.app.repo.write("code", "mine\n");
            on.app.repo.git(&["config", "merge.autoStash", "true"]);
        },
        |on| {
            on.app.repo.write("code", "mine\n");
            let options = ["config", "branch.main.mergeOptions", "--autostash --squash"];
            on.app.repo.git(&options);
        },
        |on| {
            on.app
                .repo
                .git(&["update-index", "--assume-unchanged", "code"]);
            on.app.repo.write("code", "mine\n");
        },
    ];
    for change in changes {
        let on = OnGitHub::new();
        on.others_push("code", "theirs\n");
        change(&on);
        let files = vec!["code".to_owned()];
        assert_eq!(refused(&on).await, WhyNotUpdated::InTheWay { files });
    }
}

#[tokio::test]
async fn a_file_that_git_does_not_track_stays_also_if_it_is_ignored() {
    for is_ignored in [false, true] {
        let on = OnGitHub::new();
        on.others_push(".env", "theirs\n");
        on.app.repo.write(".env", "mine\n");
        if is_ignored {
            let exclude = on.app.repo.path().join(".git/info/exclude");
            fs::create_dir_all(exclude.parent().unwrap()).unwrap();
            fs::write(exclude, ".env\n").unwrap();
        }
        let files = vec![".env".to_owned()];
        assert_eq!(refused(&on).await, WhyNotUpdated::InTheWay { files });
    }
}

#[tokio::test]
async fn work_of_the_person_that_is_not_in_the_way_stays() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    on.app.repo.write("staged", "mine\n");
    on.app.repo.git(&["add", "staged"]);
    on.app.repo.write("nook.toml", "# being written\n");
    on.app.repo.write("untracked", "mine\n");
    updated(&on).await;
    let status = on.app.repo.git(&["status", "--porcelain"]);
    assert_eq!(status, "M nook.toml\nA  staged\n?? untracked");
    assert_eq!(on.app.repo.git(&["stash", "list"]), "");
}

#[tokio::test]
async fn a_rebase_that_goes_on_is_left_alone() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let repo = &on.app.repo;
    repo.git(&["checkout", "-q", "-b", "mine"]);
    repo.write("other", "").commit("one");
    repo.git(&["checkout", "-q", "main"]);
    let stops = [
        "-c",
        "sequence.editor=echo break >",
        "rebase",
        "-q",
        "-i",
        "--root",
    ];
    repo.git(&stops);
    assert!(repo.path().join(".git/rebase-merge").exists());
    let why = refused(&on).await;
    assert!(
        matches!(&why, WhyNotUpdated::Git { said } if said.contains("main")),
        "{why:?}"
    );
}

#[tokio::test]
async fn the_worktree_of_a_task_is_not_changed() {
    let on = OnGitHub::new();
    let task = on.app.run("echo mine > added").await;
    on.others_push("code", "theirs\n");
    on.app.repo.git(&["checkout", "-q", "--detach"]);
    git(&task.worktree, &["checkout", "-q", "main"]);
    let task = TaskId::new(1).unwrap();
    assert_eq!(refused(&on).await, WhyNotUpdated::UsedByTask { task });
}

/// Nobody is in the way of an update that has nothing to do.
#[tokio::test]
async fn a_branch_that_is_as_on_github_is_no_reason_to_refuse() {
    let on = OnGitHub::new();
    let task = on.app.run("echo mine > added").await;
    on.others_push("code", "theirs\n");
    assert_eq!(updated(&on).await.commits, 1);
    on.app.repo.git(&["checkout", "-q", "--detach"]);
    git(&task.worktree, &["checkout", "-q", "main"]);
    assert_eq!(updated(&on).await.commits, 0);
}

#[tokio::test]
async fn without_an_answer_of_github_nothing_changes() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    on.is_offline();
    let why = refused(&on).await;
    let says = "could not resolve github.com";
    assert!(
        matches!(&why, WhyNotUpdated::NoAnswer { detail } if detail.contains(says)),
        "{why:?}"
    );

    on.answers();
    on.has_no_main();
    assert_eq!(refused(&on).await, WhyNotUpdated::NoBranch);

    on.app
        .repo
        .git(&["remote", "set-url", "origin", "/elsewhere"]);
    assert_eq!(refused(&on).await, WhyNotUpdated::NotOnGitHub);
}

/// Everything that Git can do to a file is in what others push, and a filter like that of Git LFS
/// fails for the last one.
#[tokio::test]
async fn an_update_that_fails_halfway_leaves_everything_as_it_was() {
    type Change = fn(&OnGitHub);
    let fails: [(Change, Change); 2] = [
        (
            |on| {
                let repo = &on.app.repo;
                repo.git(&["config", "filter.big.smudge", "false"]);
                repo.git(&["config", "filter.big.required", "true"]);
            },
            |on| {
                on.app.repo.git(&["config", "filter.big.smudge", "cat"]);
            },
        ),
        (
            |on| {
                let text = "#!/bin/sh\ntest \"$1\" != prepared || ! grep -q refs/heads/main\n";
                let hook = ".git/hooks/reference-transaction";
                write_executable(&on.app.repo.path().join(hook), text);
            },
            |on| {
                let hook = ".git/hooks/reference-transaction";
                fs::remove_file(on.app.repo.path().join(hook)).unwrap();
            },
        ),
    ];
    for (breaks, repairs) in fails {
        let on = OnGitHub::new();
        for (file, text) in [
            ("deleted/file", "ours\n"),
            ("becomes-a-file/file", "ours\n"),
            ("becomes-a-directory", "ours\n"),
            ("run", "#!/bin/sh\n"),
            (".gitattributes", "z-big filter=big\n"),
        ] {
            on.app.repo.write(file, text);
        }
        let repo = on.app.repo.path().to_owned();
        fs::set_permissions(repo.join("run"), Permissions::from_mode(0o755)).unwrap();
        symlink("code", repo.join("link")).unwrap();
        on.app.repo.git(&["config", "filter.big.clean", "cat"]);
        on.app.repo.commit("more files");
        on.app.repo.git(&["push", "-q", "origin", "main"]);
        on.others_pull();
        on.others_do(
            "git rm -q -r deleted becomes-a-file becomes-a-directory\n\
             echo theirs > becomes-a-file\n\
             mkdir becomes-a-directory; echo theirs > becomes-a-directory/file\n\
             mkdir -p new/dir; echo theirs > new/dir/file\n\
             ln -sf run link; echo theirs >> run; echo theirs > code; echo theirs > z-big",
        );
        // Not in the way.
        on.app
            .repo
            .write("staged", "mine\n")
            .git(&["add", "staged"]);
        on.app.repo.write("nook.toml", "# being written\n");
        on.app.repo.git(&["update-ref", "ORIG_HEAD", "HEAD~1"]);
        breaks(&on);
        let before = on.app.repo.git(&["rev-parse", "ORIG_HEAD"]);

        let why = refused(&on).await;

        assert!(matches!(why, WhyNotUpdated::Git { .. }), "{why:?}");
        assert_eq!(on.app.repo.git(&["rev-parse", "ORIG_HEAD"]), before);
        let mode = fs::metadata(repo.join("run")).unwrap().permissions();
        assert_eq!(mode.mode() & 0o111, 0o111);
        assert_eq!(fs::read_link(repo.join("link")).unwrap(), Path::new("code"));
        assert!(!repo.join("new").exists());

        repairs(&on);
        updated(&on).await;
        let status = on.app.repo.git(&["status", "--porcelain"]);
        assert_eq!(status, "M nook.toml\nA  staged");
    }
}

/// A person hears of it in the status, until it is solved.
#[tokio::test]
async fn what_a_failed_update_left_is_in_the_status_and_keeps_the_next_one_from_starting() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let home = on.app.home.path().display();
    let hook = on.app.repo.path().join(".git/hooks/reference-transaction");
    let text = format!(
        "#!/bin/sh\ntest \"$1\" = prepared || exit 0\ngrep -q refs/heads/main || exit 0\n\
         cp -Rp '{home}'/.nook/projects/app/update-base '{home}/kept'\n\
         echo mine > code; exit 1\n"
    );
    write_executable(&hook, &text);
    let (app, project) = (&on.app.scheduler, &on.app.project);
    let status = || async { app.base_status(project).await.unwrap() };
    assert_eq!(status().await.unfinished, None);

    let why = on.update().await.unwrap_err().why;
    let WhyNotUpdated::Unfinished { left, .. } = why else {
        panic!("{why:?}");
    };
    assert_eq!(left.files, ["code"]);
    assert_eq!(status().await.unfinished.as_ref(), Some(&left));
    let again = on.update().await.unwrap_err().why;
    assert_eq!(
        again,
        WhyNotUpdated::EarlierUnfinished { left: left.clone() }
    );
    app.clone().finish_updates().await;
    assert_eq!(status().await.unfinished, Some(left));

    fs::remove_file(hook).unwrap();
    on.app.repo.git(&["checkout", "-q", "code"]);
    app.clone().finish_updates().await;
    assert_eq!(status().await.unfinished, None);

    // As if nook had been killed there.
    let update = on.app.home.nook_dir().join("projects/app/update-base");
    assert!(!update.exists());
    fs::rename(on.app.home.path().join("kept"), &update).unwrap();
    on.app.repo.write("code", "theirs\n");
    app.clone().finish_updates().await;
    assert!(!update.exists());
    assert_eq!(on.app.repo.git(&["status", "--porcelain"]), "");
    assert_eq!(updated(&on).await.commits, 1);
}

#[tokio::test]
async fn two_updates_at_once_take_turns() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let home = on.app.home.path().display();
    let stays = wait_until_exists(&format!("'{home}/go'"));
    let hook = on.app.repo.path().join(".git/hooks/reference-transaction");
    write_executable(
        &hook,
        &format!("#!/bin/sh\ntest -e '{home}/runs' && exit 0\n: > '{home}/runs'\n{stays}\n"),
    );
    let update = || {
        let update = on.app.scheduler.clone();
        let project = on.app.project.clone();
        tokio::spawn(async move { update.update_base(project).await.unwrap() })
    };
    let first = update();
    let runs = on.app.home.path().join("runs");
    until("the first one runs", || runs.exists()).await;
    let second = update();
    until("the second one waits", || {
        let updating = on.app.scheduler.updating();
        Arc::strong_count(&updating[&on.app.project]) == 3
    })
    .await;
    fs::write(on.app.home.path().join("go"), "").unwrap();
    assert_eq!(first.await.unwrap().unwrap().commits, 1);
    assert_eq!(second.await.unwrap().unwrap().commits, 0);
}

#[tokio::test]
async fn an_update_does_not_wait_for_what_a_hook_leaves_running() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let go = on.app.home.path().join("go");
    let stays = wait_until_exists(&format!("'{}'", go.display()));
    let hook = on.app.repo.path().join(".git/hooks/post-merge");
    write_executable(&hook, &format!("#!/bin/sh\n({stays}) &\n"));
    assert_eq!(updated(&on).await.commits, 1);
    fs::write(go, "").unwrap();
}

/// It says only whether tasks start from there.
#[tokio::test]
async fn take_in_base_does_not_keep_a_person_from_updating() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let settings = on.app.home.nook_dir().join("nook.toml");
    fs::write(settings, "[worktree]\ntake_in_base = false\n").unwrap();
    assert_eq!(updated(&on).await.commits, 1);
}
