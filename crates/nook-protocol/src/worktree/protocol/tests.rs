use super::*;

#[test]
fn everything_that_is_left_is_named() {
    let cases = [
        (None, None, None),
        (Some("a"), None, Some("a")),
        (None, Some("b"), Some("b")),
        (Some("a"), Some("b"), Some("a; b")),
    ];
    for (before, more, expected) in cases {
        let mut problems = Problems {
            left: before.map(str::to_owned),
            ..Problems::default()
        };
        problems.add_left(more.map(str::to_owned));
        assert_eq!(problems.left.as_deref(), expected);
    }
}
