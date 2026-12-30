use super::{Allowed, MergeMethod};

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
    // One that Nook does not know.
    assert_eq!(methods([true; 3], "QUEUE"), [Merge, Squash, Rebase]);
    assert_eq!(methods([false; 3], "MERGE"), []);
}
