use super::to_solve;
use crate::records::task::TaskId;
use crate::run::earlier::event::UpdateConflict;
use crate::run::earlier::event::samples::sample_base_conflict;
use crate::run::fix::{LONGEST_FIX, RULES};

fn told(conflict: &UpdateConflict, undelivered: &[&str]) -> Result<String, crate::Error> {
    let undelivered: Vec<String> = undelivered.iter().map(|&it| it.to_owned()).collect();
    to_solve(TaskId::new(7).unwrap(), "nook/7", conflict, &undelivered)
}

#[test]
fn the_agent_is_told_what_to_merge_and_where_with_the_rules_of_a_fix() {
    let mut conflict = sample_base_conflict();
    conflict.files.push("src/main.rs".to_owned());

    let text = told(&conflict, &[]).unwrap();

    for part in [
        "task 7",
        "on the branch nook/7",
        "the last changes of main",
        "You are asked once to solve it.",
        "## Solve the conflict with main",
        "The last changes of main conflict with this branch in these files:\n",
        "\n- src/lib.rs\n- src/main.rs\n",
        "`git merge ba5e2`",
        "Do not rebase",
        "If such a file has to stay as Git leaves it, stage it with `git add`",
        RULES,
    ] {
        assert!(text.contains(part), "{part:?} is missing in {text}");
    }
    assert!(!text.contains("What the user asks for now"), "{text}");
}

/// No agent got it yet, and this one is the last that starts before the gates.
#[test]
fn what_the_user_wrote_meanwhile_comes_last() {
    let text = told(&sample_base_conflict(), &["also sort them"]).unwrap();
    assert!(text.ends_with("also sort them"), "{text}");
    let too_long = "x".repeat(LONGEST_FIX);
    assert!(told(&sample_base_conflict(), &[&too_long]).is_err());
}

#[test]
fn many_files_are_named_as_far_as_there_is_room() {
    let conflict = UpdateConflict {
        files: (0..10_000).map(|at| format!("src/file{at}.rs")).collect(),
        ..sample_base_conflict()
    };
    let text = told(&conflict, &[]).unwrap();
    assert!(text.contains("- src/file0.rs\n"), "{text}");
    assert!(text.contains(" more, for which there is no room here"));
    assert!(text.contains("`git merge ba5e2`"));
}
