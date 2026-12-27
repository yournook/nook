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
