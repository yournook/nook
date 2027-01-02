use super::{Allowed, MergeMethod, NotMerged};
use crate::Error;

#[test]
fn only_a_clear_answer_of_github_is_a_refusal() {
    let github = |detail: &str| Error::GitHub {
        detail: detail.to_owned(),
    };
    for detail in [
        "Pull Request is not mergeable (HTTP 405)",
        "Head branch was modified. Review and try the merge again. (HTTP 409)",
        "Resource not accessible by personal access token (HTTP 403)",
        "Validation Failed (HTTP 422)",
    ] {
        let why = NotMerged::by_status(github(detail));
        assert!(matches!(why, NotMerged::Refused(_)), "{why:?}");
    }
    let no_access = Error::NoAccessToRepository {
        repository: "yournook/app".to_owned(),
    };
    assert!(matches!(
        NotMerged::by_status(no_access),
        NotMerged::Refused(_)
    ));

    for detail in [
        "Bad Gateway (HTTP 502)",
        "Server Error (HTTP 500)",
        "Request Timeout (HTTP 408)",
        "Too Many Requests (HTTP 429)",
        "API rate limit exceeded for user ID 1. (HTTP 403)",
        "You have exceeded a secondary rate limit. (HTTP 403)",
        "gh was ended by signal 9",
        "stream error: stream ID 1; INTERNAL_ERROR; received from peer",
        "http2: server sent GOAWAY and closed the connection",
        "the answer cannot be read: EOF while parsing a value",
    ] {
        let why = NotMerged::by_status(github(detail));
        assert!(matches!(why, NotMerged::Unknown(_)), "{why:?}");
    }
    let lost = Error::NoAnswer {
        what: "GitHub did not answer".to_owned(),
        detail: "timed out".to_owned(),
    };
    assert!(matches!(NotMerged::by_status(lost), NotMerged::Unknown(_)));

    let moved = "Base branch was modified. Review and try the merge again. (HTTP 405)";
    let why = NotMerged::by_status(github(moved));
    assert!(matches!(why, NotMerged::BaseMoved(_)), "{why:?}");
}

#[test]
fn only_what_the_repository_allows_is_offered_with_the_default_first() {
    use MergeMethod::{Merge, Rebase, Squash};
    let methods = |[merge, squash, rebase]: [bool; 3], default: &str| {
        let allowed = Allowed {
            merge,
            squash,
            rebase,
            default: default.to_owned(),
        };
        allowed.methods()
    };
    assert_eq!(methods([true; 3], "MERGE"), [Merge, Squash, Rebase]);
    assert_eq!(methods([true; 3], "REBASE"), [Rebase, Merge, Squash]);
    assert_eq!(methods([false, true, true], "SQUASH"), [Squash, Rebase]);
    assert_eq!(methods([true, false, false], "SQUASH"), [Merge]);
    assert_eq!(methods([true; 3], "QUEUE"), [Merge, Squash, Rebase]);
    assert_eq!(methods([false; 3], "MERGE"), []);
}
