use super::samples::{base, left, refusals};
use super::*;

fn started(from: StartedFrom) -> String {
    let branch = "main".to_owned();
    StartedBase { branch, from }.to_string()
}

#[test]
fn only_a_branch_that_is_part_of_what_github_has_can_be_updated() {
    let says = |ahead, behind| {
        let status = base(ahead, behind);
        (status.behind(), status.can_update())
    };
    let behind = |text: &str| Some(text.to_owned());
    assert_eq!(says(0, 0), (None, false));
    assert_eq!(says(0, 1), (behind("main is 1 commit behind GitHub"), true));
    assert_eq!(
        says(0, 3),
        (behind("main is 3 commits behind GitHub"), true)
    );
    assert_eq!(says(2, 0), (None, false));
    let diverged = "main and GitHub have diverged: 2 here, 3 there";
    assert_eq!(says(2, 3), (behind(diverged), false));

    let unknown = BaseStatus {
        on_github: None,
        ..base(0, 3)
    };
    assert_eq!((unknown.behind(), unknown.can_update()), (None, false));
    assert_eq!(unknown.update(), "Update main");
}

#[test]
fn it_says_which_nook_toml_counts_and_why() {
    let says = |ahead, behind| base(ahead, behind).settings.map(|it| it.to_string());
    assert_eq!(says(0, 0), None);
    assert_eq!(
        says(0, 3).unwrap(),
        "nook.toml counts as in main on GitHub, which is 3 commits newer than here"
    );
    assert_eq!(
        says(1, 3).unwrap(),
        "nook.toml counts as in main here, which has 1 commit that nook has not seen on GitHub"
    );
}

#[test]
fn it_says_why_a_task_started_where_it_did() {
    let on_github = |newer, is_from_now| StartedFrom::GitHub { newer, is_from_now };
    let here = |why| StartedFrom::Here { why };
    let silent = "Started at main here: GitHub did not answer";
    for (from, says) in [
        (
            on_github(0, true),
            "Started at main, which is the same on GitHub",
        ),
        (
            on_github(3, true),
            "Started at main on GitHub, 3 commits newer than here",
        ),
        (
            StartedFrom::OnlyOnGitHub { is_from_now: true },
            "Started at main on GitHub, because there is no such branch here",
        ),
        (
            StartedFrom::OnlyOnGitHub { is_from_now: false },
            "Started at main as GitHub had it before, because there is no such branch here: \
             GitHub did not answer",
        ),
        (on_github(0, false), silent),
        (
            on_github(1, false),
            "Started at main as GitHub had it before, 1 commit newer than here: GitHub did not \
             answer",
        ),
        (here(WhyHere::NoAnswer), silent),
        (
            here(WhyHere::OwnCommits { count: 2 }),
            "Started at main here, which has 2 commits that GitHub does not have",
        ),
        (
            here(WhyHere::NotOnGitHub),
            "Started at main here: origin is not on GitHub",
        ),
        (
            here(WhyHere::NoBranch),
            "Started at main here, because GitHub has no such branch",
        ),
        (
            here(WhyHere::TurnedOff),
            "Started at main here, because take_in_base is off",
        ),
    ] {
        assert_eq!(started(from), says);
    }
}

#[test]
fn a_refusal_says_what_to_do() {
    let refusals: Vec<_> = refusals().iter().map(ToString::to_string).collect();
    assert_eq!(
        refusals,
        [
            "main was not updated, because origin is not a repository on GitHub. Update it with \
             git pull.",
            "main was not updated, because GitHub has no such branch. Push it with git push -u \
             origin 'main'.",
            "main was not updated, because GitHub did not answer: no answer after 30 seconds. Try \
             it again when you are online.",
            "main was not updated, because while an agent or a lead worked, a Git setting of the \
             repository changed that decides how nook reaches GitHub. Look at it with git config \
             --local --list, and start the project again.",
            "main was not updated, because it has 2 commits that GitHub does not have. Push them, \
             or take in what GitHub has with git pull --rebase.",
            "main was not updated, because your changes are in the way: .env. Commit them, or \
             move them away.",
            "main was not updated, because task 7 has it checked out in its worktree. Check out \
             another branch there.",
            "main was not updated, because Git refused it: You have not concluded your merge",
            "main was not updated, because the disk of /clone has 3 MB free, and the update needs \
             up to 13 MB. Make room there, and try it again.",
            "main was not updated, because Git refused it: external filter failed. These files are \
             not as before: a, b, c, …. /update/put-back.txt has a command for each that puts it \
             back, such as cp -p /update/copies/0 /clone/a",
            "main was not updated, because an earlier update did not finish, and these files are \
             not as before: a, b, c, …. Put them back or commit them, and try it again. \
             /update/put-back.txt has a command for each that puts it back, such as cp -p \
             /update/copies/0 /clone/a",
        ]
    );
    let files = ["a", "b", "c", "d", "e"].map(str::to_owned).to_vec();
    let many = BaseRefusal {
        branch: "main".to_owned(),
        why: WhyNotUpdated::InTheWay { files },
    };
    assert!(
        many.to_string()
            .contains("in the way: a, b, c, and 2 more.")
    );
}

/// Git allows `;` and `$()` in the name of a branch.
#[test]
fn a_command_to_copy_runs_nothing_that_the_name_of_a_branch_says() {
    let refusal = BaseRefusal {
        branch: "x;$(id)'".to_owned(),
        why: WhyNotUpdated::NoBranch,
    };
    let says = refusal.to_string();
    assert!(
        says.ends_with(r"git push -u origin 'x;$(id)'\'''."),
        "{says}"
    );
}

#[test]
fn what_an_update_left_is_said_and_can_be_finished() {
    let mut left = left();
    left.files.truncate(3);
    assert_eq!(left.named(), "a, b, c");
    let status = |files: usize| {
        let mut left = left.clone();
        left.files.truncate(files);
        BaseStatus {
            unfinished: Some(left),
            ..base(0, 0)
        }
    };
    assert_eq!(
        status(1).unfinished().unwrap(),
        "An update of main did not finish, and 1 file is not as before"
    );
    assert_eq!(
        status(2).unfinished().unwrap(),
        "An update of main did not finish, and 2 files are not as before"
    );
    assert!(status(1).can_update());
    assert!(!base(0, 0).can_update());
    assert_eq!(base(0, 3).unfinished(), None);
}
