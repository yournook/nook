use nook_protocol::config::OnFail;
use nook_protocol::task::{Task, TaskState};

use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::reader::Source;
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton,
    MouseEventKind,
};

fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) {
    app.event(Event::Key(KeyEvent {
        code,
        modifiers,
        kind,
        state: KeyEventState::NONE,
    }));
}

fn ctrl_c(app: &mut App) {
    key(
        app,
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
        KeyEventKind::Press,
    );
}

/// What is in the open field.
fn typed(app: &App) -> &str {
    match &app.bottom {
        Bottom::Find(field) | Bottom::Command(field) => field.text(),
        other => panic!("no field is open: {other:?}"),
    }
}

/// Two tasks that need the user, one working, one queued, one ready.
fn board() -> Vec<Task> {
    vec![
        task(1, TaskState::Queued, "waits for a slot", 40),
        verifying(2, (1, 2, "lint"), 70),
        task(3, TaskState::Passed, "all checks passed", 300),
        task(4, TaskState::Failed, "test: exit code 101", 600),
        task(5, TaskState::Error, "agent: exit code 1", 900),
        task(6, TaskState::Running, "started", 20),
    ]
}

fn drawn(width: u16, height: u16) -> App {
    let mut app = app(Scheme::Dark, board());
    render(&mut app, width, height);
    app
}

#[test]
fn q_asks_and_q_again_leaves() {
    let mut app = drawn(132, 40);

    press(&mut app, KeyCode::Char('q'));
    assert!(!app.leave);
    assert_eq!(app.bottom, Bottom::Leave(crate::app::LeaveKey::Q));

    press(&mut app, KeyCode::Char('q'));
    assert!(app.leave);
}

#[test]
fn another_key_takes_the_question_back_and_does_what_it_usually_does() {
    let mut app = drawn(132, 40);
    let before = app.spaces.shown().selected;

    press(&mut app, KeyCode::Char('q'));
    press(&mut app, KeyCode::Char('j'));

    assert!(!app.leave);
    assert_eq!(app.bottom, Bottom::Keys);
    assert_ne!(
        app.spaces.shown().selected,
        before,
        "the j moved the selection"
    );
    press(&mut app, KeyCode::Char('q'));
    assert!(!app.leave, "the question starts again");
}

#[test]
fn ctrl_c_asks_and_ctrl_c_again_leaves() {
    let mut app = drawn(132, 40);

    ctrl_c(&mut app);
    assert!(!app.leave);
    press(&mut app, KeyCode::Char('x'));
    assert!(!app.leave);
    assert_eq!(app.bottom, Bottom::Keys);

    ctrl_c(&mut app);
    ctrl_c(&mut app);
    assert!(app.leave);
}

#[test]
fn the_other_key_does_not_answer_the_question() {
    let mut app = drawn(132, 40);

    press(&mut app, KeyCode::Char('q'));
    ctrl_c(&mut app);
    assert!(!app.leave, "ctrl+c does not answer the question of q");

    press(&mut app, KeyCode::Char('q'));
    assert!(!app.leave, "q does not answer the question of ctrl+c");
    press(&mut app, KeyCode::Char('q'));
    assert!(app.leave);
}

#[test]
fn ctrl_c_also_asks_while_a_field_is_open_and_q_is_a_letter_in_it() {
    let mut app = drawn(132, 40);

    type_keys(&mut app, "/qq");
    assert!(!app.leave);
    assert_eq!(typed(&app), "qq");

    ctrl_c(&mut app);
    assert!(!app.leave);
    ctrl_c(&mut app);
    assert!(app.leave);
}

#[test]
fn a_colon_command_can_leave_at_once() {
    for command in [":q", ":quit"] {
        let mut app = drawn(132, 40);
        type_keys(&mut app, command);
        press(&mut app, KeyCode::Enter);
        assert!(app.leave, "{command}");
    }
}

#[test]
fn another_command_says_that_it_is_not_one() {
    let mut app = drawn(132, 40);

    type_keys(&mut app, ":ship it");
    press(&mut app, KeyCode::Enter);

    assert!(!app.leave);
    assert_eq!(
        app.bottom,
        Bottom::Wrong("Not a command: ship it".to_owned())
    );
}

#[test]
fn esc_on_the_board_first_ends_a_search() {
    let mut app = drawn(132, 40);
    type_keys(&mut app, "/a\n");
    assert!(app.search.is_some());
    press(&mut app, KeyCode::Esc);
    assert!(app.search.is_none());
    assert!(!matches!(app.bottom, Bottom::Message(_)));
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.bottom, Bottom::Message(_)));
}

