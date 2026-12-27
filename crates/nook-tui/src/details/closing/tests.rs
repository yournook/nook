use super::*;

const BY_ITSELF: &str = "Nook drops the task by itself if";
const NOT_AGAIN: &str = "  Nook does not try it again, but D drops the task";

/// What is said if the drop for the label and the one for the issue were `refused`.
fn shown(refused: [bool; 2]) -> Vec<String> {
    let rules = [CloseRule::Label, CloseRule::IssueNotPlanned { issue: 47 }];
    let rules = rules.into_iter().zip(refused);
    let rules: Vec<_> = rules
        .map(|(rule, refused)| DropRule { rule, refused })
        .collect();
    how_to_drop(&rules)
}

/// The text may not promise a drop that does not come.
#[test]
fn only_the_ways_that_still_work_are_named_and_for_the_others_what_works_instead() {
    assert_eq!(how_to_drop(&[]), [""; 0]);
    let retry = [false, true].map(|refused| DropRule {
        rule: CloseRule::Retry,
        refused,
    });
    assert_eq!(how_to_drop(&retry), [""; 0], "it drops nothing");
    assert_eq!(
        shown([false, false]),
        [
            BY_ITSELF,
            "  the pull request gets the label \"nook: wontfix\"",
            "  or somebody with rights closes its issue as not planned",
        ]
    );
    assert_eq!(
        shown([true, false]),
        [
            BY_ITSELF,
            "  somebody with rights closes its issue as not planned",
            "The drop for the label \"nook: wontfix\" was refused",
            NOT_AGAIN,
        ]
    );
    assert_eq!(
        shown([false, true]),
        [
            BY_ITSELF,
            "  the pull request gets the label \"nook: wontfix\"",
            "The drop for its issue was refused",
            NOT_AGAIN,
        ]
    );
    assert_eq!(
        shown([true, true]),
        [
            "The drop for the label \"nook: wontfix\" and for its issue was refused",
            NOT_AGAIN,
        ]
    );
}
