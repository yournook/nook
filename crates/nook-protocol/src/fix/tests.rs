use super::FixPlan;

#[test]
fn what_the_user_adds_comes_last_and_has_a_heading() {
    let plan = FixPlan {
        faults: Vec::new(),
        pull_request: None,
        prompt: "Fix it.\n".to_owned(),
        ignored_comments: 0,
        as_of: 0,
    };
    assert_eq!(
        plan.prompt_with("Say fixed.\n"),
        "Fix it.\n\n## What the user asks for now\n\nSay fixed."
    );
}
