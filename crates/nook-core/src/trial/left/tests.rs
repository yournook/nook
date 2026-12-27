use nook_test_support::TempHome;

use super::*;

#[test]
fn a_project_without_a_trial_has_nothing_to_look_for() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let project = "app".parse().unwrap();
    assert!(!is_any(&nook, &project));

    let left = Left {
        processes: Vec::new(),
        unknown_in: Some("a boot".to_owned()),
    };
    write(&nook, &project, &left).unwrap();
    assert!(is_any(&nook, &project));

    write(&nook, &project, &Left::default()).unwrap();
    assert!(!is_any(&nook, &project));
    create_temporary(&nook, &project).unwrap();
    assert!(is_any(&nook, &project));
}