#[test]
fn esc_on_the_board_does_not_leave_and_says_to_press_q_twice() {
    let mut app = drawn(132, 40);

    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);

    assert!(!app.leave);
    let Bottom::Message(message) = &app.bottom else {
        panic!("{:?}", app.bottom)
    };
    assert!(message.contains("q twice"), "{message}");
}

#[test]
fn a_key_that_is_released_does_not_count() {
    let mut app = drawn(132, 40);

    for _ in 0..2 {
        key(
            &mut app,
            KeyCode::Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
    }
    assert_eq!(app.bottom, Bottom::Keys);

    key(
        &mut app,
        KeyCode::Char('q'),
        KeyModifiers::NONE,
        KeyEventKind::Repeat,
    );
    assert_ne!(app.bottom, Bottom::Keys, "a repeat counts");
}

#[test]
fn pasted_text_goes_into_an_open_field_without_control_characters() {
    let mut app = drawn(132, 40);

    press(&mut app, KeyCode::Char('/'));
    app.event(Event::Paste("fo\u{1b}[2Jo\nbar\u{7}".to_owned()));

    assert_eq!(typed(&app), "foo bar");
}

#[test]
fn pasted_text_does_nothing_outside_a_field_so_a_pasted_qq_does_not_leave() {
    let mut app = drawn(132, 40);

    app.event(Event::Paste("qq".to_owned()));
    app.event(Event::Paste("q".to_owned()));

    assert!(!app.leave);
    assert_eq!(app.bottom, Bottom::Keys);
}

#[test]
fn the_first_task_that_needs_the_user_is_chosen_at_the_start() {
    let app = drawn(132, 40);

    // Failed before Error.
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
}

#[test]
fn without_a_task_that_needs_the_user_the_first_card_is_chosen() {
    let mut app = app(
        Scheme::Dark,
        vec![
            task(1, TaskState::Queued, "waits", 5),
            task(2, TaskState::Passed, "ok", 5),
            task(3, TaskState::Running, "started", 5),
        ],
    );
    render(&mut app, 132, 40);

    assert_eq!(
        app.spaces.shown().selected,
        Some(id(3)),
        "the first of the list: working"
    );
}

#[test]
fn h_and_l_go_to_the_next_column_that_is_not_empty_at_the_same_place_or_the_last() {
    let mut app = drawn(132, 40);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));

    press(&mut app, KeyCode::Char('j'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(5)),
        "down in Needs you"
    );
    press(&mut app, KeyCode::Char('l'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(3)),
        "the only card of Ready"
    );
    press(&mut app, KeyCode::Char('l'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(3)),
        "no column to the right"
    );
    press(&mut app, KeyCode::Char('h'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(4)),
        "the place in Ready, the first"
    );
    press(&mut app, KeyCode::Char('h'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(6)),
        "the first of Working"
    );
    press(&mut app, KeyCode::Char('h'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(1)),
        "Queued is the column on the left"
    );
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.spaces.shown().selected, Some(id(1)), "the top stops");
}

#[test]
fn the_arrows_move_like_h_j_k_l() {
    let mut keys = drawn(132, 40);
    let mut arrows = drawn(132, 40);

    for (letter, arrow) in [
        ('l', KeyCode::Right),
        ('j', KeyCode::Down),
        ('h', KeyCode::Left),
        ('k', KeyCode::Up),
        ('j', KeyCode::Down),
    ] {
        press(&mut keys, KeyCode::Char(letter));
        press(&mut arrows, arrow);
        assert_eq!(keys.spaces.shown().selected, arrows.spaces.shown().selected);
    }
}

#[test]
fn the_list_goes_through_the_groups_with_j_and_k_and_has_no_columns() {
    let mut app = drawn(80, 24);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));

    let mut seen = vec![app.spaces.shown().selected.unwrap().get()];
    for _ in 0..5 {
        press(&mut app, KeyCode::Char('j'));
        seen.push(app.spaces.shown().selected.unwrap().get());
    }
    // Needs you, Working, Queued, Ready.
    assert_eq!(seen, [4, 5, 6, 2, 1, 3]);
    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Char('h'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(3)),
        "h and l do nothing in the list"
    );
}

