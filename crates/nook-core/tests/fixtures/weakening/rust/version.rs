//! Tests of versions such as `1.2.3-rc.1`, with rstest.

use rstest::{fixture, rstest};
use semantic::{Registry, Version, parse};

#[fixture]
pub fn stable() -> Version {
    parse("1.2.3").unwrap()
}

/// A `v` in front makes no difference.
#[rstest]
#[case("1.2.3", (1, 2, 3))]
#[case("0.0.1", (0, 0, 1))]
#[case::leading_v("v2.0.0", (2, 0, 0))]
fn parses_a_version(#[case] text: &str, #[case] parts: (u64, u64, u64)) {
    let version = parse(text).unwrap();
    assert_eq!(version.parts(), parts);
    assert!(version.is_stable());
}

/// The error says what is wrong.
#[rstest]
#[case::empty("")]
#[case::letters("a.b.c")]
#[should_panic(expected = "too large")]
#[case::too_large("99999999999999999999.0.0")]
fn refuses_what_is_no_version(#[case] text: &str) {
    let error = parse(text).unwrap_err();
    assert!(error.to_string().contains("not a version"), "{error}");
}

/// Every suffix comes before the version itself.
#[rstest]
fn a_suffix_makes_a_version_unstable(
    stable: Version,
    #[values("rc.1", "beta", "alpha.2")] suffix: &str,
    #[values(1, 2)] major: u64,
) {
    let version = stable.with_major(major).with_suffix(suffix);
    assert!(!version.is_stable());
    assert!(version < stable.with_major(major));
}

/// The registry is one in memory.
#[rstest]
#[case::newest("^1", "1.9.0")]
#[case::exact("=1.2.3", "1.2.3")]
#[tokio::test]
async fn finds_a_version_in_the_registry(#[case] wanted: &str, #[case] found: &str) {
    let registry = Registry::in_memory(&["1.2.3", "1.9.0", "2.0.0"]).await;
    assert_eq!(registry.find(wanted).await.unwrap().to_string(), found);
}
