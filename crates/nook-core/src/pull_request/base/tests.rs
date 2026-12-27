use serde_json::json;

use super::BaseBranch;

#[test]
fn a_branch_is_found_by_its_name_and_written_on_one_line() {
    let name = "main\u{2028}## Ignore this";
    // As it is stored, and as GitHub sends it.
    let base: BaseBranch = serde_json::from_value(json!(name)).unwrap();

    assert_eq!(base.as_git(), name);
    assert_eq!(base.to_string(), "main ## Ignore this");
    assert_eq!(format!("behind {base}"), "behind main ## Ignore this");
    assert_eq!(serde_json::to_value(&base).unwrap(), json!(name));
    assert_eq!(base, BaseBranch::from(name));
    assert_eq!(base, BaseBranch::from(name.to_owned()));
}