#[test]
fn tab_goes_round_the_tasks_that_need_the_user_and_shift_tab_goes_back() {
    let mut app = drawn(132, 40);
    press(&mut app, KeyCode::Char('l'));
    assert_eq!(app.spaces.shown().selected, Some(id(3)));

    press(&mut app, KeyCode::Tab);
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(4)),
        "from outside, the first"
    );
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.spaces.shown().selected, Some(id(5)));
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.spaces.shown().selected, Some(id(4)), "round");
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.spaces.shown().selected, Some(id(5)), "back, round");
}

#[test]
fn tab_says_so_when_no_task_needs_the_user() {
    let mut app = app(
        Scheme::Dark,
        vec![task(1, TaskState::Running, "started", 5)],
    );
    render(&mut app, 132, 40);

    press(&mut app, KeyCode::Tab);

    assert_eq!(app.bottom, Bottom::done("No task needs you."));
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
}

#[test]
fn find_looks_in_the_number_the_issue_the_prompt_the_reason_and_the_branch_whatever_the_case() {
    let mut tasks = board();
    tasks[0].prompt = Some("Update the CHANGELOG".to_owned());
    tasks[2].branch = "feature/Login".to_owned();
    tasks[1].issue = Some(issue(52));
    let mut app = app(Scheme::Dark, tasks);
    render(&mut app, 132, 40);

    for (text, found) in [
        ("#52", 2),
        ("changelog", 1),
        ("LOGIN", 3),
        ("exit code 1", 4),
        ("101", 4),
        ("lint", 2),
        ("6", 6),
    ] {
        type_keys(&mut app, &format!("/{text}"));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.spaces.shown().selected, Some(id(found)), "{text}");
        assert_eq!(app.bottom, Bottom::Keys, "{text}");
    }
}

#[test]
fn find_takes_the_forms_of_a_word_for_the_same() {
    for (prompt, usual) in [
        ("ｶﾞｰﾄﾞを直す", "ガード"),
        ("カ\u{3099}ート\u{3099}を直す", "ガード"),
        ("Fix the LOGIN", "login"),
        ("Ouvrir le CAFE\u{301}", "café"),
    ] {
        let mut tasks = board();
        tasks[0].prompt = Some(prompt.to_owned());
        let mut app = app(Scheme::Dark, tasks);
        render(&mut app, 132, 40);

        type_keys(&mut app, &format!("/{usual}"));
        press(&mut app, KeyCode::Enter);

        assert_eq!(
            app.spaces.shown().selected,
            Some(id(1)),
            "{usual} in {prompt}"
        );
    }
}

#[test]
fn full_width_letters_are_keys_and_commands() {
    let mut half = drawn(132, 40);
    let mut full = drawn(132, 40);
    for (key, wide) in [('l', 'ｌ'), ('h', 'ｈ'), ('j', 'ｊ'), ('k', 'ｋ')] {
        press(&mut half, KeyCode::Char(key));
        press(&mut full, KeyCode::Char(wide));
        assert_eq!(
            full.spaces.shown().selected,
            half.spaces.shown().selected,
            "{wide}"
        );
    }
    press(&mut full, KeyCode::Char('\u{3000}'));
    assert_eq!(full.bottom, Bottom::Keys, "the full-width space is a space");

    type_keys(&mut full, "／ｑ");
    assert_eq!(typed(&full), "ｑ", "in a field it is the letter itself");
    press(&mut full, KeyCode::Esc);

    type_keys(&mut full, "ｑｑ");
    assert!(full.leave);
    let mut command = drawn(132, 40);
    type_keys(&mut command, "：ｑｕｉｔ");
    press(&mut command, KeyCode::Enter);
    assert!(command.leave);
}

#[test]
fn a_letter_of_another_script_says_that_the_keys_are_english_letters() {
    for letter in ['й', 'あ', '検', 'ㅂ', 'ๆ', 'ش'] {
        let mut app = drawn(132, 40);
        let before = app.spaces.shown().selected;

        press(&mut app, KeyCode::Char(letter));
        let after_the_letter = app.bottom.clone();
        press(&mut app, KeyCode::Char('k'));
        let control = KeyModifiers::CONTROL;
        key(
            &mut app,
            KeyCode::Char(letter),
            control,
            KeyEventKind::Press,
        );
        assert_eq!(app.bottom, after_the_letter, "also with ctrl");

        let Bottom::Wrong(message) = &app.bottom else {
            panic!("{letter}: {:?}", app.bottom)
        };
        assert!(message.contains("English letters"), "{message}");
        assert_eq!(app.spaces.shown().selected, before);
    }
}

