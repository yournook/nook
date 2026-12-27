use super::{VALUE_AT, value_room};

#[test]
fn the_text_of_a_value_ends_where_the_room_of_the_dialog_does() {
    let (room, before_room, before_text) = (60, 2, 3 + usize::from(VALUE_AT));
    assert_eq!(before_text + value_room(room), before_room + room);
}
