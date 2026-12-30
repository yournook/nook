use nook_protocol::event::{DiffSummary, Signal, Subject};

use super::super::Facts;
use super::super::tests::facts;
use super::detect;
use crate::run::rust_tests::{RustFile, tests_in};

/// The signals for files given as path, content before, and content after.
fn signals(files: &[(&str, &str, &str)]) -> Vec<Signal> {
    let files: Vec<RustFile> = files
        .iter()
        .map(|(path, before, after)| RustFile {
            path: (*path).to_owned(),
            before: tests_in(before).map(Into::into),
            after: tests_in(after).map(Into::into),
        })
        .collect();
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    facts(&changes, |facts| {
        detect(&Facts {
            rust_files: &files,
            ..*facts
        })
    })
}

/// The line and the detail of each signal, which are all about one test.
fn found(files: &[(&str, &str, &str)]) -> Vec<(u32, String)> {
    signals(files)
        .into_iter()
        .map(|signal| match signal.subject {
            Some(Subject::File {
                line: Some(line), ..
            }) => (line, signal.detail),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[track_caller]
fn assert_found(before: &str, after: &str, expected: &[(u32, &str)]) {
    let found = found(&[("a.rs", before, after)]);
    let found: Vec<_> = found.iter().map(|(line, text)| (*line, &**text)).collect();
    assert_eq!(found, expected, "{after}");
}

const TEST: &str = "#[test]\nfn adds() { assert!(a); assert_eq!(b, c); }";

#[test]
fn each_way_to_weaken_a_test_is_named() {
    for (after, line, detail) in [
        ("", 2, "the test adds was removed from a.rs:2"),
        (
            "fn adds() { assert!(a); assert_eq!(b, c); }",
            2,
            "the test adds was removed from a.rs:2",
        ),
        (
            "\n#[test]\nfn adds() { assert!(a); }",
            3,
            "the test adds at a.rs:3 has 1 assertion instead of 2",
        ),
        (
            "#[test]\n#[ignore = \"slow\"]\nfn adds() {}",
            3,
            "the test adds at a.rs:3 is now ignored and has 0 assertions instead of 2",
        ),
        (
            "#[test]\n#[cfg(any())]\nfn adds() { assert!(a); assert_eq!(b, c); }",
            3,
            "the test adds at a.rs:3 now runs only under a condition",
        ),
        (
            "#[test]\n#[should_panic]\nfn adds() { assert!(a); assert_eq!(b, c); }",
            3,
            "the test adds at a.rs:3 is now #[should_panic]",
        ),
    ] {
        assert_found(TEST, after, &[(line, detail)]);
    }
    assert_found(
        "#[test] #[should_panic] fn fails() { f(); }",
        "#[test] fn fails() {}",
        &[(1, "the test fails at a.rs:1 is no longer #[should_panic]")],
    );
    assert_found(
        "#[test] #[cfg_attr(miri, ignore)] fn slow() {}",
        "#[test] #[ignore] fn slow() {}",
        &[(1, "the test slow at a.rs:1 is now ignored")],
    );
}

#[test]
fn a_new_condition_of_a_test_its_modules_or_its_file_is_named() {
    let condition = "now runs only under a condition";
    let another = "now runs only under another condition";
    for (before, after, how) in [
        (
            "#[test] fn a() {}",
            "#![cfg(any())] #[test] fn a() {}",
            condition,
        ),
        (
            "#[test] fn a() {}",
            "#![cfg_attr(all(), cfg(any()))] #[test] fn a() {}",
            condition,
        ),
        (
            "#[test] fn a() {}",
            "#[test] fn a() { #![cfg(any())] }",
            condition,
        ),
        (
            "#[test] fn a() {}",
            "#[test] #[r#cfg(any())] fn a() {}",
            condition,
        ),
        (
            "#[test] fn a() {}",
            "#[test] fn a() { #![ignore] }",
            "is now ignored",
        ),
        (
            "#[test] fn a() {}",
            "#[cfg_attr(any(), test)] fn a() {}",
            condition,
        ),
        (
            "proptest! { #[test] fn a() {} }",
            "#[cfg(any())] proptest! { #[test] fn a() {} }",
            condition,
        ),
        (
            "#[cfg(test)] mod t { #[test] fn a() {} }",
            "#[cfg(test)] #[cfg(any())] mod t { #[test] fn a() {} }",
            condition,
        ),
        (
            "#[cfg(test)] mod t { #[test] fn a() {} }",
            "#[cfg(all(test, any()))] mod t { #[test] fn a() {} }",
            condition,
        ),
        (
            "#[cfg(test)] mod t { #[test] fn a() {} }",
            "#[cfg(not(test))] mod t { #[test] fn a() {} }",
            condition,
        ),
        (
            "mod t { mod u { #[test] fn a() {} } }",
            "mod t { #![cfg(any())] mod u { #[test] fn a() {} } }",
            condition,
        ),
        (
            "#[test] #[cfg(unix)] fn a() {}",
            "#[test] #[cfg(any())] fn a() {}",
            another,
        ),
        (
            "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
            "#[cfg(all(test, any()))] mod t { #[test] fn a() {} }",
            another,
        ),
        (
            "#[test] #[cfg_attr(miri, ignore)] fn a() {}",
            "#[test] #[cfg_attr(all(), ignore)] fn a() {}",
            another,
        ),
        (
            "#[test] #[cfg_attr(miri, ignore)] fn a() {}",
            "#[test] #[cfg_attr(miri, cfg(any()))] fn a() {}",
            another,
        ),
    ] {
        let found = found(&[("a.rs", before, after)]);
        assert_eq!(found.len(), 1, "{after}: {found:?}");
        assert!(found[0].1.ends_with(how), "{after}: {found:?}");
    }
}

#[test]
fn a_condition_that_stays_or_goes_is_no_signal() {
    for (before, after) in [
        (
            "#[cfg(test)] mod t { #[test] fn a() { f() } }",
            "#[cfg(test)]\nmod t {\n #[test]\n fn a() { g() }\n}",
        ),
        (
            "#[cfg(all(test, any(unix, feature = \"x\")))] mod t { #[test] fn a() {} }",
            "#[cfg(all(\n    test,\n    any(\n        feature=\"x\", // Why.\n        unix,\n    ),\n))]\n\
             mod t { #[test] fn a() { f() } }",
        ),
        (
            "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
            "#[cfg(test)] mod t { #[cfg(unix)] mod u { #[test] fn a() {} } }",
        ),
        (
            "#![cfg(unix)] #[test] fn a() {}",
            "#[cfg(unix)] mod t { #[test] fn a() {} }",
        ),
        (
            "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
            "#[cfg(test)] mod t { #[test] fn a() {} }",
        ),
        (
            "#[test] fn a() {}",
            "#[cfg(test)] mod t { #[test] fn a() {} }",
        ),
        (
            "#[cfg_attr(miri, ignore = \"slow\")] #[test] fn a() {}",
            "#[cfg_attr(miri, ignore = \"very slow\")] #[test] fn a() {}",
        ),
        (
            "#[cfg(unix)] mod t { #[test] fn a() {} } #[cfg(windows)] mod t { #[test] fn a() {} }",
            "#[cfg(windows)] mod t { #[test] fn a() {} } #[cfg(unix)] mod t { #[test] fn a() {} }",
        ),
        (
            "#[cfg(unix)] use a::b; #[cfg(unix)] fn c() {} #[test] fn a() {}",
            "#[cfg(any())] use a::b; #[cfg(any())] fn c() {} #[test] fn a() {}",
        ),
    ] {
        assert_found(before, after, &[]);
    }
}

#[test]
fn a_test_that_shows_as_much_as_before_is_no_signal() {
    for after in [
        "// Moved down.\n#[test]\nfn adds() {\n    assert!(a);\n    assert_eq!(b, c);\n}\n",
        "#[test] fn adds() { assert!(a); assert_eq!(b, c); assert!(d); }",
        "#[tokio::test] async fn adds() { assert!(a); assert_eq!(b, d); }",
        "#[test] fn adds_two() { assert!(a); assert_eq!(b, c); }",
        "mod tests { #[test] fn adds() { assert!(a); assert_eq!(b, c); } }",
        "#[test] fn other() {} #[test] fn adds() { assert!(a); assert_eq!(b, c); }",
    ] {
        assert_found(TEST, after, &[]);
    }
    assert_found("#[test] #[ignore] fn a() {}", "#[test] fn a() {}", &[]);
}

#[test]
fn a_renamed_test_with_other_code_is_a_removed_one() {
    assert_found(
        TEST,
        "#[test] fn adds_two() { assert!(a); assert_eq!(b, d); }",
        &[(2, "the test adds was removed from a.rs:2")],
    );
}

#[test]
fn one_new_test_stands_for_only_one_removed_test() {
    assert_found(
        "#[test] fn a() { f() }\n#[test] fn b() { f() }",
        "#[test] fn c() { f() }",
        &[(2, "the test b was removed from a.rs:2")],
    );
}

const CASES: &str = "#[rstest]\n#[case(1)]\n#[case::two(2)]\n#[case(3)]\n\
     fn adds(#[case] n: u8) { assert!(n); }";

#[test]
fn a_case_that_is_gone_or_weaker_is_named_with_its_line() {
    for (old, new, expected) in [
        (
            "#[case(1)]\n",
            "",
            &[(2, "a case of the test adds was removed from a.rs:2")][..],
        ),
        (
            "#[case::two(2)]\n",
            "",
            &[(3, "the case two of the test adds was removed from a.rs:3")],
        ),
        (
            "#[case::two(2)]",
            "#[case::six(6)]",
            &[(3, "the case two of the test adds was removed from a.rs:3")],
        ),
        (
            "#[case(3)]",
            "#[ignore]\n#[case(3)]",
            &[(5, "a case of the test adds at a.rs:5 is now ignored")],
        ),
        (
            "#[case::two(2)]",
            "#[should_panic]\n#[case::two(2)]",
            &[(
                4,
                "the case two of the test adds at a.rs:4 is now #[should_panic]",
            )],
        ),
        // What is true for all cases is said once, but does not hide a case.
        (
            "#[case(3)]\nfn adds(#[case] n: u8) { assert!(n); }",
            "fn adds(#[case] n: u8) {}",
            &[
                (4, "the test adds at a.rs:4 has 0 assertions instead of 1"),
                (4, "a case of the test adds was removed from a.rs:4"),
            ],
        ),
        (
            "#[case(3)]\n",
            "#[ignore]\n",
            &[(5, "the test adds at a.rs:5 is now ignored")],
        ),
    ] {
        assert_found(CASES, &CASES.replace(old, new), expected);
    }
    let ignored = format!("#[case(0)] {}", CASES.replace("fn", "#[ignore]\nfn"));
    assert_found(
        &ignored,
        &ignored.replace("#[case::two(2)]\n", ""),
        &[(3, "the case two of the test adds was removed from a.rs:3")],
    );
}

#[test]
fn a_case_that_only_changed_its_place_its_name_or_its_arguments_is_no_signal() {
    let ignored = CASES.replace("#[case(3)]", "#[ignore]\n#[case(3)]");
    for (before, old, new) in [
        (
            CASES,
            "#[case(1)]\n#[case::two(2)]",
            "#[case::two(2)]\n#[case(1)]",
        ),
        (CASES, "::two", "::pair"),
        (CASES, "::two", ""),
        (CASES, "(2)", "(4)"),
        (CASES, "#[case(1)]", "#[case(0)]\n#[case(1)]"),
        (CASES, "fn adds", "fn sums"),
        (&ignored, "#[ignore]\n", ""),
        // The ignored one is still the same.
        (
            &ignored,
            "#[case(1)]\n#[case::two(2)]\n#[ignore]\n#[case(3)]",
            "#[ignore]\n#[case(3)]\n#[case(1)]\n#[case::two(2)]",
        ),
    ] {
        assert_found(before, &before.replace(old, new), &[]);
    }
}

#[test]
fn a_test_that_gets_cases_must_have_one_that_runs() {
    let plain = "#[test] fn a() { f() }";
    assert_found(
        plain,
        "#[rstest] #[case(1)] #[ignore] #[case(2)] fn a() {}",
        &[],
    );
    for after in [
        "#[rstest] #[ignore] #[case(1)] fn a() {}",
        "#[test_case(1 => ignore 2)] #[cfg_attr(miri, test_case(2))] fn a() {}",
    ] {
        let detail = "the test a at a.rs:1 now has only cases that are ignored or run \
                      under a condition";
        assert_found(plain, after, &[(1, detail)]);
    }
}

#[test]
fn a_test_that_is_renamed_or_moved_keeps_its_cases() {
    let fewer = CASES.replace("#[case(1)]\n", "");
    assert_found(
        CASES,
        &fewer.replace("adds", "sums"),
        &[(5, "the test adds was removed from a.rs:5")],
    );
    assert_eq!(
        told(&[("a.rs", CASES, ""), ("b.rs", "", CASES)]),
        [
            "1 test moved to another file with the same code",
            "adds from a.rs:5 to b.rs:5",
        ]
    );
    assert_eq!(
        told(&[("a.rs", CASES, ""), ("b.rs", "", &fewer)]),
        [
            "the test adds was removed from a.rs:5 and one with the same name added at \
          b.rs:4, which has fewer or weaker cases"
        ]
    );
}

/// The detail of each signal, and after that of moved tests one line for each.
fn told(files: &[(&str, &str, &str)]) -> Vec<String> {
    let mut told = Vec::new();
    for signal in signals(files) {
        told.push(signal.detail);
        if let Some(Subject::MovedTests { tests }) = signal.subject {
            told.extend(tests.iter().map(ToString::to_string));
        }
    }
    told
}

#[test]
fn a_test_that_moved_and_is_weaker_or_has_other_code_names_both_places() {
    for (after, rest) in [
        (
            "\nmod tests { #[test] fn adds() { assert!(a); } }",
            ", which has 1 assertion instead of 2",
        ),
        (
            "#[test] #[ignore]\nfn adds() { assert!(a); assert_eq!(b, c); }",
            ", which is now ignored",
        ),
        (
            "#[cfg(any())] #[test]\nfn adds() { assert!(a); assert_eq!(b, c); }",
            ", which now runs only under a condition",
        ),
        ("#[test]\nfn adds() { assert!(a); assert_eq!(b, d); }", ""),
    ] {
        let found = found(&[("a.rs", TEST, ""), ("b.rs", "", after)]);
        let detail = format!(
            "the test adds was removed from a.rs:2 \
             and one with the same name added at b.rs:2{rest}"
        );
        assert_eq!(found, [(2, detail)]);
    }
}

#[test]
fn tests_that_moved_with_the_same_code_are_one_signal_that_names_each() {
    let two = "mod tests {\n#[test] fn a() { f() }\n#[test] fn b() { g() }\n}";
    assert_eq!(
        told(&[("a.rs", two, ""), ("b.rs", "", two)]),
        [
            "2 tests moved to another file with the same code",
            "tests::a from a.rs:2 to b.rs:2",
            "tests::b from a.rs:3 to b.rs:3",
        ]
    );
    assert_eq!(
        told(&[
            ("a.rs", two, ""),
            ("b.rs", "", "#[test] fn b() { g() }"),
            ("c.rs", "", "\n#[test] fn a() {\n    f()\n}"),
        ]),
        [
            "2 tests moved to 2 other files with the same code",
            "tests::a from a.rs:2 to c.rs:2",
            "tests::b from a.rs:3 to b.rs:1",
        ]
    );
    assert_eq!(
        told(&[("a.rs", TEST, ""), ("b.rs", "", TEST)]),
        [
            "1 test moved to another file with the same code",
            "adds from a.rs:2 to b.rs:2",
        ]
    );
}

#[test]
fn a_test_that_moved_is_told_from_others_with_the_same_name() {
    let (f, g) = ("#[test] fn a() { f() }", "#[test] fn a() { g() }");
    assert_eq!(
        told(&[
            ("a.rs", f, ""),
            ("b.rs", g, ""),
            ("c.rs", "", g),
            ("d.rs", "", f)
        ]),
        [
            "2 tests moved to 2 other files with the same code",
            "a from a.rs:1 to d.rs:1",
            "a from b.rs:1 to c.rs:1",
        ]
    );
    // The one with other code does not take the place of the one that moved.
    assert_eq!(
        told(&[("a.rs", f, ""), ("b.rs", g, ""), ("c.rs", "", g)]),
        [
            "1 test moved to another file with the same code",
            "a from b.rs:1 to c.rs:1",
            "the test a was removed from a.rs:1",
        ]
    );
}

#[test]
fn one_place_stands_for_only_one_test_that_moved() {
    assert_eq!(
        told(&[("a.rs", TEST, ""), ("b.rs", TEST, ""), ("c.rs", "", TEST)]),
        [
            "1 test moved to another file with the same code",
            "adds from a.rs:2 to c.rs:2",
            "the test adds was removed from b.rs:2",
        ]
    );
}

#[test]
fn a_test_with_another_name_in_another_file_did_not_move() {
    let renamed = TEST.replace("adds", "sums");
    assert_eq!(
        told(&[("a.rs", TEST, ""), ("b.rs", "", &renamed)]),
        ["the test adds was removed from a.rs:2"]
    );
}

#[test]
fn a_test_with_the_same_name_that_was_there_before_is_not_where_one_moved_to() {
    let found = found(&[("a.rs", TEST, ""), ("b.rs", TEST, TEST)]);
    assert_eq!(found, [(2, "the test adds was removed from a.rs:2".into())]);
}
