use super::{MAX_DEPTH, RustTest, tests_in};

fn found(source: &str) -> Vec<(String, u32, usize)> {
    let tests = tests_in(source).unwrap();
    let summary = |test: RustTest| (test.name, test.line, test.assertions);
    tests.into_iter().map(summary).collect()
}

#[test]
fn tests_are_found_by_their_attribute_in_modules_and_macros() {
    let source = r#"#!/usr/bin/env cargo
//! Docs.
#![allow(dead_code)]
fn not_a_test() { assert!(true); }
#[cfg(test)]
mod tests {
    /// Docs.
    #[test]
    pub(crate) fn adds() -> Result<(), Error> { assert!(a); Ok(()) }
    mod inner {
        #[tokio::test(flavor = "current_thread")]
        #[allow(unused)]
        async fn waits() {}
    }
    proptest! {
        #![proptest_config(x)]
        #[test]
        fn holds(x in 0..9) { prop_assert!(x < 9); prop_assert_eq!(x, x); }
    }
    macro_rules! case {
        ($name:ident) => { #[test] fn $name() { assert!(b); } };
    }
    #[test_log::test]
    fn logs() {}
    #[test]
    const X: u8 = 1;
    fn helper() {}
}
"#;
    let expected = [
        ("tests::adds", 9, 1),
        ("tests::inner::waits", 13, 0),
        ("tests::holds", 18, 2),
        ("tests::$name", 21, 1),
        ("tests::logs", 24, 0),
    ];
    assert_eq!(
        found(source),
        expected.map(|(name, line, count)| (name.to_owned(), line, count))
    );
}

#[test]
fn a_function_of_quickcheck_is_a_test_whose_result_is_an_assertion() {
    let source = r"
#[quickcheck] fn a(x: u8) -> bool { assert!(x); x == x }
#[quickcheck_macros::quickcheck] fn b<T: X>(x: T) { assert!(x); }
#[test] fn c() -> Result<(), Error> { Ok(()) }
quickcheck! {
    fn d(x: u8) -> bool { fn helper() {} x == x }
    #[ignore] #[test] fn e(x: u8) -> TestResult { f(x) }
}
quickcheck::quickcheck! { fn f(x: u8) -> bool { x == x } }
macro_rules! quickcheck { () => { fn g() -> bool { true } } }
other! { fn h(x: u8) -> bool { quickcheck; { fn i() {} } } }
";
    let expected = [
        ("a", 2, 2),
        ("b", 3, 1),
        ("c", 4, 0),
        ("d", 6, 1),
        ("e", 7, 1),
        ("f", 9, 1),
    ];
    assert_eq!(
        found(source),
        expected.map(|(name, line, count)| (name.to_owned(), line, count))
    );
    let tests = tests_in(source).unwrap();
    let ignored: Vec<_> = tests.iter().filter(|t| t.is_ignored).collect();
    assert_eq!(ignored.len(), 1);
    assert_eq!(ignored[0].name, "e");
    assert!(tests.iter().all(|test| test.conditions.is_empty()));
}

#[test]
fn a_function_with_several_attributes_that_make_a_test_is_one_test() {
    for attributes in [
        "#[rstest] #[tokio::test]",
        "#[test] #[quickcheck]",
        "#[test_case(1)] #[test_case(2)] #[tokio::test]",
    ] {
        let source = format!("{attributes} fn a() {{}}");
        assert_eq!(found(&source), [("a".to_owned(), 1, 0)], "{attributes}");
    }
}

#[test]
fn assertions_are_counted_wherever_they_are_in_the_body() {
    for (body, count) in [
        ("assert!(a); assert_eq!(b, c); debug_assert!(d);", 3),
        ("for x in y { if z { insta::assert_snapshot!(x) } }", 1),
        ("check(|| assert_ne!(a, b)); vec![{ assert!(c) }];", 2),
        (
            "let Ok(a) = b else { panic!() }; match c { _ => unreachable!() }",
            2,
        ),
        (
            "fixture.assert_passed(1); assert_found(2); assert_send::<T>();",
            3,
        ),
        ("a.unwrap(); b.expect(\"c\"); d?;", 0),
        (
            "fn assert_it() {} let assert = 1; assert_cmd::run(); assert != 2;",
            0,
        ),
        ("// assert!(a);\n \"assert!(b)\";", 0),
    ] {
        let source = format!("#[test] fn a() {{ {body} }}");
        assert_eq!(found(&source)[0].2, count, "{body}");
    }
}

#[test]
fn the_attributes_say_whether_a_test_runs() {
    for (attributes, is_ignored, conditions, should_panic) in [
        ("#[test]", false, &[][..], false),
        (
            "#[should_panic(expected = \"a\")] #[test]",
            false,
            &[],
            true,
        ),
        ("#[test] #[ignore = \"slow\"]", true, &[], false),
        (
            "#[cfg_attr(miri, ignore)] #[test]",
            false,
            &["cfg_attr(miri, ignore)"],
            false,
        ),
        (
            "#[cfg_attr(all(b, a), test, ignore)]",
            false,
            &["cfg_attr(all(a, b), ignore)", "cfg_attr(all(a, b), test)"],
            false,
        ),
        (
            "#[test] #[cfg(all(test, unix, not(miri),))]",
            false,
            &["unix", "not(miri)"],
            false,
        ),
        (
            "#[cfg_attr(a, cfg_attr(b, cfg(c)))] #[test]",
            false,
            &["cfg_attr(a, b, cfg(c))"],
            false,
        ),
    ] {
        let tests = tests_in(&format!("{attributes} fn a() {{}}")).unwrap();
        let test = &tests[0];
        assert_eq!(test.conditions, conditions, "{attributes}");
        let found = (test.is_ignored, test.should_panic);
        assert_eq!(found, (is_ignored, should_panic), "{attributes}");
    }
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    assert_eq!(
        tests_in("\nfn a() {\n").unwrap_err(),
        "it is not valid Rust near line 2"
    );
    let deep = format!("{}{}", "(".repeat(1_000_000), ")".repeat(1_000_000));
    // The usual stack of a thread, which a function that calls itself would exhaust.
    let thread = std::thread::Builder::new().stack_size(2 << 20);
    let said = thread
        .spawn(move || tests_in(&deep).unwrap_err())
        .unwrap()
        .join();
    assert_eq!(said.unwrap(), "its brackets are nested too deeply");
    let long = "a".repeat(1024 * 1024);
    let tests = "#[test] fn a() {}\n".repeat(16);
    assert_eq!(
        tests_in(&format!("#![cfg({long})]\n{tests}")).unwrap_err(),
        "its tests have too many conditions"
    );
}

#[test]
fn brackets_can_be_nested_up_to_the_limit() {
    let nested = |depth| format!("{}{}", "(".repeat(depth), ")".repeat(depth));
    assert!(tests_in(&nested(MAX_DEPTH)).is_ok());
    assert!(tests_in(&nested(MAX_DEPTH + 1)).is_err());
}

#[test]
fn the_first_line_of_a_script_need_not_be_rust() {
    let source = "#!/usr/bin/env -S sh -c 'cargo script'\n#[test] fn a() {}";
    assert_eq!(found(source), [("a".to_owned(), 2, 0)]);
    let source = "#! [allow(unused)]\n#[test] fn a() {}";
    assert_eq!(found(source), [("a".to_owned(), 2, 0)]);
}

#[test]
fn the_value_of_an_attribute_is_not_its_name() {
    assert_eq!(found("#[version = latest] fn a() {}"), []);
}

#[test]
fn the_arguments_of_a_macro_are_no_condition_for_the_tests_after_it() {
    for before in ["items![cfg(unix)];", "# items [cfg(unix)];"] {
        let source = format!("{before} #[test] fn a() {{}}");
        let tests = tests_in(&source).unwrap();
        assert_eq!(tests.len(), 1, "{before}");
        assert_eq!(tests[0].conditions, [""; 0], "{before}");
    }
}
