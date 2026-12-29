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
        text: None,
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
