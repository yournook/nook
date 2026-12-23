//! Rules that projects in several languages need.

use crate::Rule;

pub(crate) const MIGRATIONS: Rule = Rule {
    paths: &["**/migrations/**"],
    reason: "Changes a database",
};

pub(crate) const CI: Rule = Rule {
    paths: &[".github/**", ".gitlab-ci.yml", ".circleci/**"],
    reason: "CI change",
};
