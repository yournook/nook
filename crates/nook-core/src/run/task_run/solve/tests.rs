//! When the agent is asked. What comes of it is in `service/scheduler/follow/tests/solve.rs`.

use super::{Ask, Now};

fn now() -> Now {
    Now {
        was_asked: false,
        ends: false,
        talks: false,
        is_there: Ok(true),
        cannot_go_on: None,
    }
}

/// `docs/task-model.md#the-base-branch-before-the-gates`
#[test]
fn the_agent_is_asked_once_if_nothing_is_in_the_way_and_else_a_person_reads_why() {
    let gone = || Some("its conversation is gone".to_owned());
    let no = |why: &str| Ask::No(Some(why.to_owned()));
    for (now, expected) in [
        (now(), Ask::Yes),
        // The signal says that it was asked, and the end of the task says why it ends.
        (
            Now {
                was_asked: true,
                cannot_go_on: gone(),
                ..now()
            },
            Ask::No(None),
        ),
        (
            Now {
                ends: true,
                ..now()
            },
            Ask::No(None),
        ),
        (
            Now {
                talks: true,
                cannot_go_on: gone(),
                ..now()
            },
            no("its run was a conversation with a person"),
        ),
        (
            Now {
                is_there: Ok(false),
                cannot_go_on: gone(),
                ..now()
            },
            no("its branch has another commit by now"),
        ),
        (
            Now {
                is_there: Err("the disk is slow".to_owned()),
                ..now()
            },
            no("nobody can tell where its branch is: the disk is slow"),
        ),
        (
            Now {
                cannot_go_on: gone(),
                ..now()
            },
            no("its conversation is gone"),
        ),
    ] {
        let said = format!("{now:?}");
        assert_eq!(Ask::of(now), expected, "{said}");
    }
}