#[test]
fn pasted_line_breaks_do_not_send_a_search() {
    let mut app = drawn(132, 40);

    press(&mut app, KeyCode::Char('/'));
    app.event(Event::Paste("exit\rcode 1\r\n".to_owned()));

    assert_eq!(typed(&app), "exit code 1 ");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.spaces.shown().selected, Some(id(5)));
}

#[test]
fn n_and_shift_n_go_to_the_next_and_the_previous_match_and_round() {
    let mut app = drawn(132, 40);
    type_keys(&mut app, "/exit code");
    press(&mut app, KeyCode::Enter);
    // The list order is Needs you, Working, Queued, Ready: 4, 5, ...
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(5)),
        "the first after the chosen 4"
    );

    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.spaces.shown().selected, Some(id(4)), "round");
    press(&mut app, KeyCode::Char('N'));
    assert_eq!(app.spaces.shown().selected, Some(id(5)));
}

#[test]
fn find_says_so_when_nothing_matches_and_esc_closes_the_field() {
    let mut app = drawn(132, 40);

    type_keys(&mut app, "/nothing like this");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
    let Bottom::Wrong(message) = &app.bottom else {
        panic!("{:?}", app.bottom)
    };
    assert!(message.contains("nothing like this"), "{message}");

    type_keys(&mut app, "/abc");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.bottom, Bottom::Keys);
    assert!(!app.leave);
}

#[test]
fn the_selection_follows_its_task_into_another_column() {
    let mut app = drawn(132, 40);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));

    let mut moved = task(4, TaskState::Passed, "approved", 1);
    moved.previous_state = Some(TaskState::Failed);
    put(&mut app, moved);

    assert_eq!(app.spaces.shown().selected, Some(id(4)));
    assert_eq!(
        app.spaces.shown().board().position(id(4)).unwrap().0,
        nook_protocol::board::Group::Ready
    );
}

#[test]
fn when_the_task_leaves_the_board_the_card_at_its_place_is_chosen() {
    let mut app = drawn(132, 40);
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(5)),
        "the second of Needs you"
    );

    put(&mut app, task(5, TaskState::Cleaned, "removed", 1));

    // Needs you has the task 4 left, which is now the last card there.
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
    put(&mut app, task(4, TaskState::Cleaned, "removed", 1));
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(6)),
        "the first of the next group of the list: Working"
    );
}

/// The middle of the card of task `number`, as the last drawing put it.
fn middle_of(app: &App, number: u64) -> (u16, u16) {
    let card = app.hits.place(&Does::Task(card_of(app, number)));
    let area = card.unwrap_or_else(|| panic!("task {number} is not on the screen"));
    (area.x + area.width / 2, area.y + area.height / 2)
}

#[test]
fn a_click_on_a_card_chooses_the_card_that_the_keys_choose() {
    for keys in ["l", "h", "j", "jl", "hh", "hhl", "lk"] {
        let mut by_keys = drawn(132, 40);
        type_keys(&mut by_keys, keys);
        let chosen = by_keys.spaces.shown().selected.unwrap();

        let mut by_mouse = drawn(132, 40);
        let at = middle_of(&by_mouse, chosen.get());
        click(&mut by_mouse, at);

        assert_eq!(by_mouse.spaces.shown().selected, Some(chosen), "{keys}");
    }
}

#[test]
fn a_click_on_a_row_of_the_list_chooses_the_task_of_the_row() {
    let mut app = drawn(80, 24);

    let at = middle_of(&app, 1);
    click(&mut app, at);

    assert_eq!(app.spaces.shown().selected, Some(id(1)));
}

#[test]
fn a_click_that_hits_no_card_and_a_release_change_nothing() {
    let mut app = drawn(132, 40);

    click(&mut app, (0, 39));
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (5, 5));

    assert_eq!(app.spaces.shown().selected, Some(id(4)));
}

#[test]
fn the_wheel_over_the_column_of_the_chosen_card_moves_like_j_and_k() {
    let mut by_keys = drawn(132, 40);
    let mut by_wheel = drawn(132, 40);
    let at = middle_of(&by_wheel, 4);

    press(&mut by_keys, KeyCode::Char('j'));
    mouse(&mut by_wheel, MouseEventKind::ScrollDown, at);
    assert_eq!(
        by_wheel.spaces.shown().selected,
        by_keys.spaces.shown().selected
    );

    press(&mut by_keys, KeyCode::Char('k'));
    mouse(&mut by_wheel, MouseEventKind::ScrollUp, at);
    assert_eq!(
        by_wheel.spaces.shown().selected,
        by_keys.spaces.shown().selected
    );
}

