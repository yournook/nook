use nook_test_support::OTHER_AGENT;

use super::{Kind, no_sandbox};

#[test]
fn a_kind_without_a_sandbox_is_named() {
    assert_eq!(
        no_sandbox(Some(Kind::new(&OTHER_AGENT))).as_deref(),
        Some("The Other Agent has no sandbox that Nook can turn on")
    );
    assert_eq!(no_sandbox(Some(Kind::of_template())), None);
}
