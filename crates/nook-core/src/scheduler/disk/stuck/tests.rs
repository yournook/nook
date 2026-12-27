use tokio::time::sleep;

use super::*;
use crate::scheduler::fixture::{DEADLINE, until};

#[tokio::test]
async fn a_directory_that_never_answers_keeps_only_its_own_work() {
    let (answer, answered) = mpsc::channel::<()>();
    let (says, said) = mpsc::channel();
    let mut stuck = Stuck::new(Duration::from_millis(1));
    let hangs = move |go_on: &mut dyn FnMut() -> bool| {
        answered.recv().unwrap();
        says.send(go_on()).unwrap();
    };
    assert_eq!(stuck.run("away", "app", hangs).await, None);

    // It is not tried again meanwhile, and the others are done.
    stuck.patience = DEADLINE;
    assert_eq!(stuck.run("away", "app", |_| 1).await, None);
    assert_eq!(
        stuck.run("here", "app", |go_on| (go_on(), 2)).await,
        Some((true, 2))
    );

    // Once it answers, it ends, and can be tried again.
    answer.send(()).unwrap();
    assert!(!said.recv().unwrap(), "nobody wants it any more");
    until("the thread ends", || stuck.threads[0].1.is_finished()).await;
    assert_eq!(stuck.run("away", "app", |_| 1).await, Some(1));
    assert!(stuck.threads.is_empty());
}

/// The paused clock moves on only when nothing else can happen.
#[tokio::test(start_paused = true)]
async fn work_that_gives_signs_may_take_longer_than_the_patience() {
    for (pause, ends) in [(9, true), (11, false)] {
        let (sign, signs) = watch::channel(());
        tokio::spawn(async move {
            for _ in 0..5 {
                sleep(Duration::from_secs(pause)).await;
                let _ = sign.send(());
            }
        });
        let ended = until_ended(signs, Duration::from_secs(10)).await;
        assert_eq!(ended, ends, "a sign after {pause} s");
    }
}
