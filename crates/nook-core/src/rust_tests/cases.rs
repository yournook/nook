//! The cases of a parameterized test, which each run as a test of their own.
//!
//! - rstest: each `#[case(...)]`, and each value in the `#[values(...)]` of a parameter.
//! - test-case: each `#[test_case(...)]`. A `#[test_matrix(...)]` is one case.
//!
//! The values of several parameters run in every combination. Each value is still only one
//! case here, because the combinations of a short line could fill the memory.

use proc_macro2::{Delimiter, TokenTree};

use super::{
    Attribute, RustTest, assertions, code_of, group, ignored_under, is_punct, line_of, parts,
    read_attribute,
};

/// The cases that `attributes` and `signature` make of a function. Takes the attributes that
/// belong to only one case out of `attributes`.
pub(super) fn take_cases(
    attributes: &mut Vec<Attribute>,
    signature: &[TokenTree],
) -> Vec<RustTest> {
    // rstest gives a case the attributes between the case before it and its own. Those after
    // the last case belong to all. With test-case, every attribute belongs to all. A `cfg`
    // does so with both, because the compiler reads it before either of them runs.
    let is_rstest = attributes.iter().any(|a| a.name == "rstest");
    let mut cases = Vec::new();
    let mut of_next = Vec::new();
    let mut of_all = Vec::new();
    for attribute in attributes.drain(..) {
        if attribute.makes_a_case() {
            cases.push(case(&attribute, &of_next));
            of_next.clear();
            of_all.push(attribute);
        } else if is_rstest && matches!(&*attribute.name, "ignore" | "should_panic") {
            of_next.push(attribute);
        } else {
            of_all.push(attribute);
        }
    }
    of_all.append(&mut of_next);
    *attributes = of_all;
    if is_rstest {
        cases.extend(values(signature));
    }
    cases
}

/// The case that `attribute` makes, and to which the attributes `own` belong.
fn case(attribute: &Attribute, own: &[Attribute]) -> RustTest {
    // Such as `1, 2 => 3; "adds"` of test-case, and `1, 2` of rstest.
    let arguments: Vec<TokenTree> = attribute.arguments.clone().into_iter().collect();
    let mut halves = arguments.splitn(2, |token| is_punct(Some(token), ';'));
    let given = halves.next().unwrap_or_default();
    let description = halves.next().map(code_of);
    let name = { attribute.label.clone() }
        .or_else(|| description.map(|text| text.trim_matches('"').to_owned()));

    let is_arrow = |two: &[TokenTree]| is_punct(two.first(), '=') && is_punct(two.get(1), '>');
    let arrow = given.windows(2).position(is_arrow);
    let result = arrow.map(|at| &given[at + 2..]);
    // Such as `ignore 3`, `panics "text"`, or `ignore["why"] panics "text"`.
    let says = |wanted: &str| {
        let mut start = result.unwrap_or_default().iter().take(3);
        start.any(|token| matches!(token, TokenTree::Ident(word) if word == wanted))
    };
    let panics = says("panics");

    let mut conditions = ignored_under(own);
    let condition = attribute.condition.as_ref();
    conditions.extend(condition.map(|condition| format!("cfg_attr({condition}, case)")));
    // What the function returns is compared with the result.
    let compares = usize::from(result.is_some() && !panics);
    RustTest {
        name: name.unwrap_or_default(),
        line: line_of(attribute.span),
        is_ignored: says("ignore") || says("inconclusive") || own.iter().any(Attribute::ignores),
        conditions,
        markers: Vec::new(),
        should_panic: panics || own.iter().any(|a| a.name == "should_panic"),
        assertions: assertions(attribute.arguments.clone()).max(compares),
        code: code_of(given),
        cases: Vec::new(),
    }
}

/// A case for each value in the `#[values(...)]` of a parameter in `signature`.
fn values(signature: &[TokenTree]) -> Vec<RustTest> {
    let groups = { signature.iter() }.filter_map(|t| group(Some(t), Delimiter::Parenthesis));
    let mut cases = Vec::new();
    for parameter in groups.flat_map(|group| parts(group.stream())) {
        let mut attributes = Vec::new();
        let mut rest = &parameter[..];
        while let [hash, TokenTree::Group(content), after @ ..] = rest
            && is_punct(Some(hash), '#')
        {
            read_attribute(content.stream(), None, &mut attributes);
            rest = after;
        }
        let name = rest.iter().find_map(|token| match token {
            TokenTree::Ident(name) if name != "mut" => Some(name.to_string()),
            _ => None,
        });
        let name = format!("value of {}", name.as_deref().unwrap_or("_"));
        for attribute in attributes.iter().filter(|a| a.name == "values") {
            for value in parts(attribute.arguments.clone()) {
                cases.push(RustTest {
                    name: name.clone(),
                    line: line_of(value[0].span()),
                    is_ignored: false,
                    conditions: Vec::new(),
                    markers: Vec::new(),
                    should_panic: false,
                    assertions: 0,
                    code: code_of(&value),
                    cases: Vec::new(),
                });
            }
        }
    }
    cases
}

#[cfg(test)]
mod tests {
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
}
