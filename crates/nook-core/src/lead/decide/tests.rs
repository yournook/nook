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
    let [plain, opencode] = [None, Some("opencode")].map(|kind| agent("other", kind));
    let [claude, codex] = ["claude-code", "codex"].map(|kind| agent(kind, Some(kind)));
    for (agents, first) in [
        (vec![&claude, &codex], "claude-code"),
        (vec![&codex, &claude], "codex"),
        (vec![&plain, &opencode, &codex, &claude], "codex"),
        (vec![&opencode, &claude], "claude-code"),
    ] {
        let agents: Vec<_> = agents.into_iter().cloned().collect();
        assert_eq!(choose(&agents).unwrap().name, first, "{agents:?}");
    }
    for agents in [vec![], vec![plain, opencode]] {
        let error = choose(&agents).unwrap_err().to_string();
        assert!(error.starts_with("no agent of this project can be its lead, "));
        let kinds = "kind = \"claude-code\" or \"codex\"";
        assert!(error.contains(kinds), "{error}");
    }
}

#[test]
fn the_lead_of_a_group_is_the_agent_for_all_projects_or_of_the_first_one_that_has_one() {
    let opencode = agent("other", Some("opencode"));
    let claude = |name| vec![opencode.clone(), agent(name, Some("claude-code"))];
    let without = vec![opencode.clone()];
    let names: [ProjectName; 2] = ["one", "two"].map(|name| name.parse().unwrap());
    for (at_home, projects, expected, of) in [
        (claude("home"), [claude("app"), claude("api")], "home", None),
        (
            vec![agent("codex", Some("codex"))],
            [claude("app"), claude("api")],
            "codex",
            None,
        ),
        (
            without.clone(),
            [claude("app"), claude("api")],
            "app",
            Some(&names[0]),
        ),
        (
            vec![],
            [without.clone(), claude("api")],
            "api",
            Some(&names[1]),
        ),
    ] {
        let projects = names.iter().zip(projects.iter().map(Vec::as_slice));
        let (chosen, from) = choose_for_group(&at_home, projects).unwrap();
        assert_eq!((&*chosen.name, from), (expected, of));
    }
    let error = choose_for_group(&without, [(&names[0], &without[..])].into_iter()).unwrap_err();
    let (error, begins) = (
        error.to_string(),
        "no agent can be the lead of this group, ",
    );
    assert!(error.starts_with(begins), "{error}");
    let kinds = "kind = \"claude-code\" or \"codex\"";
    assert!(error.contains(kinds), "{error}");
}

fn known(name: &str, has_joined: bool) -> Known {
    Known {
        name: name.parse().unwrap(),
        label: name.to_uppercase(),
        has_joined,
    }
}

/// These projects, which people call by a new name now.
fn reads(names: &[&str]) -> Vec<Reached> {
    let reached = names.iter().map(|name| Reached {
        name: name.parse().unwrap(),
        label: format!("new {name}"),
    });
    reached.collect()
}

#[test]
fn a_conversation_is_over_once_one_of_its_projects_has_left() {
    let knows = [known("app", false), known("api", true)];
    for (now, gone, sentence) in [
        (&["app", "api"][..], &[][..], None),
        (&["web", "api", "app"], &[], None),
        (&["app", "web"], &["API"], Some("API has left its group")),
        (
            &["web"],
            &["APP", "API"],
            Some("APP, API have left its group"),
        ),
    ] {
        let left = left(&knows, &reads(now), &[]);
        assert_eq!(left, gone, "{now:?}");
        assert_eq!(have_left(&left).as_deref(), sentence, "{now:?}");
    }
    // One that is back is not what the conversation knew. Another one does not matter.
    let gone = ["web", "api"].map(|name| name.parse().unwrap());
    assert_eq!(left(&knows, &reads(&["app", "api"]), &gone), ["API"]);
}

#[test]
fn a_project_that_joins_later_stays_one_that_has_joined() {
    let joined = |knew: &[Known], now: &[&str]| -> Vec<_> {
        let knows = knows(knew, &reads(now)).into_iter();
        knows.map(|it| (it.label, it.has_joined)).collect()
    };
    let app = || ("new app".to_owned(), false);
    let api = |has_joined| ("new api".to_owned(), has_joined);
    assert_eq!(joined(&[], &["app", "api"]), [app(), api(false)]);
    assert_eq!(
        joined(&[known("app", false)], &["app", "api"]),
        [app(), api(true)]
    );
    let both = [known("app", false), known("api", true)];
    assert_eq!(joined(&both, &["app", "api"]), [app(), api(true)]);
}

#[test]
fn a_lead_makes_ten_tasks_for_a_message_and_none_without_one() {
    for made in [0, 1, 9] {
        assert!(may_make_task(true, true, Some(made)).is_ok(), "{made}");
    }
    for ((messages, ends), made, why) in [
        ((true, true), Some(10), "at most 10 tasks and plans for one"),
        ((true, true), Some(11), "at most 10 tasks and plans for one"),
        ((true, true), None, "this turn is over or began without one"),
        ((true, false), Some(0), "say it again after this answer"),
        ((false, true), None, "Nook hears nothing from its hooks"),
        ((false, false), Some(0), "Nook hears nothing from its hooks"),
    ] {
        let error = may_make_task(messages, ends, made).unwrap_err().to_string();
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
