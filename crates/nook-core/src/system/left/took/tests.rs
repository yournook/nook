use tokio::time::{sleep, timeout};

use super::*;
use crate::system::logging::logged;

/// So the next log says by itself which question was slow, and how slow (#665).
#[test]
fn the_log_says_which_question_was_slow_or_given_up() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let ((), log) = logged(|| {
        runtime.block_on(async {
            let second = Duration::from_secs(1);
            assert_eq!(timed("what is quick", async { 7 }).await, 7);
            timed("what is slow", sleep(second * 2)).await;
            let hangs = timed("what hangs", std::future::pending::<()>());
            timeout(second * 3, hangs).await.unwrap_err();
        });
    });
    assert!(!log.contains("what is quick"), "{log}");
    for expected in [
        "the system took 2.0 s to say what is slow",
        "gave up after 3.0 s: the system had not said what hangs",
    ] {
        assert!(log.contains(expected), "{log}");
    }
}
