//! How Claude Code goes on in a conversation, see sections 1.6 and 6 of
//! `docs/agent-behavior.md`.

use std::io::{self, BufRead};

use serde::Deserialize;

use crate::session::is_uuid;
use crate::{Conversation, Resume, Sandbox};

pub(super) const RESUME: Resume = Resume {
    check,
    remembers,
    is_lost,
};

/// The options with which the user decides about the conversation. Claude Code refuses some of
/// them together with those of Nook, and with the others it has another conversation than the
/// one that Nook named.
const OWN: [&str; 6] = [
    "--session-id",
    "--resume",
    "--continue",
    "--from-pr",
    "--fork-session",
    "--no-session-persistence",
];

/// The arguments for `conversation` that go before those of the `user`, and its ID, if Nook
/// decides about it.
pub(super) fn arguments(
    conversation: Conversation<'_>,
    user: &[String],
) -> Result<(Vec<String>, Option<String>), String> {
    let (option, session) = match conversation {
        Conversation::New(_) if own_option(user).is_some() => return Ok((Vec::new(), None)),
        Conversation::New(session) => ("--session-id", session),
        Conversation::Resumed(session) => {
            check(user, None, session)?;
            ("--resume", session)
        }
    };
    let arguments = [option, session].map(str::to_owned).to_vec();
    Ok((arguments, Some(session.to_owned())))
}

fn check(args: &[String], _: Option<&Sandbox>, session: &str) -> Result<(), String> {
    if let Some(option) = own_option(args) {
        return Err(format!(
            "its args have {option}, so they decide about the conversation themselves"
        ));
    }
    // The agent named it. As an argument, something else could be an option or a search.
    if !is_uuid(session) {
        return Err("the ID of its last conversation is not one of Claude Code".to_owned());
    }
    Ok(())
}

/// The first of the arguments that decides about the conversation.
fn own_option(args: &[String]) -> Option<&str> {
    let mut options = args.iter().take_while(|arg| *arg != "--");
    options.find_map(|arg| {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        let is_own = OWN.contains(&name) || is_short(arg);
        is_own.then_some(name)
    })
}

/// Whether `arg` is `-c` or `-r`, also behind `-p` as in `-pc`, or with a value as in `-rID`.
fn is_short(arg: &str) -> bool {
    let letters = arg.strip_prefix('-').map(|arg| arg.trim_start_matches('p'));
    letters.is_some_and(|letters| letters.starts_with(['c', 'r']))
}

/// Any line of the file.
#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
}

/// Claude Code goes on only if something was said.
fn remembers(_: &str, record: &mut dyn BufRead) -> io::Result<bool> {
    for line in record.split(b'\n') {
        let line = serde_json::from_slice::<Line>(&line?);
        if line.is_ok_and(|line| ["user", "assistant"].contains(&line.kind.as_str())) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_lost(session: &str, printed: &[u8]) -> bool {
    let says = format!("No conversation found with session ID: {session}");
    String::from_utf8_lossy(printed).contains(&says)
}

#[cfg(test)]
mod tests {
    use super::{RESUME, arguments};
    use crate::Conversation;

    const ID: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn nook_chooses_the_id_of_a_new_conversation_and_names_that_of_an_earlier_one() {
        let user = owned(&["--print", "--", "{prompt}", "--continue"]);
        for (conversation, option) in [
            (Conversation::New(ID), "--session-id"),
            (Conversation::Resumed(ID), "--resume"),
        ] {
            let expected = (owned(&[option, ID]), Some(ID.to_owned()));
            assert_eq!(arguments(conversation, &user), Ok(expected));
        }
    }

    #[test]
    fn options_of_the_user_about_the_conversation_stay_alone_and_keep_it_from_being_resumed() {
        for (own, name) in [
            ("--session-id", "--session-id"),
            ("--resume=x", "--resume"),
            ("--continue", "--continue"),
            ("--from-pr", "--from-pr"),
            ("--fork-session", "--fork-session"),
            ("--no-session-persistence", "--no-session-persistence"),
            ("-c", "-c"),
            ("-r", "-r"),
            ("-pc", "-pc"),
            ("-rabc", "-rabc"),
        ] {
            let user = owned(&["--print", own]);
            let new = arguments(Conversation::New(ID), &user);
            assert_eq!(new, Ok((Vec::new(), None)), "{own}");
            let error = arguments(Conversation::Resumed(ID), &user).unwrap_err();
            let says = format!("its args have {name}, so they decide");
            assert!(error.starts_with(&says), "{error}");
        }
        for other in ["-p", "--print", "--chrome", "c", "resume", "{prompt}"] {
            let checked = (RESUME.check)(&owned(&[other]), None, ID);
            assert_eq!(checked, Ok(()), "{other}");
        }
    }

    #[test]
    fn only_an_id_of_claude_code_becomes_an_argument() {
        for id in ["", "fake", "--settings"] {
            let error = arguments(Conversation::Resumed(id), &[]).unwrap_err();
            assert!(error.contains("is not one of Claude Code"), "{id}");
        }
    }

    #[test]
    fn only_what_was_said_makes_a_record() {
        for (line, expected) in [
            (r#"{"type":"user","message":{}}"#, true),
            (r#"{"type":"assistant","isApiErrorMessage":"?"}"#, true),
            (r#"{"type":"summary"}"#, false),
            (r#"{"type":"user""#, false),
            (r#"["user", 1]"#, false),
            ("", false),
        ] {
            for record in [line.to_owned(), format!("[]\n{line}\n[]")] {
                let remembers = (RESUME.remembers)(ID, &mut record.as_bytes());
                assert_eq!(remembers.unwrap(), expected, "{record}");
            }
        }
    }

    #[test]
    fn a_conversation_is_lost_only_if_claude_code_says_so_about_this_one() {
        let says = |id: &str| format!("warning\nNo conversation found with session ID: {id}\n");
        assert!((RESUME.is_lost)(ID, says(ID).as_bytes()));
        assert!(!(RESUME.is_lost)(ID, says("another").as_bytes()));
        assert!(!(RESUME.is_lost)(ID, b"Invalid API key"));
    }
}
