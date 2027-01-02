use tokio::time::{Instant, pause, timeout};

use super::*;
use crate::service::scheduler::base::fixture::OnGitHub;
use crate::service::scheduler::fixture::until;

#[tokio::test]
async fn all_who_wait_for_a_project_share_one_look() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let mut first = scheduler.watch_base(project);
    let mut second = scheduler.watch_base(project);
    assert!(first.same_channel(&second));
    assert_eq!(scheduler.base_looks().len(), 1);
    for found in [&mut first, &mut second] {
        let found = found.wait_for(Option::is_some).await.unwrap().clone();
        assert_eq!(found.flatten().unwrap().here, on.main());
    }

    drop(first);
    let theirs = on.others_push("code", "theirs\n");
    on.update().await.unwrap();
    let is_theirs = |found: &FoundBase| matches!(found, Some(Some(base)) if base.here == theirs);
    second.wait_for(is_theirs).await.unwrap();

    drop(second);
    until("nobody looks anymore", || scheduler.base_looks().is_empty()).await;
    let mut again = scheduler.watch_base(project);
    again.wait_for(is_theirs).await.unwrap();
}

/// Time passes only while nobody has anything to do.
#[tokio::test]
async fn nobody_is_woken_if_a_look_finds_nothing_new() {
    let on = OnGitHub::new();
    let mut found = on.app.scheduler.watch_base(&on.app.project);
    found.wait_for(Option::is_some).await.unwrap();
    pause();
    let since = Instant::now();
    let hears = timeout(Duration::from_mins(5), found.changed());
    assert!(hears.await.is_err());
    assert!(since.elapsed() >= Duration::from_mins(5));
}

#[test]
fn the_pause_grows_as_long_as_looks_fail() {
    let mut pause = PAUSE;
    let mut next = |has_worked| {
        pause = pause_after(pause, has_worked);
        pause.as_secs()
    };
    let failed = [(); 7].map(|()| next(false));
    assert_eq!(failed, [4, 8, 16, 32, 60, 60, 60]);
    assert_eq!([next(true), next(true), next(false)], [2, 2, 4]);
}
