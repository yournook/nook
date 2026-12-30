use proptest::collection::vec;
use proptest::prelude::*;

use crate::pattern::PathPattern;

#[test]
fn two_patterns_overlap_if_a_file_can_match_both() {
    let rows = [
        ("src/**", "**/*.rs", true),
        ("src/**", "src/a/b.rs", true),
        ("src/**", "docs/**", false),
        ("src", "src/a.rs", true),
        ("src/", "src", true),
        ("src", "src2", false),
        ("docs/*", "docs/a.md", true),
        ("docs/*", "docs/spec/", false),
        ("docs/*", "docs/*/a.md", false),
        ("docs/spec/**", "docs/**/a.md", true),
        ("**/a/**/b.rs", "x/**/y/b.rs", true),
        // A pattern also matches what is below a directory, here `a.rs/b.rs`.
        ("**/a.rs", "**/b.rs", true),
        ("src/a.rs", "src/b.rs", false),
        ("**", "a", true),
        ("*.md", "*.rs", false),
        ("*.md", "a*", true),
        ("a*b*c", "*xbyc", true),
        ("a*b", "a*c", false),
        ("a?.md", "ab.md", true),
        ("a?.md", "a.md", false),
        ("v[12]/a", "v2/a", true),
        ("v[12]/a", "v3/a", false),
        ("v[!12]/a", "v2/a", false),
        ("v[!12]/a", "v3/a", true),
        // A directory whose name contains a glob character.
        ("app/[[]id[]]/**", "app/[[]id[]]/page.tsx", true),
        ("app/[[]id[]]/**", "app/users/**", false),
        // It is not sure, so it counts as one.
        ("v[ab]", "v[cd]", true),
        // A `/` in a class does not end the part.
        ("v[a/b]c", "vac", true),
        ("README.md", "readme.MD", true),
        ("É.md", "é.md", true),
        ("仕様/*.md", "仕様/画面.md", true),
        ("仕様/*.md", "設計/*.md", false),
    ];
    for (one, two, overlap) in rows {
        let [a, b]: [PathPattern; 2] = [one, two].map(|text| text.parse().unwrap());
        assert_eq!(a.may_overlap(&b), overlap, "{one:?} and {two:?}");
        assert_eq!(b.may_overlap(&a), overlap, "{two:?} and {one:?}");
    }
}

/// Patterns of few letters, so that two of them often match the same path. Some texts
/// are none.
fn pattern() -> impl Strategy<Value = String> {
    let part = prop_oneof![
        1 => Just("**".to_owned()),
        4 => r"([ab?]|\[a\]|\[!a\]|\*[ab]){1,2}\*?",
    ];
    (vec(part, 1..4), any::<bool>())
        .prop_map(|(parts, below)| parts.join("/") + if below { "/" } else { "" })
}

proptest! {
    #[test]
    fn no_path_that_two_patterns_match_is_overlooked(
        one in pattern(),
        two in pattern(),
        paths in vec("[ab]{1,2}(/[ab]{1,2}){0,3}", 8),
    ) {
        if let (Ok(one), Ok(two)) = (one.parse::<PathPattern>(), two.parse::<PathPattern>()) {
            for path in paths {
                let is_shared = one.matches(&path) && two.matches(&path);
                prop_assert!(
                    !is_shared || one.may_overlap(&two),
                    "{one} and {two} match {path}"
                );
            }
        }
    }
}
