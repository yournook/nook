use super::super::{RustTest, tests_in};

/// The only test in `source`.
fn one(source: &str) -> RustTest {
    let mut tests = tests_in(source).unwrap();
    assert_eq!(tests.len(), 1, "{tests:?}");
    tests.remove(0)
}

/// The name, the line, and the code of each case.
fn cases(test: &RustTest) -> Vec<(&str, u32, &str)> {
    let cases = test.cases.iter();
    cases.map(|c| (&*c.name, c.line, &*c.code)).collect()
}

#[test]
fn the_cases_and_values_of_rstest_have_their_names_and_lines() {
    let test = one("#[rstest]\n\
         #[case(1, true)]\n\
         #[case::two(2, false)]\n\
         fn a(\n\
         #[case] mut n: u8, #[case] b: bool,\n\
         #[from(x)] #[values(3,\n4)] mut c: u8,\n\
         ) {}");
    assert_eq!((&*test.name, test.line), ("a", 4));
    let expected = [
        ("", 2, "1 , true"),
        ("two", 3, "2 , false"),
        ("value of c", 6, "3"),
        ("value of c", 7, "4"),
    ];
    assert_eq!(cases(&test), expected);
}

#[test]
fn a_label_of_a_case_is_no_attribute() {
    let test = one("#[rstest] #[case::ignore(1)] #[case::cfg(2)] fn a() {}");
    assert!(!test.is_ignored);
    assert_eq!(test.conditions, [""; 0]);
    assert_eq!(cases(&test), [("ignore", 1, "1"), ("cfg", 1, "2")]);
}

#[test]
fn rstest_gives_an_attribute_to_the_case_below_it_and_the_last_ones_to_all() {
    for (attributes, of_cases, of_all) in [
        ("#[ignore] #[case(1)] #[case(2)]", [true, false], false),
        ("#[case(1)] #[ignore] #[case(2)]", [false, true], false),
        ("#[case(1)] #[case(2)] #[ignore]", [false, false], true),
    ] {
        let ignored = one(&format!("#[rstest] {attributes} fn a() {{}}"));
        let found: Vec<bool> = ignored.cases.iter().map(|c| c.is_ignored).collect();
        assert_eq!((&*found, ignored.is_ignored), (&of_cases[..], of_all));

        let attributes = attributes.replace("ignore", "should_panic");
        let panics = one(&format!("#[rstest] {attributes} fn a() {{}}"));
        let found: Vec<bool> = panics.cases.iter().map(|c| c.should_panic).collect();
        assert_eq!((&*found, panics.should_panic), (&of_cases[..], of_all));
    }
}

#[test]
fn a_cfg_belongs_to_the_whole_test_and_a_cfg_attr_to_its_case() {
    let test = one("#[rstest] #[cfg(unix)] #[case(1)] \
         #[cfg_attr(miri, ignore)] #[case(2)] #[cfg_attr(windows, case(3))] fn a() {}");
    assert_eq!(test.conditions, ["unix"]);
    let conditions: Vec<_> = test.cases.iter().map(|c| c.conditions.join(";")).collect();
    let expected = ["", "cfg_attr(miri, ignore)", "cfg_attr(windows, case)"];
    assert_eq!(conditions, expected);
}

#[test]
fn what_test_case_expects_says_how_a_case_runs() {
    for (arguments, name, is_ignored, should_panic, assertions) in [
        ("1, 2", "", false, false, 0),
        ("1; \"a b\"", "a b", false, false, 0),
        ("1 => 2; \"a\"", "a", false, false, 1),
        ("1 => ignore 2", "", true, false, 1),
        ("1 => ignore[\"slow\"] 2", "", true, false, 1),
        ("1 => inconclusive 2", "", true, false, 1),
        ("1 => panics \"x\"", "", false, true, 0),
        ("1 => ignore[\"slow\"] panics \"x\"", "", true, true, 0),
        (
            "1 => with |x| { assert!(x); assert!(y) }",
            "",
            false,
            false,
            2,
        ),
        ("ignore, |x| match x { _ => panics }", "", false, false, 0),
        ("a == ignore, b > panics", "", false, false, 0),
    ] {
        let test = one(&format!("#[ignore] #[test_case({arguments})] fn a() {{}}"));
        assert!(test.is_ignored, "an attribute belongs to all cases");
        let [case] = &test.cases[..] else {
            panic!("{arguments}: {test:?}");
        };
        assert_eq!(
            (
                &*case.name,
                case.is_ignored,
                case.should_panic,
                case.assertions
            ),
            (name, is_ignored, should_panic, assertions),
            "{arguments}"
        );
    }
}

#[test]
fn other_names_of_the_attributes_make_cases_too() {
    for attribute in [
        "case(1)",
        "test_case::test_case(1)",
        "test_matrix(1)",
        "test_case",
    ] {
        let test = one(&format!("#[{attribute}] fn a() {{}}"));
        assert_eq!(test.cases.len(), 1, "{attribute}");
    }
}
