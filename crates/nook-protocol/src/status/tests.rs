use super::StartedAt;
use crate::task::TaskId;

#[test]
fn a_start_names_the_tasks_whose_changes_it_has_if_there_are_any() {
    let described = |contains: &[u64]| {
        let contains = contains.iter().map(|&id| TaskId::new(id).unwrap());
        let start = StartedAt {
            commit: "1f3c5a7d9b".to_owned(),
            contains: contains.collect(),
            base: None,
        };
        start.describe()
    };
    assert_eq!(described(&[]), None);
    let both = "1f3c5a7 with the changes of task 1, task 2";
    assert_eq!(described(&[1, 2]).as_deref(), Some(both));
}
