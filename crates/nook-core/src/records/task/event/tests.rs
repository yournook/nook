use crate::records::store::fixture::{Fixture, created};

#[test]
fn the_title_of_a_task_is_kept() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let title = Some("Fix \"it\"".parse().unwrap());
    let with_title = created("nook/1").with_title(title.clone());
    store.create_task(|_| with_title).unwrap();
    store.create_task(|_| created("nook/2")).unwrap();

    let tasks = store.tasks().unwrap();
    assert_eq!(tasks[0].given_title, title);
    assert_eq!(tasks[1].given_title, None);
    assert_eq!(fixture.open().tasks().unwrap(), tasks);
}
