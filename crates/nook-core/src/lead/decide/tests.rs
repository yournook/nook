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

#[test]
fn a_lead_works_in_a_turn_until_its_screen_rests_and_asks_if_its_hook_says_so() {
    for (is_heard, in_turn, rests, expected) in [
        (true, true, false, Does::Works),
        // The person has broken it off, or it has failed.
        (true, true, true, Does::Waits),
        (true, false, false, Does::Waits),
        (true, false, true, Does::Waits),
        // Its hooks are off, or it has just started.
        (false, false, false, Does::Works),
        (false, false, true, Does::Waits),
    ] {
        let signs = Signs {
            is_heard,
            in_turn,
            rests,
            asks_for: None,
        };
        assert_eq!(does(signs), expected, "{signs:?}");
        for (minutes, is_long) in [(0, false), (59, false), (60, true), (600, true)] {
            let signs = Signs {
                asks_for: Some(Duration::from_mins(minutes)),
                ..signs
            };
            assert_eq!(does(signs), Does::Asks { is_long }, "{signs:?}");
        }
    }
}

#[test]
fn a_question_holds_up_as_much_as_work_but_not_for_ever() {
    for (does, holds_up) in [
        (Does::Works, true),
        (Does::Asks { is_long: false }, true),
        (Does::Asks { is_long: true }, false),
        (Does::Waits, false),
    ] {
        assert_eq!(does.holds_up(), holds_up, "{does:?}");
    }
}

#[test]
fn an_answer_counts_once_the_lead_is_done() {
    for (does, is_answered, expected) in [
        (Does::Works, true, LeadState::Working),
        (Does::Works, false, LeadState::Working),
        (Does::Asks { is_long: false }, true, LeadState::Asking),
        (Does::Asks { is_long: true }, false, LeadState::Asking),
        (Does::Waits, true, LeadState::Answered),
        (Does::Waits, false, LeadState::Waiting),
    ] {
        assert_eq!(state(does, is_answered), expected, "{does:?} {is_answered}");
    }
}

#[test]
fn a_program_ends_only_if_nobody_was_there_for_long_and_it_waits() {
    let limit = Duration::from_mins(10);
    let before = Duration::from_millis(599_999);
    for (clients, does, since, expected) in [
        (0, Does::Waits, limit, true),
        (0, Does::Waits, before, false),
        (1, Does::Waits, limit, false),
        (0, Does::Asks { is_long: false }, limit, false),
        (0, Does::Asks { is_long: true }, limit, true),
        (1, Does::Asks { is_long: true }, limit, false),
        (0, Does::Works, limit, false),
    ] {
        assert_eq!(is_idle(clients, does, since, limit), expected);
    }
}

#[test]
fn a_person_is_told_of_each_end_that_they_did_not_ask_for() {
    let failure = Some("exited with code 1".to_owned());
    let stopped = |worked| Ending::Stopped {
        why: "Why.".to_owned(),
        worked,
    };
    for (ending, has_failed, says) in [
        (stopped(false), false, Some("Why.")),
        (
            stopped(true),
            false,
            Some("Why. Its last answer is not complete."),
        ),
        (
            Ending::WithDaemon { worked: true },
            false,
            Some(
                "The daemon of Nook stopped before the lead was done, so its last answer is not \
                 complete.",
            ),
        ),
        (
            Ending::WithDaemon { worked: false },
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
