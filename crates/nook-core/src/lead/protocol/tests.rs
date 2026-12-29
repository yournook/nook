use super::*;

#[test]
fn the_line_about_a_task_is_one_line_that_a_terminal_can_show() {
    let task = LeadTask {
        id: TaskId::new(24).unwrap(),
        project: "app-k3x9".parse().unwrap(),
        label: "app".to_owned(),
        title: "Retry failed uploads".to_owned(),
        state: TaskState::Queued,
    };
    assert_eq!(
        task.line(),
        "+ task 24 for app · Retry failed uploads · queued"
    );
    let odd = LeadTask {
        label: "a\u{202e}b".to_owned(),
        title: "One\n\u{1b}two".to_owned(),
        state: TaskState::NeedsReview,
        ..task
    };
    assert_eq!(
        odd.line(),
        "+ task 24 for a\\u{202e}b · One \\u{1b}two · needs review"
    );
}

#[test]
fn a_client_gets_the_first_paths_of_a_change_and_how_many_more_there_are() {
    let change = |paths: usize| Change {
        number: 3,
        project: None,
        paths: (0..paths).map(|number| number.to_string()).collect(),
        not_compared: None,
        files: "/kept".into(),
        repositories: (0..paths).map(|number| number.to_string()).collect(),
        problems: (0..paths).map(|number| number.to_string()).collect(),
    };
    for (paths, shown, more) in [(0, 0, 0), (50, 50, 0), (51, 50, 1), (70, 50, 20)] {
        let change = change(paths);
        let got = LeadChange::new(change.clone(), &[]);
        assert_eq!((got.paths.len(), got.more_paths), (shown, more));
        assert_eq!(got.paths, change.paths[..shown]);
        assert_eq!(got.repositories, change.paths[..shown]);
        assert_eq!(got.problems, change.paths[..shown]);
        assert_eq!(got.more_problems, more);
        assert_eq!((got.number, got.files), (3, "/kept".into()));
        assert_eq!((got.not_compared, got.label), (None, None));
    }
    let unknown = Change {
        not_compared: Some("why".to_owned()),
        ..change(0)
    };
    let unknown = LeadChange::new(unknown, &[]);
    assert_eq!(unknown.not_compared.as_deref(), Some("why"));

    // It is of the project as the conversation calls it, or as Nook does if that has left since.
    let known = Known {
        name: "app-k3x9".parse().unwrap(),
        label: "My app".to_owned(),
        has_joined: false,
    };
    for (project, label) in [("app-k3x9", "My app"), ("api-k3x9", "api-k3x9")] {
        let change = Change {
            project: Some(project.parse().unwrap()),
            ..change(1)
        };
        let got = LeadChange::new(change, std::slice::from_ref(&known));
        assert_eq!(got.label.as_deref(), Some(label));
    }
}
