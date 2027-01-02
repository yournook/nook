//! Codex of `OpenAI`. Section 2 of `docs/agent-behavior.md` describes how it behaves.

mod args;
mod hook;
mod message;
mod resume;
mod sandbox;
mod tokens;
mod usage;

use std::io;

use crate::{
    Adapter, Arg, Hook, LeadContext, LeadStart, Login, ReachedLimit, Resume, RunRecords, Sandbox,
    Start, StartContext, Tokens, UsageQuery,
};

const TEMPLATE: &str = include_str!("codex/template.toml");

/// The login is in `auth.json` or in the keychain, and neither is shared.
const LOGIN: Login = Login {
    home: "CODEX_HOME",
    file: None,
    default: None,
    sign_in: &["login"],
    sign_out: Some(&["logout"]),
    signing: &[],
    shared: &[
        "config.toml",
        "hooks.json",
        "AGENTS.md",
        "AGENTS.override.md",
        "prompts",
        "rules",
        "skills",
        "plugins",
    ],
    deciding: &["CODEX_API_KEY", "CODEX_ACCESS_TOKEN"],
    check_args: |_| Ok(()),
    check_version: None,
};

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

    fn settings(&self) -> &'static str {
        ".codex"
    }

    /// Codex runs every command in its sandbox without asking, so those of the gates need no
    /// argument. Nook cannot open only this machine for it, which the template says.
    fn template(&self, _: &[&str], sandbox: &Sandbox) -> String {
        TEMPLATE
            .replace("{hosts}", &format!("{:?}", sandbox.hosts))
            .replace("{write}", &format!("{:?}", sandbox.write))
    }

    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        let mut user = context.args.to_vec();
        let mut added = hook::args(context)?;
        if let Some(wanted) = context.sandbox {
            added.extend(sandbox::turn_on(&mut user, wanted, context)?);
        }
        let resumed = resume::split(&mut user, context)?;
        let mut args = args::put_in(user, added);
        let session = resumed.map(|(session, rest)| {
            args.extend(["resume", &session].map(|arg| Arg::Nook(arg.to_owned())));
            args.extend(rest.into_iter().map(Arg::User));
            session
        });
        let (file, if_unheard) = hook::trust(context, &args::home(context.environment))?;
        Ok(Start {
            args,
            files: vec![file],
            if_unheard: Some(if_unheard),
            session,
            printed: resume::printed(context),
            ..Start::default()
        })
    }

    fn login(&self) -> Option<&'static Login> {
        Some(&LOGIN)
    }

    fn resume(&self) -> Option<Resume> {
        Some(resume::RESUME)
    }

    fn hook(&self) -> Option<Hook> {
        Some(hook::HOOK)
    }

    /// It can read everywhere, but its sandbox lets it write only in the directories that it knows.
    fn lead(&self, context: &LeadContext<'_>) -> Result<LeadStart, String> {
        let also = context.also.iter();
        let mut args: Vec<_> = also
            .flat_map(|dir| ["--add-dir", dir].map(|arg| Arg::Nook(arg.to_owned())))
            .collect();
        args.extend(context.args.iter().cloned().map(Arg::User));
        Ok(LeadStart {
            args,
            ..LeadStart::default()
        })
    }

    fn has_sandbox(&self) -> bool {
        true
    }

    fn usage(&self) -> Option<UsageQuery> {
        Some(usage::QUERY)
    }

    fn reached_limit(&self, transcript: &[u8]) -> Option<ReachedLimit> {
        usage::reached_limit(transcript)
    }

    fn tokens(&self, run: &RunRecords<'_>) -> io::Result<Tokens> {
        tokens::tokens(run)
    }

    fn last_message(&self, printed: &[u8]) -> Option<String> {
        message::last(printed)
    }
}

#[cfg(test)]
mod tests;