#[test]
fn the_wheel_over_another_column_chooses_its_first_card() {
    let mut app = drawn(132, 40);
    let at = middle_of(&app, 2);

    mouse(&mut app, MouseEventKind::ScrollDown, at);

    assert_eq!(
        app.spaces.shown().selected,
        Some(id(6)),
        "the newest of Working"
    );
}

#[test]
fn the_wheel_over_the_list_moves_like_j_and_k() {
    let mut by_keys = drawn(80, 24);
    let mut by_wheel = drawn(80, 24);

    for _ in 0..3 {
        press(&mut by_keys, KeyCode::Char('j'));
        mouse(&mut by_wheel, MouseEventKind::ScrollDown, (10, 10));
    }
    press(&mut by_keys, KeyCode::Char('k'));
    mouse(&mut by_wheel, MouseEventKind::ScrollUp, (10, 10));

    assert_eq!(
        by_wheel.spaces.shown().selected,
        by_keys.spaces.shown().selected
    );
}

fn ctrl(app: &mut App, letter: char) {
    let code = KeyCode::Char(letter);
    key(app, code, KeyModifiers::CONTROL, KeyEventKind::Press);
}

/// Eight tasks in one column.
fn column(width: u16, height: u16) -> App {
    let tasks = (1..=8).map(|id| task(id, TaskState::Running, "started", id));
    let mut app = app(Scheme::Dark, tasks.collect());
    render(&mut app, width, height);
    app
}

#[test]
fn g_goes_to_the_first_and_shift_g_to_the_last_and_ctrl_d_and_u_move_three() {
    for size in [(132, 40), (80, 24)] {
        let mut app = column(size.0, size.1);
        // The newest is the first.
        assert_eq!(app.spaces.shown().selected, Some(id(8)));
        let mut seen = Vec::new();
        let mut note = |app: &App| seen.push(app.spaces.shown().selected.unwrap().get());

        for letter in ['u', 'd', 'd', 'd', 'd', 'u'] {
            ctrl(&mut app, letter);
            note(&app);
        }
        for keys in ["G", "G", "gg", "gg", "g"] {
            type_keys(&mut app, keys);
            note(&app);
        }
        for code in [KeyCode::End, KeyCode::Home] {
            press(&mut app, code);
            note(&app);
        }

        assert_eq!(seen, [8, 5, 2, 1, 1, 4, 1, 1, 8, 8, 8, 1, 8], "{size:?}");
    }
}

#[test]
fn the_new_keys_of_the_board_do_nothing_without_a_task() {
    let mut app = app(Scheme::Dark, vec![]);
    let empty = text(&render(&mut app, 132, 40));

    type_keys(&mut app, "ggGN");
    ctrl(&mut app, 'd');
    ctrl(&mut app, 'u');

    assert_eq!(app.spaces.shown().selected, None);
    assert_eq!(text(&render(&mut app, 132, 40)), empty);
}

/// A screen by its name, and how to make it.
type Made = (&'static str, Box<dyn Fn() -> App>);

/// The screens that have buttons.
fn with_buttons() -> Vec<Made> {
    let opened = |keys: &'static str| {
        move || {
            let (tasks, _) = like_the_design();
            let mut app = app(Scheme::Dark, tasks);
            render(&mut app, 132, 40);
            // A failed task, whose log has two streams.
            app.spaces.shown_mut().select(id(17));
            let overview = app.spaces.shown().selected_task().unwrap().clone();
            let results = checked(results(&overview), "test", 1, OnFail::Fail);
            let read = |_: &Source| ["the output, 1\nthe output, 2\n".to_owned(), "x".to_owned()];
            open(&mut app, results, &read);
            type_keys(&mut app, keys);
            press(&mut app, KeyCode::Enter);
            if !keys.ends_with('l') {
                press(&mut app, KeyCode::Char('h'));
            }
            app
        }
    };
    vec![
        ("the board", Box::new(|| drawn(132, 40))),
        ("the list", Box::new(|| drawn(80, 24))),
        ("no task", Box::new(|| app(Scheme::Dark, vec![]))),
        (
            "after a search",
            Box::new(|| {
                let mut app = drawn(132, 40);
                type_keys(&mut app, "/exit");
                press(&mut app, KeyCode::Enter);
                app
            }),
        ),
        (
            "the question",
            Box::new(|| {
                let mut app = drawn(132, 40);
                press(&mut app, KeyCode::Char('q'));
                app
            }),
        ),
        ("the details", Box::new(opened(""))),
        ("the text", Box::new(opened("l"))),
        ("the details after a search", Box::new(opened("/output"))),
    ]
}

