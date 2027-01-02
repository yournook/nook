//! Protects `docs/task-model.md#updating-the-base-branch-here`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use nook_protocol::base::{BaseRefusal, BaseUpdated, WhyNotUpdated};
use nook_test_support::{git, write_executable};

use crate::records::task::TaskId;
use crate::service::scheduler::base::fixture::OnGitHub;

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

/// It says only whether tasks start from there.
#[tokio::test]
async fn take_in_base_does_not_keep_a_person_from_updating() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let settings = on.app.home.nook_dir().join("nook.toml");
    fs::write(settings, "[worktree]\ntake_in_base = false\n").unwrap();
    assert_eq!(updated(&on).await.commits, 1);
}
