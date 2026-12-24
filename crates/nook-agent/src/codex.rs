//! Codex of `OpenAI`. Section 2 of `docs/agent-behavior.md` describes how it behaves, and what
//! nobody has tried with it.

mod args;
mod hook;
mod sandbox;

use crate::{Adapter, Hook, Start, StartContext};

const TEMPLATE: &str = include_str!("codex/template.toml");

#[derive(Debug)]
pub(crate) struct Codex;

impl Adapter for Codex {
    fn name(&self) -> &'static str {
        "codex"
    }

    fn title(&self) -> &'static str {
        "Codex"
    }

    fn program(&self) -> &'static str {
        "codex"
    }

    /// Codex runs every command in its sandbox without asking, so those of the gates need no
    /// argument.
    fn template(&self, _: &[&str]) -> String {
        TEMPLATE.to_owned()
    }

    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        let mut user = context.args.to_vec();
        let mut added = hook::args(context)?;
        if let Some(wanted) = context.sandbox {
            added.extend(sandbox::turn_on(&mut user, wanted, context)?);
        }
        let (args, home) = (args::put_in(user, added), args::home(context.environment));
        let (file, if_unheard) = hook::trust(context, &home)?;
        Ok(Start {
            args,
            files: vec![file],
            if_unheard: Some(if_unheard),
            ..Start::default()
        })
    }

    fn hook(&self) -> Option<Hook> {
        Some(hook::HOOK)
    }

    fn has_sandbox(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Codex;
    use crate::Adapter as _;

    #[test]
    fn the_template_names_the_permissions_that_the_sandbox_needs() {
        let root: toml::Table = Codex.template(&["cargo test"]).parse().unwrap();
        let agent = &root["agent"][0];
        assert_eq!(agent["kind"].as_str(), Some(Codex.name()));
        assert_eq!(agent["command"].as_str(), Some(Codex.program()));
        assert_eq!(agent["sandbox"].as_bool(), Some(true));
        for (key, first) in [("args", &["exec"][..]), ("interactive_args", &[])] {
            let args = agent[key].as_array().unwrap().iter();
            let args: Vec<_> = args.map(|arg| arg.as_str().unwrap()).collect();
            let rest = ["--sandbox", "workspace-write", "--", "{prompt}"];
            assert_eq!(args, [first, &rest].concat(), "{key}");
        }
    }
}
