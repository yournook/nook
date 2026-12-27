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

fn tags(count: usize) -> Vec<RefChange> {
    { (0..count).map(|nr| created(&format!("refs/tags/t{nr}"))) }.collect()
}

fn changed(refs: Vec<RefChange>, files: Vec<String>) -> RepoChanged {
    RepoChanged::new(api(), refs, files, None).unwrap()
}

#[test]
fn a_clone_changed_if_a_ref_or_a_file_did() {
    assert_eq!(RepoChanged::new(api(), Vec::new(), Vec::new(), None), None);
    let of_ref = changed(tags(1), Vec::new());
    assert_eq!(of_ref.refs, tags(1));
    let of_file = changed(Vec::new(), files(1));
    assert_eq!((of_file.files, of_file.more_files), (files(1), 0));
}

#[test]
fn only_the_first_files_are_named_and_the_others_counted() {
    for (count, more) in [(20, 0), (21, 1), (50_000, 49_980)] {
        let changed = changed(Vec::new(), files(count));
        assert_eq!(changed.files, files(count)[..20]);
        assert_eq!(changed.more_files, more);
    }
}

#[test]
fn a_person_reads_which_clone_changed_and_what_there() {
    let dir = api().dir.display().to_string();
    assert_eq!(
        changed(tags(1), files(1)).describe(2),
        format!(
            "the clone of api in {dir} is not as it was before the agent of run 2 (refs/tags/t0 \
             was created at c0ffee, f00); Nook does not know whether that was the agent or \
             somebody else, and undid nothing"
        )
    );
    let twenty = changed(tags(20), files(20)).describe(2);
    assert!(
        twenty.contains("t19 ") && twenty.contains("f19)"),
        "{twenty}"
    );
    let many = changed(tags(23), files(22)).describe(2);
    assert!(many.contains("f19, and 5 more)"), "{many}");
    assert!(!many.contains("t20 ") && !many.contains("f20"), "{many}");

    let unknown = RepoChanged::unknown(api(), "it was late".to_owned());
    assert_eq!(
        unknown.describe(3),
        format!(
            "Nook could not find out whether the clone of api in {dir} is as it was before the \
             agent of run 3: it was late"
        )
    );
    let why = Some("it was late".to_owned());
    let half = RepoChanged::new(api(), vec![created("config a.b")], Vec::new(), why);
    let half = half.unwrap().describe(3);
    let says = "run 3 (config a.b changed; the rest is not known, because it was late); Nook does \
                not know";
    assert!(half.contains(says), "{half}");
}

/// A branch can have a character in its name that turns the direction of the text around.
#[test]
fn each_name_of_another_repository_is_recorded_on_one_line_and_without_control_characters() {
    let raw = |name: &str| format!("{name}\n\u{202e}");
    let moved = RefChange {
        name: raw("name"),
        old: Some(raw("old")),
        new: Some(raw("new")),
    };
    let changed = RepoChanged::new(api(), vec![moved], vec![raw("file")], Some(raw("why")));
    let changed = changed.unwrap();
    let clean = |name: &str| format!("{name} \\u{{202e}}");
    let moved = RefChange {
        name: clean("name"),
        old: Some(clean("old")),
        new: Some(clean("new")),
    };
    assert_eq!(changed.refs, [moved]);
    assert_eq!(changed.files, [clean("file")]);
    assert_eq!(changed.not_compared, Some(clean("why")));
}

#[test]
fn a_change_is_on_one_line_also_if_the_folder_of_the_project_is_not() {
    let mut changed = changed(tags(1), Vec::new());
    changed.dir = "/src/a\nb".into();
    changed.project.label = "api (/src/a\nb)".to_owned();
    let says = changed.describe(1);
    assert!(
        says.starts_with("the clone of api (/src/a b) in /src/a b is not"),
        "{says}"
    );
    changed.refs.clear();
    changed.not_compared = Some("it was late".to_owned());
    let says = changed.describe(1);
    assert!(says.contains("api (/src/a b) in /src/a b is as"), "{says}");
    assert_eq!(changed.in_short(1).label, "api (/src/a b)");
}

#[test]
fn a_change_in_short_names_the_project_and_what_is_not_as_it_was() {
    let short = |changed: &RepoChanged| {
        let short = changed.in_short(2);
        let (project, label) = (short.project.to_string(), &*short.label);
        assert_eq!((short.run, &*project, label), (2, "api-k3x9", "api"));
        short.naming(&short.changed)
    };
    let refs = [
        "config a.b",
        "refs/heads/main",
        "refs/stash",
        "refs/tags/v1",
    ];
    let refs: Vec<_> = refs.into_iter().map(created).collect();
    assert_eq!(
        short(&changed(refs, files(1))),
        "api: config a.b, branch main, refs/stash, tag v1, f00"
    );
    // At most 20 names, with those of files that are left out already.
    let many = changed(tags(3), files(22));
    let names = many.in_short(2).changed;
    assert_eq!(
        (names.len(), &*names[2], &*names[19]),
        (20, "tag t2", "f16")
    );
    assert!(short(&many).ends_with(", f16 and 5 more"), "{many:?}");

    let why = || "it was late".to_owned();
    let unknown = RepoChanged::unknown(api(), why());
    assert_eq!(short(&unknown), "api: not known what changed");
    let half = RepoChanged::new(api(), vec![created("config a.b")], Vec::new(), Some(why()));
    assert_eq!(short(&half.unwrap()), "api: config a.b, rest unknown");
}
