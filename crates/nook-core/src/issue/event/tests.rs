use super::IssueChange;
use super::samples::sample_change;
use crate::issue::known::KnownIssueState;

#[test]
fn every_change_of_an_issue_is_told() {
    assert_eq!(IssueChange::default().describe(), None);
    let all = "it was closed; it lost the label; \
               its title or text changed, and the task goes on with the old one; \
               it is blocked by #8, yournook/other#9 now, and the task does not wait for \
               that; it is not blocked by #4 any more";
    assert_eq!(sample_change().describe().as_deref(), Some(all));
    for (state, says) in [
        (KnownIssueState::Gone, "it was deleted or moved"),
        (KnownIssueState::NotPlanned, "it was closed as not planned"),
    ] {
        let change = IssueChange {
            state,
            ..IssueChange::default()
        };
        assert_eq!(change.describe().as_deref(), Some(says));
    }
}
