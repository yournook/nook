use super::*;

#[test]
fn the_oldest_request_without_an_answer_is_told_after_a_while() {
    let waits = Waits::default();
    let begin = Instant::now();
    let at = |seconds| begin + Duration::from_secs(seconds);
    assert_eq!(waits.notable(at(9)), None);

    let first = waits.begin(at(0));
    let second = waits.begin(at(2));
    assert_eq!(waits.notable(at(2)), None);
    assert_eq!(waits.notable(at(3)), Some(Duration::from_secs(3)));
    assert_eq!(waits.notable(at(7)), Some(Duration::from_secs(7)));
    drop(first);
    assert_eq!(waits.notable(at(7)), Some(Duration::from_secs(5)));
    drop(second);
    assert_eq!(waits.notable(at(7)), None);
}

#[test]
fn each_failure_makes_the_rest_longer_up_to_a_limit_and_a_success_ends_it() {
    let mut rest = Rest::default();
    let mut now = Instant::now();
    let failure = || Err("no route".to_owned());
    assert_eq!(rest.failure(now), None);
    for millis in [500, 1000, 2000, 4000, 8000, 8000] {
        rest.after(Some(failure()), now);
        let length = Duration::from_millis(millis);
        let almost = now + Duration::from_millis(millis - 1);
        assert_eq!(rest.failure(almost), Some(failure()), "{millis}");
        now += length;
        assert_eq!(rest.failure(now), None, "{millis}");
    }

    rest.after(None, now);
    assert_eq!(rest.failure(now), None);
    rest.after(Some(Ok(())), now);
    assert_eq!(rest.failure(now), Some(Ok(())));
    assert_eq!(rest.failure(now + FIRST_REST), None);
}
