use super::*;

/// Each share of `time` in milliseconds from now on.
fn shares(time: StartTime) -> [u128; 3] {
    let ToStop { ask, kill, end } = time.to_stop();
    [ask, kill, end].map(|it| (it - Instant::now()).as_millis())
}

#[tokio::test(start_paused = true)]
async fn each_part_gets_its_share_of_what_is_left_until_the_one_end() {
    let time = StartTime::begin();
    assert_eq!(shares(time), [4000, 5000, 8000]);

    tokio::time::advance(Duration::from_secs(4)).await;
    assert_eq!(shares(time), [2000, 2500, 4000]);
    assert_eq!(time.left_after(Duration::ZERO).as_secs(), 4);
    assert_eq!(time.left_after(Duration::from_secs(3)).as_secs(), 1);
    assert_eq!(time.left_after(Duration::from_secs(5)), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn there_is_time_to_stop_processes_also_if_the_start_was_slow() {
    let time = StartTime::begin();
    for late in [7, 60] {
        tokio::time::advance(Duration::from_secs(late)).await;
        assert_eq!(shares(time), [1000, 1250, 2000]);
    }
    assert_eq!(time.left_after(Duration::ZERO), Duration::ZERO);
}