#[test]
fn a_click_on_a_button_does_the_same_as_its_key() {
    let mut names = std::collections::BTreeSet::new();
    for (name, make) in with_buttons() {
        let size = if name == "the list" {
            (80, 24)
        } else {
            (132, 40)
        };
        let made = make();
        let mut first = made.clone();
        render(&mut first, size.0, size.1);
        let buttons = first.hits.buttons();
        assert!(!buttons.is_empty(), "{name}");
        for (area, key) in buttons {
            for at in [area.x, area.right() - 1] {
                let mut by_key = made.clone();
                let mut by_mouse = made.clone();
                let before = render(&mut by_key, size.0, size.1);
                render(&mut by_mouse, size.0, size.1);

                by_key.event(Event::Key(key));
                click(&mut by_mouse, (at, area.y));
                // The pointer is not part of what a button does.
                by_mouse.pointer = None;

                let after = render(&mut by_key, size.0, size.1);
                let what = format!("{name}: {:?}", key.code);
                assert_eq!(render(&mut by_mouse, size.0, size.1), after, "{what}");
                assert_eq!(by_mouse.leave, by_key.leave, "{what}");
                assert!(after != before || by_key.leave, "{what} does something");
                names.insert(format!("{:?}", key.code));
            }
        }
    }
    let names: Vec<String> = names.into_iter().collect();
    assert_eq!(
        names,
        [
            "Char(' ')",
            "Char('?')",
            "Char('D')",
            "Char('O')",
            "Char('T')",
            "Char('c')",
            "Char('e')",
            "Char('f')",
            "Char('i')",
            "Char('n')",
            "Char('o')",
            "Char('q')",
            "Char('t')",
            "Enter",
            "Tab"
        ]
    );
}

#[test]
fn a_click_anywhere_does_the_same_as_without_copying_and_copies_nothing() {
    let mut screens = with_buttons();
    let talking = || talking_like_the_design(Scheme::Dark, (132, 40));
    screens.push(("a conversation", Box::new(talking)));
    screens.push(("the projects", Box::new(|| managing(Scheme::Dark))));
    for (name, make) in screens {
        let made = make();
        let clicked = |copies: bool, (x, y): (u16, u16)| {
            let mut app = made.clone();
            app.clipboard.copies = copies;
            render(&mut app, 132, 40);
            mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (x, y));
            render(&mut app, 132, 40);
            mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (x, y));
            assert_eq!(app.clipboard.take(), None, "{name}: {x}, {y}");
            let sent = format!("{:?} {:?}", app.to_session, app.asks);
            (render(&mut app, 132, 40), sent, app.leave)
        };
        let mut app = made.clone();
        render(&mut app, 132, 40);
        let buttons = app.hits.buttons().into_iter();
        let buttons = buttons.map(|(area, _)| (area.x, area.y));
        let grid = (0..40)
            .step_by(6)
            .flat_map(|y| (y % 5..132).step_by(29).map(move |x| (x, y)));
        for at in buttons.chain(grid).collect::<Vec<_>>() {
            assert!(clicked(true, at) == clicked(false, at), "{name}: {at:?}");
        }
    }
}

#[test]
fn the_results_that_were_read_for_the_board_are_shown_at_once_in_the_details() {
    let mut app = drawn(132, 40);
    let wanted = app.wanted().unwrap();
    assert_eq!((wanted.task, wanted.source), (id(4), None));

    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.wanted().unwrap().task, id(5));

    let overview = app.spaces.shown().selected_task().unwrap().clone();
    give_results(&mut app, results(&overview));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.wanted().unwrap().task, id(5));
    assert!(!text(&render(&mut app, 132, 40)).contains("Reading the results"));

    press(&mut app, KeyCode::Char('q'));
    let revision = app.wanted().unwrap().revision;
    put(&mut app, overview);
    assert_ne!(
        app.wanted().unwrap().revision,
        revision,
        "it may be another"
    );

    render(&mut app, 80, 24);
    assert_eq!(app.wanted(), None, "the list reads later");
}
