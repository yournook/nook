//! A kind of agent that exists only in the tests.

use std::ffi::OsStr;

use nook_agent::{
    Adapter, Arg, Hook, Limit, LimitKind, Message, Report, Said, Sandbox, Start, StartContext,
    Told, UsageQuery,
};

/// The adapter of an agent that takes only the last `--settings`, one of the settings from a
/// file, and one from a variable. So it adds something in every way that there is.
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

    /// Puts the `--settings` of the user into those of Nook, before all other arguments. A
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
                    said: Said::Asks { call, operation },
                })
            },
            tell: |answer| Told {
                stdout: serde_json::to_string(answer).expect("an answer is JSON"),
                ..Told::default()
            },
            is_often_silent: true,
            send_back: None,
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
mod tests {
    use nook_agent::{Adapter as _, Answer, Message, Operation, Said};

    use super::OTHER_AGENT;

    #[test]
    fn its_settings_are_in_a_directory_of_its_own() {
        assert_eq!(OTHER_AGENT.settings(), format!(".{}", OTHER_AGENT.name()));
    }

    #[test]
    fn its_hook_reads_and_answers_the_common_form() {
        let hook = OTHER_AGENT.hook().unwrap();

        let message = (hook.read)(br#"{"kind":"command","command":"ls"}"#);

        let command = "ls".to_owned();
        let asks = Message {
            session: None,
            transcript: None,
            said: Said::Asks {
                call: None,
                operation: Operation::Command { command },
            },
        };
        assert_eq!(message, Ok(asks));
        assert!((hook.read)(b"ls").is_err());
        let told = (hook.tell)(&Answer::Allow);
        assert_eq!((told.code, &*told.stdout), (0, r#"{"answer":"allow"}"#));
    }
}
