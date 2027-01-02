//! A kind of agent that exists only in the tests.

use std::ffi::OsStr;
use std::io;

use nook_agent::{
    Adapter, Arg, Hook, Limit, LimitKind, Message, Report, RunRecords, Said, Sandbox, Start,
    StartContext, Tokens, Told, UsageQuery,
};

/// It takes only the last `--settings`, one of the settings from a file, and one from a variable.
/// So it adds something in every way that there is.
#[derive(Debug)]
pub struct OtherAgent;

pub static OTHER_AGENT: OtherAgent = OtherAgent;

impl Adapter for OtherAgent {
    fn name(&self) -> &'static str {
        "other-agent"
    }

    fn title(&self) -> &'static str {
        "The Other Agent"
    }

    fn program(&self) -> &'static str {
        "other"
    }

    fn settings(&self) -> &'static str {
        ".other-agent"
    }

    fn template(&self, commands: &[&str], _: &Sandbox) -> String {
        format!(
            "[[agent]]\nname = \"other\"\nkind = \"other-agent\"\ncommand = \"other\"\n\
             args = {commands:?}\n"
        )
    }

    fn tokens(&self, _: &RunRecords<'_>) -> io::Result<Tokens> {
        Ok(Tokens::UNKNOWN)
    }

    /// The `--settings` of the user go into those of Nook, before all other arguments. A
    /// `--settings` without a value is an error.
    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        let mut start = Start::default();
        let mut settings = vec!["nook".to_owned()];
        let mut args = context.args.iter();
        while let Some(arg) = args.next() {
            if arg == "--settings" {
                let own = args.next().ok_or("--settings has no value")?;
                settings.insert(0, own.clone());
            } else {
                start.args.push(Arg::User(arg.clone()));
            }
        }
        let hooks = context.files.join("hooks").display().to_string();
        let added = ["--settings".to_owned(), settings.join("+"), hooks];
        start.args.splice(0..0, added.map(Arg::Nook));
        let before = context.environment.get(OsStr::new("OTHER_CONFIG"));
        let before = before.map_or("none".into(), |value| value.to_string_lossy());
        let worktree = context.worktree.display();
        let variable = format!("{before}+nook in {worktree}");
        start.env.insert("OTHER_CONFIG".to_owned(), variable);
        let ask = format!("{} hook {}\n", context.nook.display(), self.name());
        start.files.push(("hooks".to_owned(), ask));
        start.if_unheard = Some("Turn its hooks on".to_owned());
        Ok(start)
    }

    /// The agent speaks the common form itself, and gets the answer on the standard output.
    fn hook(&self) -> Option<Hook> {
        Some(Hook {
            read: |input| {
                let operation = serde_json::from_slice(input).map_err(|error| error.to_string())?;
                let call = None;
                Ok(Message {
                    session: None,
                    transcript: None,
                    can_be_told: true,
                    said: Said::Asks { call, operation },
                })
            },
            tell: |answer| Told {
                stdout: serde_json::to_string(answer).expect("an answer is JSON"),
                ..Told::default()
            },
            inform: |_, news| Told {
                stdout: news.to_owned(),
                ..Told::default()
            },
            is_often_silent: true,
            tells_ends: false,
        })
    }

    /// The answer is `usage yes <percent>`: its argument, its variable, and the number.
    fn usage(&self) -> Option<UsageQuery> {
        Some(UsageQuery {
            args: &["usage"],
            env: &[("OTHER_QUIET", "yes")],
            dialog: None,
            read: |output| {
                let text = String::from_utf8_lossy(output);
                let percent = text.trim().strip_prefix("usage yes ");
                let percent = percent.and_then(|percent| percent.parse().ok());
                Ok(Report {
                    limits: vec![Limit {
                        kind: LimitKind::Week,
                        name: "week".to_owned(),
                        percent: percent.ok_or_else(|| format!("not an answer: {text}"))?,
                        resets_at: None,
                        is_active: true,
                        is_near: false,
                    }],
                    credits: None,
                })
            },
        })
    }
}

#[cfg(test)]
mod tests;
