use std::fs;

use nook_test_support::git;
use tokio::time::{Instant, pause, timeout};

use super::super::fixture::{OnGitHub, TOML};
use super::*;
use crate::repository::git::STARTS;

/// A look that somebody waits for takes no longer, and the clock goes on only while nobody works.
const SOON: Duration = Duration::from_secs(3);

impl Look {
    /// Until another commit is here.
    async fn next_commit(&mut self) -> Option<String> {
        let changed = timeout(SOON, self.changed()).await;
        changed.expect("it is told").unwrap();
        self.now().await.map(|status| status.here)
    }
}

/// So often, the branch was read from now on.
fn starts_of(on: &OnGitHub) -> u32 {
    let before = STARTS.get();
    let _ = on.app.scheduler.read_base_status(&on.app.project);
    STARTS.get() - before
}

#[tokio::test]
async fn all_clients_of_a_project_share_one_look_that_ends_with_the_last_of_them() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let here = on.main();
    pause();
    let mut first = scheduler.look_at_base(project);
    assert_eq!(first.now().await.unwrap().here, here);
    let mut second = scheduler.look_at_base(project);
    assert_eq!(second.now().await.unwrap().here, here);
    assert!(first.0.same_channel(&second.0));
    timeout(SOON * 3, first.changed())
        .await
        .expect_err("nothing has changed");

    // The look goes on without the one who began it.
    drop(first);
    let later = on.app.repo.write("code", "later").commit("later");
    assert_eq!(second.next_commit().await, Some(later));

    drop(second);
    let ends = async {
        while !scheduler.base_looks().is_empty() {
            tokio::task::yield_now().await;
        }
    };
    timeout(SOON, ends).await.expect("nobody follows anymore");
    let last = on.app.repo.write("code", "last").commit("last");
    let mut new = scheduler.look_at_base(project);
    assert_eq!(new.now().await.unwrap().here, last);
}

#[test]
fn a_pause_grows_as_long_as_the_branch_cannot_be_read() {
    let mut pause = PAUSE;
    let pauses = [(); 6].map(|()| {
        pause = pause_after(pause, false);
        pause.as_secs()
    });
    assert_eq!(pauses, [4, 8, 16, 32, 60, 60]);
    assert_eq!(pause_after(pause, true), PAUSE);
}

#[tokio::test]
async fn a_look_after_an_error_waits_longer() {
    let on = OnGitHub::new();
    let here = on.main();
    on.app.repo.git(&["update-ref", "-d", "refs/heads/main"]);
    pause();
    let mut look = on.app.scheduler.look_at_base(&on.app.project);
    assert_eq!(look.now().await, None);
    let since = Instant::now();
    timeout(PAUSE * 7, look.changed()).await.unwrap_err();
    on.app.repo.git(&["update-ref", "refs/heads/main", &here]);
    timeout(LONGEST, look.changed()).await.unwrap().unwrap();
    assert_eq!(look.now().await.unwrap().here, here);
    // It looks after 4 seconds, after 8 more, and after 16 more.
    assert_eq!(since.elapsed().as_secs(), 28);
}

#[tokio::test]
async fn a_look_starts_no_git_if_nothing_changed() {
    let mut at_first = 0;
    let other_base = format!("{TOML}[worktree]\nbase = \"develop\"\n");
    for (toml, here) in [
        (TOML, "true"),
        (&other_base, "git branch develop"),
        (&other_base, "true"),
        ("no toml", "true"),
        (
            TOML,
            "mkdir ../lent && mv .git/objects ../lent && mkdir -p .git/objects/info && \
             echo ../../../lent/objects > .git/objects/info/alternates",
        ),
        (TOML, "git update-ref -d refs/heads/main"),
        (
            TOML,
            "git config init.defaultBranch gone && git update-ref -d refs/heads/main",
        ),
    ] {
        let on = OnGitHub::new();
        on.others_push("nook.toml", &format!("{toml}\n# theirs\n"));
        on.app.scheduler.ask_github(&on.app.project).await;
        on.app
            .repo
            .git(&["-c", &format!("alias.does=!{here}"), "does"]);
        at_first += starts_of(&on);
        assert_eq!(starts_of(&on), 0, "{toml} {here}");
    }
    assert!(at_first > 0);
}

/// Each has an entry of its own in every cache.
#[tokio::test]
async fn a_look_at_many_projects_starts_no_git_either() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    on.app.scheduler.ask_github(&on.app.project).await;
    let (nook, home) = (&on.app.nook, on.app.home.path());
    let known = fs::read(nook.github_base(&on.app.project)).unwrap();
    let mut projects = vec![on.app.project.clone()];
    for number in 0..70 {
        let name = format!("copy-{number}");
        // This links all objects, also those that no branch has.
        git(home, &["clone", "-q", "repo", &name]);
        on.app.home.register_project(&name, &home.join(&name));
        let project: ProjectName = name.parse().unwrap();
        let path = nook.github_base(&project);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &known).unwrap();
        projects.push(project);
    }
    let look = || {
        let before = STARTS.get();
        for project in &projects {
            let status = on.app.scheduler.read_base_status(project).unwrap();
            assert!(status.can_update());
        }
        STARTS.get() - before
    };
    assert!(look() > 70);
    assert_eq!(look(), 0);
}
