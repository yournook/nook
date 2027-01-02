use super::*;

#[test]
fn nook_waits_longer_from_try_to_try_until_there_is_another_commit() {
    let (project, id) = ("app".parse().unwrap(), TaskId::new(1).unwrap());
    let now = Instant::now();
    let mut unmerged = Unmerged::default();
    let mut waits = |commit: &str, why: &str, pauses| {
        unmerged.note(&project, (id, commit), why.to_owned(), pauses, now);
        let told = unmerged.of(&project);
        assert_eq!(
            (told[0].commit.as_str(), told[0].why.as_str()),
            (commit, why)
        );
        (unmerged.0[&(project.clone(), id)].next - now).as_secs() / 60
    };
    // GitHub names another request in each of its texts.
    let minutes: Vec<_> = (1..=8)
        .map(|number| waits("c1", &format!("request {number}"), true))
        .collect();
    assert_eq!(minutes, [1, 2, 4, 8, 16, 32, 60, 60]);
    assert_eq!(waits("c1", "the base branch moved", false), 60);
    assert_eq!(waits("c1", "again", true), 60);
    assert_eq!(waits("c2", "the base branch moved", false), 0);
    assert_eq!(waits("c2", "again", true), 1);
}
