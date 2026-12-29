use super::*;
use crate::config::event::samples::sample_config;

fn agent(name: &str, kind: Option<&str>) -> Agent {
    Agent {
        name: name.to_owned(),
        kind: kind.map(|kind| kind.parse().unwrap()),
        ..sample_config().agents.remove(0)
    }
}

#[test]
fn the_first_agent_that_can_be_the_lead_is_it() {
    let [plain, codex, opencode] =
        [None, Some("codex"), Some("opencode")].map(|kind| agent("other", kind));
    let [one, two] = ["one", "two"].map(|name| agent(name, Some("claude-code")));
    for agents in [
        vec![one.clone(), two.clone(), codex.clone()],
        vec![plain.clone(), one.clone(), two.clone()],
        vec![codex.clone(), opencode.clone(), one.clone()],
    ] {
        assert_eq!(choose(&agents).unwrap().name, "one", "{agents:?}");
    }
    for agents in [vec![], vec![plain, codex, opencode]] {
        let error = choose(&agents).unwrap_err().to_string();
        assert!(error.starts_with("no agent of this project can be its lead, "));
        assert!(error.contains("kind = \"claude-code\""), "{error}");
    }
}

#[test]
fn a_lead_makes_ten_tasks_for_a_message_and_none_without_one() {
    for made in [0, 1, 9] {
        assert!(may_make_task(true, Some(made)).is_ok(), "{made}");
    }
    for (is_heard, made, why) in [
        (true, Some(10), "at most 10 tasks for one message"),
        (true, Some(11), "at most 10 tasks for one message"),
        (true, None, "this turn is over or began without one"),
        (false, None, "Nook hears nothing from its hooks"),
        (false, Some(0), "Nook hears nothing from its hooks"),
    ] {
        let error = may_make_task(is_heard, made).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
}

#[test]
fn a_prompt_of_a_lead_is_no_option_and_no_command_and_has_no_control_characters() {
    for prompt in [
        "Fix it.",
        "Fix it:\n- one\n\t- two\n/three\n",
        "Look at /etc/hosts",
        "",
        "é – ·",
        " Fix it - now",
    ] {
        assert!(check_prompt(prompt).is_ok(), "{prompt:?}");
    }
    let (option, control) = ("begins with a `-`", "has a control character");
    let command = "begins with a `/`, so the agent of the task could take it for a command; begin \
                   with a sentence";
    for (prompt, why) in [
        ("/cost", command),
        (" \n\t/cost", command),
        ("\u{feff}/cost", command),
        ("-p", option),
        ("--dangerously-skip-permissions", option),
        (" \n-p", option),
        ("Fix\u{1b}[2J it", control),
        ("Fix it\r\n", control),
        ("Fix\0", control),
    ] {
        let error = check_prompt(prompt).unwrap_err().to_string();
        assert!(error.contains(why), "{prompt:?}: {error}");
    }
}

#[test]
fn a_talk_goes_on_unless_it_never_can() {
    let talk = |has_message: bool, lost: Option<&str>| Talk {
        has_message,
        lost: lost.map(str::to_owned),
        ..Talk::new(3)
    };
    let why = || "gone".to_owned();
    let (never, not_now) = (GoesOn::Never(why()), GoesOn::NotNow(why()));
    let anew = |why: Option<&str>| Ok(Begin::Anew(why.map(str::to_owned)));
    for (last, goes_on, expected) in [
        (None, None, anew(None)),
        (Some(talk(false, None)), None, Ok(Begin::Again)),
        (
            Some(talk(true, None)),
            Some(GoesOn::Yes),
            Ok(Begin::Resumed),
        ),
        (Some(talk(true, None)), Some(never), anew(Some("gone"))),
        (Some(talk(true, None)), Some(not_now), Err(why())),
        // Its agent has said so, whatever its record looks like.
        (Some(talk(true, Some("lost"))), None, anew(Some("lost"))),
        (Some(talk(false, Some("lost"))), None, anew(Some("lost"))),
    ] {
        let mut asked = false;
        let begun = begin(last.as_ref(), |talk| {
            asked = true;
            assert_eq!(Some(talk), last.as_ref());
            goes_on.clone().expect("nobody needs to know that")
        });
        assert_eq!(begun, expected, "{last:?}");
        assert_eq!(asked, goes_on.is_some(), "{last:?}");
    }
}

#[test]
fn a_new_conversation_gets_a_number_that_nothing_has() {
    for (last, free, expected) in [(0, 1, 1), (2, 3, 3), (2, 1, 3), (0, 5, 5)] {
        assert_eq!(next_number(last, free), expected, "{last} {free}");
    }
}

/// A lead in a turn that just moved its screen.
const WORKS: Facts = Facts {
    is_heard: true,
    began: true,
    is_broken_off: false,
    quiet: Duration::ZERO,
    rests: false,
};

/// How the hooks, the keys, and the time come to these facts is a table of the program.
#[test]
fn only_a_program_that_was_never_heard_is_in_a_turn_because_of_its_screen() {
    let hour = Duration::from_hours(1);
    let almost = Duration::from_millis(3_599_999);
    let silent = Facts {
        is_heard: false,
        began: false,
        ..WORKS
    };
    for (facts, expected) in [
        (WORKS, InTurn::Yes),
        (
            Facts {
                rests: true,
                quiet: almost,
                ..WORKS
            },
            InTurn::Yes,
        ),
        (
            Facts {
                quiet: hour,
                ..WORKS
            },
            InTurn::Unclear,
        ),
        (
            Facts {
                began: false,
                quiet: hour,
                ..WORKS
            },
            InTurn::No,
        ),
        (
            Facts {
                is_broken_off: true,
                ..WORKS
            },
            InTurn::No,
        ),
        (silent, InTurn::Yes),
        (
            Facts {
                quiet: hour,
                ..silent
            },
            InTurn::Yes,
        ),
        (
            Facts {
                rests: true,
                ..silent
            },
            InTurn::No,
        ),
    ] {
        assert_eq!(in_turn(facts), expected, "{facts:?}");
    }
}

#[test]
fn a_person_sees_what_the_hook_and_the_screen_look_like() {
    for (is_heard, began, rests, works) in [
        (true, true, false, true),
        // It was perhaps broken off, or has failed.
        (true, true, true, false),
        (true, false, false, false),
        (false, false, false, true),
        (false, false, true, false),
    ] {
        let facts = Facts {
            is_heard,
            began,
            rests,
            ..WORKS
        };
        for (is_answered, at_rest) in [(true, LeadState::Answered), (false, LeadState::Waiting)] {
            let expected = if works { LeadState::Working } else { at_rest };
            assert_eq!(shown(facts, false, is_answered), expected, "{facts:?}");
            let asking = shown(facts, true, is_answered);
            assert_eq!(asking, LeadState::Asking, "{facts:?}");
        }
    }
}

#[test]
fn a_program_ends_only_if_nobody_was_there_for_long_and_it_is_in_no_turn() {
    let limit = Duration::from_mins(10);
    let before = Duration::from_millis(599_999);
    for (clients, in_turn, since, expected) in [
        (0, InTurn::No, limit, true),
        (0, InTurn::No, before, false),
        (1, InTurn::No, limit, false),
        (0, InTurn::Unclear, limit, true),
        (1, InTurn::Unclear, limit, false),
        (0, InTurn::Yes, limit, false),
    ] {
        assert_eq!(is_idle(clients, in_turn, since, limit), expected);
    }
}

#[test]
fn a_person_is_told_of_each_end_that_they_did_not_ask_for() {
    let failure = Some("exited with code 1".to_owned());
    let stopped = |in_turn| Ending::Stopped {
        why: "Why.".to_owned(),
        in_turn,
    };
    let with_daemon = |in_turn| Ending::WithDaemon { in_turn };
    for (ending, has_failed, says) in [
        (stopped(InTurn::No), false, Some("Why.")),
        (
            stopped(InTurn::Unclear),
            false,
            Some("Why. Its last answer may not be complete."),
        ),
        (
            stopped(InTurn::Yes),
            false,
            Some("Why. Its last answer is not complete."),
        ),
        (
            with_daemon(InTurn::Unclear),
            false,
            Some(
                "The program of the lead ended with the daemon of Nook. Its last answer may not be \
                 complete.",
            ),
        ),
        (
            with_daemon(InTurn::Yes),
            false,
            Some(
                "The daemon of Nook stopped before the lead was done, so its last answer is not \
                 complete.",
            ),
        ),
        (
            with_daemon(InTurn::No),
            false,
            Some("The program of the lead ended with the daemon of Nook."),
        ),
        (
            Ending::Itself { failure },
            true,
            Some("The program of the lead exited with code 1."),
        ),
        (Ending::Itself { failure: None }, false, None),
    ] {
        assert_eq!(ending.has_failed(), has_failed, "{ending:?}");
        assert_eq!(ending.sentence().as_deref(), says, "{ending:?}");
    }
}
