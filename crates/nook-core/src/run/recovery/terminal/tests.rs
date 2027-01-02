use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::TempHome;

use super::record;
use crate::run::recovery::event::Leader;
use crate::run::recovery::lead::tests::Runs;
use crate::run::recovery::{recover, recover_without_an_answer};
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::paths::NookDir;

async fn leader(runs: &Runs) -> Leader {
    let pgid = runs.id();
    let started = group::started(pgid).await;
    assert!(started.is_some());
    Leader {
        pgid,
        started,
        mark: None,
    }
}

/// Protects `docs/terminal-ui/terminal.md#when-nook-waits-for-it`.
#[tokio::test]
async fn what_a_killed_daemon_left_in_a_terminal_ends_and_nothing_else_does() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let boot = boot_id().unwrap();
    let mut runs = [(); 3].map(|()| Runs::new());
    let [own, unproven, of_earlier_boot] = &runs;
    let own = ProcessGroupStarted::new(leader(own).await, boot.clone());
    let unproven = Leader {
        started: None,
        ..leader(unproven).await
    };
    let unproven = ProcessGroupStarted::new(unproven, boot);
    let of_earlier_boot =
        ProcessGroupStarted::new(leader(of_earlier_boot).await, "b007".to_owned());
    for started in [&own, &unproven, &of_earlier_boot] {
        record(&nook, started).unwrap();
    }
    let broken = nook.terminal_record(1);
    std::fs::write(&broken, "{").unwrap();

    recover(&nook).await.unwrap();

    runs[0].until_ended();
    assert!(runs[1..].iter_mut().all(Runs::is_there));
    let is_kept = |started: &ProcessGroupStarted| nook.terminal_record(started.pgid).exists();
    assert!(is_kept(&unproven), "the next daemon looks again");
    assert!(!is_kept(&own) && !is_kept(&of_earlier_boot) && !broken.exists());
}

#[tokio::test]
async fn one_of_which_nobody_could_say_anything_at_the_start_is_looked_at_again() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut runs = Runs::new();
    let started = ProcessGroupStarted::new(leader(&runs).await, boot_id().unwrap());
    record(&nook, &started).unwrap();

    let unsaid = recover_without_an_answer(&nook).await.unsaid;
    assert!(runs.is_there() && nook.terminal_record(started.pgid).exists());

    unsaid.look_again(|_, _| false, |_| ()).await;
    runs.until_ended();
}
