use nook_test_support::TempHome;

use super::*;

/// Each line is a move of the branch. The other worktree made those in `elsewhere`.
fn moved(log: &[&str], elsewhere: &[&str], (old, new): (&str, &str)) -> bool {
    let home = TempHome::new();
    let common_dir = home.path().to_path_buf();
    let other = common_dir.join("worktrees/other");
    for dir in [&common_dir.join("logs/refs/heads"), &other.join("logs")] {
        fs::create_dir_all(dir).unwrap();
    }
    let lines = |lines: &[&str]| -> String {
        let lines = lines
            .iter()
            .map(|line| format!("{line} A <a@b.c> 1 +0\tx\n"));
        lines.collect()
    };
    fs::write(common_dir.join("logs/refs/heads/main"), lines(log)).unwrap();
    fs::write(other.join("logs/HEAD"), lines(elsewhere)).unwrap();
    let worktrees = OtherWorktrees {
        git_dirs: vec![common_dir.clone(), other],
        common_dir,
    };
    worktrees.moved(&RefChange {
        name: "refs/heads/main".to_owned(),
        old: Some(old.to_owned()),
        new: Some(new.to_owned()),
    })
}

#[test]
fn a_branch_moved_elsewhere_only_if_each_step_of_the_way_was_made_there() {
    let change = ("a", "c");
    assert!(moved(&["a b", "b c"], &["a b", "b c"], change));
    assert!(!moved(&["a b", "b c"], &["b c"], change));
    assert!(!moved(&["a b", "b c"], &["a b"], change));
    // The steps do not lead from one to the other.
    assert!(!moved(&["a b", "d c"], &["a b", "d c"], change));
}

#[test]
fn what_moved_the_branch_later_does_not_matter() {
    let log = ["a b", "b c"];
    assert!(moved(&log, &["a b"], ("a", "b")));
    assert!(!moved(&log, &["a b"], ("a", "d")), "it was never there");
}
