use super::*;

#[test]
fn a_client_gets_the_first_paths_of_a_change_and_how_many_more_there_are() {
    let change = |paths: usize| Change {
        number: 3,
        paths: (0..paths).map(|number| number.to_string()).collect(),
        not_compared: None,
        files: "/kept".into(),
        repositories: (0..paths).map(|number| number.to_string()).collect(),
        problems: (0..paths).map(|number| number.to_string()).collect(),
    };
    for (paths, shown, more) in [(0, 0, 0), (50, 50, 0), (51, 50, 1), (70, 50, 20)] {
        let change = change(paths);
        let got = LeadChange::from(change.clone());
        assert_eq!((got.paths.len(), got.more_paths), (shown, more));
        assert_eq!(got.paths, change.paths[..shown]);
        assert_eq!(got.repositories, change.paths[..shown]);
        assert_eq!(got.problems, change.paths[..shown]);
        assert_eq!(got.more_problems, more);
        assert_eq!((got.number, got.files), (3, "/kept".into()));
        assert_eq!(got.not_compared, None);
    }
    let unknown = LeadChange::from(Change {
        not_compared: Some("why".to_owned()),
        ..change(0)
    });
    assert_eq!(unknown.not_compared.as_deref(), Some("why"));
}
