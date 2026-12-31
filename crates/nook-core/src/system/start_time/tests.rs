use super::*;

fn shares(time: StartTime) -> [u128; 3] {
    let ToStop { ask, kill, end } = time.to_stop();
    [ask, kill, end].map(|it| (it - Instant::now()).as_millis())
}

#[tokio::test(start_paused = true)]
async fn there_is_time_to_stop_processes_also_if_the_start_was_slow() {
    let time = StartTime::begin();
    assert_eq!(
        time.left_after(ROOM),
        START_TIMEOUT.saturating_sub(ROOM * 2)
    );
    for late in [7, 60] {
        tokio::time::advance(Duration::from_secs(late)).await;
        assert_eq!(shares(time), [1000, 1250, 2000]);
    }
    assert_eq!(time.left_after(Duration::ZERO), Duration::ZERO);
}
