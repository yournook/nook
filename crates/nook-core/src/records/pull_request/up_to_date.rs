//! Whether a pull request has to have the last commit of its base branch before GitHub merges it.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::Error;
use crate::repository::github::{GitHub, is_rate_limit, nullable};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpToDateRule {
    Required,
    NotRequired,
    /// GitHub does not show all of the rules to this login.
    Unknown,
}

impl GitHub<'_> {
    /// The last commit of the branch `base`, as GitHub names it now.
    pub(crate) fn tip(&self, base: &str) -> Result<String, Error> {
        let name = json!(format!("refs/heads/{base}"));
        let fields = format!("tip: ref(qualifiedName: {name}) {{ target {{ oid }} }}");
        let found = self.query::<Tip>(&fields, "")?;
        let found = found.and_then(|found| found.tip);
        found
            .map(|branch| branch.target.oid)
            .ok_or_else(|| Error::other(format!("GitHub shows no branch {base}")))
    }

    /// Asks for the classic protection of the branch `base` and for the rulesets of the repository
    /// and of its organization.
    pub(crate) fn up_to_date_rule(&self, base: &str) -> Result<UpToDateRule, Error> {
        let name = json!(format!("refs/heads/{base}"));
        let fields = format!(
            "viewerPermission ref(qualifiedName: {name}) {{ \
             branchProtectionRule {{ requiresStatusChecks requiresStrictStatusChecks }} \
             rules(first: 100) {{ pageInfo {{ hasNextPage }} nodes {{ type parameters {{ \
             ... on RequiredStatusChecksParameters {{ strictRequiredStatusChecksPolicy }} }} }} }} }}"
        );
        match self.query::<Repository>(&fields, "") {
            Ok(found) => Ok(found.map_or(UpToDateRule::Unknown, |it| it.rule())),
            Err(error) if is_rate_limit(&error) => Err(error),
            // Nobody has to have the right to read the rules.
            Err(Error::GitHub { .. } | Error::NoAccessToRepository { .. }) => {
                Ok(UpToDateRule::Unknown)
            }
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Tip {
    #[serde(deserialize_with = "nullable")]
    tip: Option<TipOfBranch>,
}

#[derive(Debug, Deserialize)]
struct TipOfBranch {
    target: Commit,
}

#[derive(Debug, Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    #[serde(deserialize_with = "nullable")]
    viewer_permission: Option<String>,
    #[serde(rename = "ref", deserialize_with = "nullable")]
    branch: Option<Branch>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Branch {
    #[serde(deserialize_with = "nullable")]
    branch_protection_rule: Option<Protection>,
    #[serde(deserialize_with = "nullable")]
    rules: Option<Rules>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Protection {
    requires_status_checks: bool,
    requires_strict_status_checks: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    page_info: PageInfo,
    nodes: Vec<Option<Rule>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
}

#[derive(Debug, Deserialize)]
struct Rule {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    parameters: Option<Value>,
}

impl Repository {
    fn rule(&self) -> UpToDateRule {
        let Some(branch) = &self.branch else {
            return UpToDateRule::Unknown;
        };
        let classic = match &branch.branch_protection_rule {
            Some(rule) => Some(rule.requires_status_checks && rule.requires_strict_status_checks),
            // GitHub says the same of a rule that it hides, which it does not from an admin.
            None if self.viewer_permission.as_deref() == Some("ADMIN") => Some(false),
            None => None,
        };
        let in_rulesets = branch.rules.as_ref().and_then(Rules::are_strict);
        match (classic, in_rulesets) {
            (Some(true), _) | (_, Some(true)) => UpToDateRule::Required,
            (Some(false), Some(false)) => UpToDateRule::NotRequired,
            _ => UpToDateRule::Unknown,
        }
    }
}

impl Rules {
    /// `None` if one that is not readable could be strict.
    fn are_strict(&self) -> Option<bool> {
        let is_strict = |rule: &Option<Rule>| match rule {
            Some(rule) if rule.kind == "REQUIRED_STATUS_CHECKS" => {
                let parameters = rule.parameters.as_ref();
                parameters?
                    .get("strictRequiredStatusChecksPolicy")?
                    .as_bool()
            }
            Some(_) => Some(false),
            None => None,
        };
        let each: Vec<_> = self.nodes.iter().map(is_strict).collect();
        if each.contains(&Some(true)) {
            return Some(true);
        }
        (!self.page_info.has_next_page && !each.contains(&None)).then_some(false)
    }
}

#[cfg(test)]
mod tests;
