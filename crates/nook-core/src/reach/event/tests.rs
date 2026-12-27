use super::samples::sample_repos;
use super::{RepoChanged, RepoGiven};
use crate::event::RefChange;

fn api() -> RepoGiven {
    sample_repos().given.remove(0)
}

fn created(name: &str) -> RefChange {
    RefChange {
        name: name.to_owned(),
        old: None,
        new: Some("c0ffee".to_owned()),
    }
}

fn files(count: usize) -> Vec<String> {
    (0..count).map(|nr| format!("f{nr:02}")).collect()
}

#[test]
fn a_clone_changed_if_a_ref_or_a_file_did() {
    assert_eq!(RepoChanged::new(api(), Vec::new(), Vec::new()), None);
    let refs = RepoChanged::new(api(), vec![created("refs/tags/v1")], Vec::new());
    assert_eq!(refs.unwrap().refs, [created("refs/tags/v1")]);
    let changed = RepoChanged::new(api(), Vec::new(), files(1)).unwrap();
    assert_eq!((changed.files, changed.more_files), (files(1), 0));
}

#[test]
fn only_the_first_files_are_named_and_the_others_counted() {
    for (count, more) in [(20, 0), (21, 1), (50_000, 49_980)] {
        let changed = RepoChanged::new(api(), Vec::new(), files(count)).unwrap();
        assert_eq!(changed.files, files(count)[..20]);
        assert_eq!(changed.more_files, more);
    }
}

#[test]
fn a_person_reads_which_clone_changed_and_what_there() {
    let dir = api().dir.display().to_string();
    let changed = |refs: Vec<RefChange>, count| {
        let changed = RepoChanged::new(api(), refs, files(count)).unwrap();
        changed.describe(2)
    };
    assert_eq!(
        changed(vec![created("refs/tags/v1")], 1),
        format!(
            "the clone of api in {dir} is not as it was before the agent of run 2 (refs/tags/v1 \
             was created at c0ffee, f00); Nook does not know whether that was the agent or \
             somebody else, and undid nothing"
        )
    );
    let tags = |count: usize| (0..count).map(|nr| created(&format!("t{nr}"))).collect();
    let twenty = changed(tags(20), 20);
    assert!(
        twenty.contains("t19 ") && twenty.contains("f19)"),
        "{twenty}"
    );
    let many = changed(tags(23), 22);
    assert!(many.contains("f19, and 5 more)"), "{many}");
    assert!(!many.contains("t20 ") && !many.contains("f20"), "{many}");

    let unknown = RepoChanged::unknown(api(), "it was late".to_owned());
    assert!(!unknown.is_known());
    assert_eq!(
        unknown.describe(3),
        format!(
            "Nook could not find out whether the clone of api in {dir} is as it was before the \
             agent of run 3: it was late"
        )
    );
}
