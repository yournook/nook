use nook_agent::{Adapter as _, Answer, Message, Operation, Said};

use super::OTHER_AGENT;

#[test]
fn its_hook_reads_and_answers_the_common_form() {
    let hook = OTHER_AGENT.hook().unwrap();

    let message = (hook.read)(br#"{"kind":"command","command":"ls"}"#);

    let command = "ls".to_owned();
    let asks = Message {
        session: None,
        transcript: None,
        can_be_told: true,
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
