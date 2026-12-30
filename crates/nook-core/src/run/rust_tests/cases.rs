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
mod tests;
