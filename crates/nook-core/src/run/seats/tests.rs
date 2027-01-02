use super::*;

fn is_quiet(seats: &Seats<&str, bool>) -> bool {
    seats.if_quiet(|&is_busy| is_busy).is_some()
}

#[tokio::test]
async fn it_is_not_quiet_while_a_program_is_busy_or_starts_or_ends() {
    let seats = Seats::<&str, bool>::default();
    assert!(is_quiet(&seats));
    let seat = seats.seat(&"app");
    let alone = seat.alone().await;
    assert!(!is_quiet(&seats), "somebody has the seat");
    drop(alone);
    seat.set_program(Some(Arc::new(true)));
    assert!(!is_quiet(&seats), "its program is busy");
    seat.set_program(Some(Arc::new(false)));
    let quiet = seats.if_quiet(|&is_busy| is_busy).unwrap();
    assert!(seat.try_alone().is_none(), "nobody can start one meanwhile");
    drop(quiet);
    assert!(seat.try_alone().is_some());
}
