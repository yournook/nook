//! `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date` says what follows from each.

use serde_json::{Value, json};

use super::{Repository, UpToDateRule};

fn classic(strict: bool) -> Value {
    json!({ "requiresStatusChecks": true, "requiresStrictStatusChecks": strict })
}

fn ruleset(strict: bool) -> Value {
    json!({
        "type": "REQUIRED_STATUS_CHECKS",
        "parameters": { "strictRequiredStatusChecksPolicy": strict },
    })
}

fn rules(nodes: &[Value], has_more: bool) -> Value {
    json!({ "pageInfo": { "hasNextPage": has_more }, "nodes": nodes })
}

fn answer(permission: &str, protection: &Value, rules: &Value) -> UpToDateRule {
    let answer = json!({
        "viewerPermission": permission,
        "ref": { "branchProtectionRule": protection, "rules": rules },
    });
    serde_json::from_value::<Repository>(answer).unwrap().rule()
}

#[test]
fn either_kind_of_rule_requires_it() {
    let none = rules(&[], false);
    for permission in ["ADMIN", "WRITE"] {
        let of = |protection, rules| answer(permission, &protection, &rules);
        assert_eq!(of(classic(true), none.clone()), UpToDateRule::Required);
        let strict = rules(&[ruleset(false), ruleset(true)], false);
        assert_eq!(of(classic(false), strict.clone()), UpToDateRule::Required);
        assert_eq!(of(Value::Null, strict), UpToDateRule::Required);
        let strict = rules(&[ruleset(true)], true);
        assert_eq!(of(Value::Null, strict), UpToDateRule::Required);
        let both = rules(&[ruleset(false)], false);
        assert_eq!(of(classic(false), both), UpToDateRule::NotRequired);
    }
    // GitHub ignores it without a check.
    let without_checks =
        json!({ "requiresStatusChecks": false, "requiresStrictStatusChecks": true });
    let rule = answer("ADMIN", &without_checks, &none);
    assert_eq!(rule, UpToDateRule::NotRequired);
}

#[test]
fn what_github_does_not_show_is_not_missing() {
    let none = rules(&[], false);
    let other = json!({ "type": "DELETION", "parameters": null });
    let hidden = json!({ "type": "REQUIRED_STATUS_CHECKS", "parameters": null });
    assert_eq!(
        answer("ADMIN", &Value::Null, &rules(&[other], false)),
        UpToDateRule::NotRequired
    );
    let unknown = [
        ("only an admin sees the classic one", "WRITE", none),
        ("no rulesets", "ADMIN", Value::Null),
        ("more rules", "ADMIN", rules(&[ruleset(false)], true)),
        (
            "a rule without its parameters",
            "ADMIN",
            rules(&[hidden], false),
        ),
        (
            "a rule that is hidden",
            "ADMIN",
            rules(&[Value::Null], false),
        ),
    ];
    for (case, permission, rules) in unknown {
        let rule = answer(permission, &Value::Null, &rules);
        assert_eq!(rule, UpToDateRule::Unknown, "{case}");
    }
    let no_branch = json!({ "viewerPermission": "ADMIN", "ref": null });
    let no_branch: Repository = serde_json::from_value(no_branch).unwrap();
    assert_eq!(no_branch.rule(), UpToDateRule::Unknown);
}
