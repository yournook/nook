use std::time::Duration;

use nook_core::account::{AccountKey, Override, Script};
use nook_core::config::Kind;
use nook_core::protocol::{Request, Response};
use nook_core::usage::{Finding, Usage};
use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind};

use super::{Choice, RECENT};
use crate::app::{App, Bottom};
use crate::asker::Want;
use crate::fixtures::*;
use crate::parts::control;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::theme::Scheme;

const SIZE: (u16, u16) = (110, 34);

fn claude_code() -> Kind {
    Kind::of_template()
}

fn default() -> AccountKey {
    claude_code().into()
}

/// The board of a user with the account `work` too, where new agents use `chosen`.
fn board(chosen: AccountKey) -> App {
    let mut app = app(Scheme::Plain, Vec::new());
    (app.usage, app.accounts) = (Some(usage_with_work()), with_work(chosen));
    render(&mut app, SIZE.0, SIZE.1);
    app
}

/// The same after `keys`, without what the dialog asked when it was opened.
fn after(chosen: AccountKey, keys: &str) -> App {
    let mut app = board(chosen);
    type_keys(&mut app, keys);
    let looks = |want: &Want| matches!(want, Want::Daemon(it) if **it == Request::ListAccounts);
    app.asks.retain(|ask| !looks(&ask.want));
    app
}

/// What the daemon was asked for since the last time.
fn requests(app: &mut App) -> Vec<Request> {
    let asks = app.asks.drain(..);
    let requests = asks.filter_map(|ask| match ask.want {
        Want::Daemon(request) => Some(*request),
        _ => None,
    });
    requests.collect()
}

/// What the last row but one says as an error.
fn wrong(app: &App) -> &str {
    match &app.bottom {
        Bottom::Wrong(why) => why,
        other => panic!("{other:?}"),
    }
}

/// The usage of `work`, which was asked for so long ago.
fn asked_before(ago: Duration) -> Usage {
    let mut usage = usage_of_work([5, 49]);
    usage.answer.as_mut().unwrap().at = now() - ago;
    usage
}

#[test]
fn opening_the_dialog_asks_again_only_if_an_account_that_is_not_used_has_no_recent_numbers() {
    let recent = RECENT.saturating_sub(Duration::from_secs(1));
    let unknown = Usage::unknown(work());
    for (chosen, of_work, expected) in [
        (default(), unknown.clone(), Request::RefreshUsage),
        (default(), asked_before(RECENT), Request::RefreshUsage),
        // The daemon looks at least for what decides in place of the choice.
        (default(), asked_before(recent), Request::ListAccounts),
        // The daemon asks the one that is used by itself.
        (work(), unknown, Request::ListAccounts),
    ] {
        let mut app = board(chosen);
        app.clock = now();
        app.usage.as_mut().unwrap()[1] = of_work.clone();
        type_keys(&mut app, "u");
        assert_eq!(requests(&mut app), [expected], "{chosen:?} {of_work:?}");
    }
    // Without a choice, there can still be a kind that cannot tell its usage.
    let mut app = board(default());
    app.accounts = no_added_account();
    app.usage.as_mut().unwrap().remove(1);
    type_keys(&mut app, "u");
    assert_eq!(requests(&mut app), [Request::ListAccounts]);
}

#[test]
fn a_kind_that_cannot_tell_its_usage_is_there_without_numbers_and_says_so() {
    let mut app = board(default());
    app.accounts = with_opencode();
    app.usage = Some(vec![usage([100, 61]).remove(0)]);
    type_keys(&mut app, "u");
    let shown = screen(&mut app, SIZE);
    let rows: Vec<_> = shown.lines().map(str::trim_end).collect();
    let head = rows
        .iter()
        .position(|row| row.contains("OpenCode"))
        .unwrap();
    assert!(
        rows[head].contains("Nook does not know its usage"),
        "{shown}"
    );
    for (row, name) in rows[head + 1..].iter().zip(["default", "private"]) {
        assert!(row.contains(name) && !row.contains('%'), "{shown}");
        assert!(!row.contains("asked"), "{shown}");
    }
    assert_eq!(
        shown.matches("does not know its usage").count(),
        1,
        "{shown}"
    );
    // Claude Code is at its limit, and nobody knows that of OpenCode.
    assert!(
        shown.contains("No agent of Claude Code can work until"),
        "{shown}"
    );
    assert!(!shown.contains("no agent can work"), "{shown}");

    // It goes if no project uses it and there is nothing to choose.
    app.accounts.accounts.retain(|it| it.name != "private");
    assert!(screen(&mut app, SIZE).contains("OpenCode"));
    app.accounts.without_usage.clear();
    assert!(!screen(&mut app, SIZE).contains("OpenCode"));
}

#[test]
fn who_removes_an_account_that_cannot_sign_out_reads_that_its_logins_may_stay_valid() {
    let mut app = board(default());
    app.accounts = with_opencode();
    app.usage = Some(Vec::new());
    type_keys(&mut app, "ujD");
    let shown = screen(&mut app, SIZE);
    for says in [
        "Remove private?",
        "logins and conversations",
        "OpenCode meanwhile",
        "The logins may stay",
    ] {
        assert!(shown.contains(says), "{says}: {shown}");
    }
    assert!(!shown.contains("signs out of it"), "{shown}");
    assert!(!shown.contains("then use default"), "{shown}");
    // All of it has room, also with the longest name.
    let longest = "a".repeat(20);
    for account in &mut app.accounts.accounts {
        let is_removed = account.name == "private";
        account.is_chosen = is_removed || account.key.kind != opencode();
        if is_removed {
            account.name.clone_from(&longest);
        }
    }
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("use default."), "{shown}");

    // What is left of one can have all of that.
    for account in &mut app.accounts.accounts {
        account.is_left_over = account.name == longest;
    }
    let shown = screen(&mut app, SIZE);
    for says in ["what is left of aaaa", "Nook deletes", "stay valid."] {
        assert!(shown.contains(says), "{says}: {shown}");
    }
    assert!(!shown.contains("sign out of it"), "{shown}");
}

#[test]
fn an_account_that_is_left_over_can_only_be_deleted() {
    let mut app = board(default());
    app.accounts = left_over();
    // It is there also if no project uses the kind.
    app.usage = Some(Vec::new());
    type_keys(&mut app, "uj");
    let why = "Adding or removing work did not come to its end, so no agent uses it. D deletes \
               what is left.";
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("! left over"), "{shown}");
    assert!(shown.contains("Adding or removing work did not"), "{shown}");
    assert!(
        shown.contains("│  D delete   r ask again   esc close "),
        "{shown}"
    );
    for key in ["\n", "e"] {
        app.bottom = Bottom::Wrong(String::new());
        type_keys(&mut app, key);
        assert_eq!(wrong(&app), why);
        assert!(app.account_dialog.question.is_none());
    }
    // That was asked when the dialog was opened.
    assert_eq!(requests(&mut app), [Request::ListAccounts]);

    type_keys(&mut app, "D");
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Delete what is left of work?"), "{shown}");
    assert!(shown.contains("cannot sign out of it."), "{shown}");
    type_keys(&mut app, "\n");
    let expected = Request::RemoveAccount {
        account: work(),
        without_sign_out: false,
    };
    assert_eq!(requests(&mut app), [expected]);
}

#[test]
fn the_keys_begin_at_the_account_that_is_used_and_stop_at_both_ends() {
    let codex = AccountKey::from(codex());
    let all = [
        Choice::Account(default()),
        Choice::Account(work()),
        Choice::Add(claude_code()),
        Choice::Account(codex),
        Choice::Add(codex.kind),
    ];
    assert_eq!(board(default()).account_choices(), all);
    for (chosen, keys, expected) in [
        (default(), "u", 0),
        (work(), "u", 1),
        (default(), "uk", 0),
        (default(), "uj", 1),
        (default(), "ujjj", 3),
        (default(), "ujjjjjjj", 4),
        (default(), "ujjjjjjjk", 3),
        // It begins there again when it is opened again.
        (default(), "ujjuu", 0),
    ] {
        let app = after(chosen, keys);
        assert_eq!(app.account_choice(), Some(all[expected]), "{keys}");
    }
    let mut app = after(default(), "u");
    press(&mut app, KeyCode::Down);
    assert_eq!(app.account_choice(), Some(all[1]));
    press(&mut app, KeyCode::Up);
    assert_eq!(app.account_choice(), Some(all[0]));
    render(&mut app, SIZE.0, SIZE.1);
    mouse(&mut app, MouseEventKind::ScrollDown, (50, 12));
    assert_ne!(app.account_choice(), Some(all[0]));

    // The account with the keys was removed.
    type_keys(&mut app, "ukkkkkkuj");
    app.accounts = no_added_account();
    assert_eq!(app.account_choice(), Some(all[0]));
}

#[test]
fn enter_uses_the_account_at_once_and_does_nothing_with_the_one_that_is_used() {
    let mut app = after(default(), "uj\n");
    assert_eq!(requests(&mut app), [Request::UseAccount(work())]);
    assert!(app.shows_usage && app.account_dialog.question.is_none());
    let mut app = after(work(), "uk\n");
    assert_eq!(requests(&mut app), [Request::UseAccount(default())]);
    assert_eq!(requests(&mut after(work(), "u\n")), []);

    let mut held = after(default(), "uj");
    press(&mut held, control('e'));
    assert!(held.account_dialog.question.is_none());
}

#[test]
fn a_click_chooses_a_row_and_a_second_one_uses_it() {
    let mut app = after(default(), "u");
    let shown = screen(&mut app, SIZE);
    let row = shown.lines().position(|line| line.contains("  work "));
    let at = (40, u16::try_from(row.unwrap()).unwrap());
    click(&mut app, at);
    assert_eq!(app.account_choice(), Some(Choice::Account(work())));
    assert_eq!(requests(&mut app), []);
    click(&mut app, at);
    assert_eq!(requests(&mut app), [Request::UseAccount(work())]);

    // A question is about the row, so another one cannot be chosen meanwhile.
    type_keys(&mut app, "D");
    render(&mut app, SIZE.0, SIZE.1);
    click(&mut app, at);
    click(&mut app, (at.0, at.1 + 1));
    assert_eq!(app.account_choice(), Some(Choice::Account(work())));
    assert_eq!(requests(&mut app), []);
}

#[test]
fn removing_asks_first_and_is_not_possible_for_the_default_or_while_an_agent_runs() {
    let mut app = after(default(), "ujD");
    assert_eq!(requests(&mut app), []);
    assert!(screen(&mut app, SIZE).contains("Remove work? Nook signs out of it"));
    type_keys(&mut app, "x");
    assert!(app.account_dialog.question.is_some());
    type_keys(&mut app, "\n");
    let expected = Request::RemoveAccount {
        account: work(),
        without_sign_out: false,
    };
    assert_eq!(requests(&mut app), [expected]);
    assert!(app.account_dialog.question.is_none());

    for keys in ["ujD\u{1b}", "ujDq"] {
        let mut app = after(default(), keys);
        assert!(
            app.shows_usage && app.account_dialog.question.is_none(),
            "{keys:?}"
        );
        assert_eq!(requests(&mut app), []);
    }

    let app = after(default(), "uD");
    let why = "default is your login without Nook, so it cannot be removed.";
    assert_eq!(wrong(&app), why);
    assert!(app.account_dialog.question.is_none());

    let mut app = after(default(), "uj");
    app.accounts.accounts[1].running = 1;
    type_keys(&mut app, "D");
    assert!(wrong(&app).starts_with("work is used by a running agent."));
    assert!(app.account_dialog.question.is_none());
}

#[test]
fn renaming_begins_with_the_name_of_today_and_refuses_that_of_another_account() {
    let mut app = after(default(), "uje");
    assert!(screen(&mut app, SIZE).contains("Another name of work:"));
    // The name that it has is no other account.
    type_keys(&mut app, "\n");
    let to = |name: &str| Request::RenameAccount {
        account: work(),
        name: name.parse().unwrap(),
    };
    assert_eq!(requests(&mut app), [to("work")]);

    let mut app = after(default(), "uje");
    app.event(Event::Paste("shop".to_owned()));
    type_keys(&mut app, "2\n");
    assert_eq!(requests(&mut app), [to("workshop2")]);

    let mut app = after(default(), "uj");
    let mut private = app.accounts.accounts[1].clone();
    private.name = "private".to_owned();
    private.key.id = Some("00000001".to_owned().try_into().unwrap());
    app.accounts.accounts.insert(2, private);
    type_keys(&mut app, "je");
    press(&mut app, control('u'));
    type_keys(&mut app, "work\n");
    let why = "There is an account work of Claude Code already.";
    assert_eq!(wrong(&app), why);
    assert!(app.account_dialog.question.is_some());
    assert_eq!(requests(&mut app), []);

    let app = after(default(), "ue");
    assert!(wrong(&app).ends_with("so it cannot be renamed."));
}

#[test]
fn a_new_account_needs_a_name_that_is_free_for_its_kind() {
    for (name, why) in [
        ("", "it is blank"),
        ("a/b", "use only letters"),
        ("default", "without Nook"),
        ("work", "There is an account work of Claude Code already."),
    ] {
        let app = after(default(), &format!("ujj\n{name}\n"));
        assert!(wrong(&app).contains(why), "{name}: {}", wrong(&app));
        assert!(app.account_dialog.question.is_some() && app.sign_in.is_none());
    }
    // Codex has none of that name.
    let app = after(default(), "ujjjj\nwork\n");
    assert!(app.sign_in.is_some() && app.account_dialog.question.is_none());

    // Letters that are keys elsewhere are part of the name.
    let mut app = after(default(), "ujj\nqruD");
    assert!(app.shows_usage);
    assert!(screen(&mut app, SIZE).contains(" qruD "));
    type_keys(&mut app, "\u{1b}");
    assert!(app.shows_usage && app.account_dialog.question.is_none());
}

#[test]
fn a_letter_of_another_script_says_why_nothing_happens() {
    let app = after(default(), "uщ");
    assert_eq!(wrong(&app), crate::input::LETTER_HINT);
}

/// The dialog with `running` agents of each account of Claude Code, and the keys at `choice`.
fn said_with(running: [usize; 2], chosen: AccountKey, keys: &str) -> String {
    let mut app = board(chosen);
    for (account, running) in app.accounts.accounts.iter_mut().zip(running) {
        account.running = running;
    }
    type_keys(&mut app, keys);
    screen(&mut app, SIZE)
}

#[test]
fn the_row_below_says_what_stays_and_what_changes() {
    for (running, chosen, keys, expected) in [
        ([0, 0], default(), "u", " New tasks use default. "),
        ([0, 0], default(), "uj", " New tasks will use work. "),
        (
            [1, 0],
            default(),
            "uj",
            " 1 running task stays with default. New ones will use work. ",
        ),
        (
            [2, 0],
            default(),
            "uj",
            " 2 running tasks stay with default. New ones will use work. ",
        ),
        // Those of the account itself do not change.
        (
            [2, 3],
            work(),
            "u",
            " 2 running tasks stay with default. New ones use work. ",
        ),
        ([2, 0], default(), "u", " New tasks use default. "),
    ] {
        let shown = said_with(running, chosen, keys);
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }

    let mut app = board(default());
    let mut third = app.accounts.accounts[1].clone();
    third.key.id = Some("00000001".to_owned().try_into().unwrap());
    app.accounts.accounts.insert(2, third);
    app.accounts.accounts[0].running = 1;
    app.accounts.accounts[2].running = 1;
    type_keys(&mut app, "uj");
    let shown = screen(&mut app, SIZE);
    let expected = " The running tasks keep their accounts. New ones will use work. ";
    assert!(shown.contains(expected), "{shown}");
}

#[test]
fn a_variable_that_decides_about_the_login_is_named_if_there_is_a_choice() {
    let variable = Override {
        kind: claude_code(),
        variable: "CLAUDE_CONFIG_DIR".to_owned(),
        projects: None,
        is_from_shell: true,
    };
    let script = Script {
        kind: claude_code(),
        command: "/own/claude-2".to_owned(),
        projects: vec!["app".to_owned()],
    };
    let says = [
        "The choice has no effect: CLAUDE_CONFIG_DIR",
        "The choice may have no effect in app: Claude Code runs there",
    ];
    let has = |app: &mut App| {
        let shown = screen(app, SIZE);
        says.map(|says| shown.contains(says))
    };
    let mut app = after(default(), "u");
    app.accounts.overrides.push(variable.clone());
    assert_eq!(has(&mut app), [true, false]);
    app.accounts.scripts.push(script.clone());
    assert_eq!(has(&mut app), [true, true]);
    // They are not about Codex.
    type_keys(&mut app, "jjj");
    assert_eq!(has(&mut app), [false, false]);

    let mut app = after(default(), "u");
    app.accounts = no_added_account();
    app.accounts.overrides.push(variable);
    app.accounts.scripts.push(script);
    assert_eq!(has(&mut app), [false, false]);
}

/// Gives the user `count` scripts, each in a project of its own. The sentence of each takes two
/// rows at 80 columns.
fn with_scripts(app: &mut App, count: usize) {
    let scripts = (0..count).map(|nr| Script {
        kind: claude_code(),
        command: format!("/own/script-{nr}"),
        projects: vec![format!("project-{nr}")],
    });
    app.accounts.scripts = scripts.collect();
}

/// How many of the rows of the dialog are about scripts, and whether the last one of them says
/// where the rest is.
fn rows_about_scripts(shown: &str) -> (usize, bool) {
    let rows: Vec<_> = shown.lines().collect();
    let is_first = |row: &&str| row.contains("The choice may have no effect");
    let first = rows.iter().position(is_first).expect("there is a warning");
    let inside = rows[first..].iter().filter_map(|row| row.split('│').nth(1));
    let said: Vec<_> = inside.take_while(|row| !row.trim().is_empty()).collect();
    let refers = said
        .iter()
        .filter(|row| row.contains("`nook account list`"));
    let is_last = refers.count() == 1 && said.last().unwrap().contains("tells the rest.");
    (said.len(), is_last)
}

#[test]
fn many_warnings_leave_room_for_the_accounts_and_say_where_the_rest_is() {
    let small = (80, 24);
    let buttons = " enter use   e rename   D remove   r ask again   esc close ";
    let has_all = |shown: &str, added: usize| {
        let adds = shown.matches("+ add an account").count();
        assert_eq!(adds, 2, "{shown}");
        assert_eq!(shown.matches("● default  ").count(), 2, "{shown}");
        for name in (0..added).map(|nr| format!("  added-{nr}  ")) {
            assert!(shown.contains(&name), "{name}\n{shown}");
        }
    };
    for (added, count, expected) in [
        (1, 3, (6, false)),
        (1, 4, (6, true)),
        (1, 40, (6, true)),
        // More accounts leave less room, down to two rows. After that, the accounts scroll.
        (4, 3, (4, true)),
        (5, 40, (3, true)),
        (6, 40, (2, true)),
        (9, 40, (2, true)),
    ] {
        let mut app = after(default(), "uj");
        with_scripts(&mut app, count);
        let work = app.accounts.accounts.remove(1);
        for nr in (0..added).rev() {
            let mut account = work.clone();
            account.name = format!("added-{nr}");
            if nr > 0 {
                account.key.id = Some(format!("0000000{nr}").try_into().unwrap());
            }
            app.accounts.accounts.insert(1, account);
        }
        let shown = screen(&mut app, small);
        if added <= 6 {
            has_all(&shown, added);
        }
        assert!(shown.contains("›  added-0  "), "{shown}");
        assert!(shown.contains(buttons), "{shown}");
        assert_eq!(rows_about_scripts(&shown), expected, "{shown}");
        // More room is no reason for more rows.
        let shown = screen(&mut app, SIZE);
        assert!(rows_about_scripts(&shown).0 <= 6, "{shown}");
    }

    // One sentence alone can need more.
    let mut app = after(default(), "uj");
    with_scripts(&mut app, 1);
    app.accounts.scripts[0].projects = vec!["a project ".repeat(50)];
    let shown = screen(&mut app, small);
    assert_eq!(rows_about_scripts(&shown), (6, true), "{shown}");

    // The reason why there are no numbers needs room, too.
    let mut app = after(default(), "uj");
    with_scripts(&mut app, 40);
    let long = "Claude Code did not answer. ".repeat(6);
    let failed = Finding::Unavailable {
        reason: long,
        earlier: None,
    };
    let of_work = &mut app.usage.as_mut().unwrap()[1];
    of_work.answer.as_mut().unwrap().finding = failed;
    let shown = screen(&mut app, small);
    assert!(shown.contains("usage unavailable"), "{shown}");
    assert!(shown.contains("Claude Code did not answer."), "{shown}");
    assert!(shown.contains("`nook account list` tells the rest."));
    assert_eq!(shown.matches("+ add an account").count(), 2, "{shown}");
    assert!(shown.contains(buttons), "{shown}");

    for (keys, question, buttons) in [
        ("D", "Remove work?", " enter remove   esc back "),
        ("e", "Another name of work:", " enter rename   esc back "),
    ] {
        let mut app = after(default(), "uj");
        with_scripts(&mut app, 40);
        type_keys(&mut app, keys);
        let shown = screen(&mut app, small);
        assert!(shown.contains(question), "{shown}");
        assert!(shown.contains(buttons), "{shown}");
        assert_eq!(shown.matches("+ add an account").count(), 2, "{shown}");
    }
}

#[test]
fn the_command_that_tells_the_rest_of_the_warnings_is_for_the_same_machine() {
    for (host, command) in [
        ("build", "`nook --host build account list` tells the rest."),
        (
            "a-very-long-name-of-a-server.example.com",
            "tells the rest.",
        ),
    ] {
        let mut app = after(default(), "uj");
        app.machine = machine(host);
        with_scripts(&mut app, 40);
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains(command), "{shown}");
        assert!(shown.contains(&format!("--host {host}")), "{shown}");
        assert_eq!(shown.matches("+ add an account").count(), 2, "{shown}");
    }
}

#[test]
fn a_warning_cannot_change_the_screen() {
    let mut app = after(default(), "u");
    app.accounts.scripts = vec![Script {
        kind: claude_code(),
        command: "/own/\u{1b}[2Jit".to_owned(),
        projects: vec!["web\u{202e}".to_owned()],
    }];
    let shown = screen(&mut app, SIZE);
    let escaped = r"no effect in web\u{202e}: Claude Code runs";
    assert!(shown.contains(escaped), "{shown}");
    assert!(shown.contains(r"\u{1b}[2Jit"), "{shown}");
    assert!(!shown.contains(['\u{1b}', '\u{202e}']), "{shown}");
}

#[test]
fn removing_the_account_that_is_used_says_which_one_takes_its_place() {
    let then = "New tasks then use default.";
    for (chosen, is_said) in [(work(), true), (default(), false)] {
        let mut app = after(chosen, "ukkjD");
        for size in [SIZE, (80, 24)] {
            let shown = screen(&mut app, size);
            let words: Vec<_> = shown.split(['│', ' ', '\n']).collect();
            let said = words.into_iter().filter(|word| !word.is_empty());
            let said = said.collect::<Vec<_>>().join(" ");
            assert!(said.contains("Remove work?"), "{shown}");
            assert_eq!(said.contains(then), is_said, "{shown}");
        }
    }
}

#[test]
fn why_an_account_has_no_numbers_is_said_once() {
    let reason = "Claude Code did not answer within 120s.";
    let failed = Usage {
        account: work().id,
        ..failed_after(RECENT * 100, [5, 49]).remove(0)
    };
    for (chosen, keys, count) in [
        (default(), "u", 0),
        (default(), "uj", 1),
        // Then it is among the details of the account.
        (work(), "u", 1),
    ] {
        let mut app = board(chosen);
        app.usage.as_mut().unwrap()[1] = failed.clone();
        type_keys(&mut app, keys);
        let shown = screen(&mut app, SIZE);
        assert_eq!(shown.matches(reason).count(), count, "{keys}\n{shown}");
        assert!(shown.contains("usage unavailable"), "{shown}");
    }
}

#[test]
fn the_buttons_are_those_that_the_row_has() {
    for (keys, expected) in [
        ("u", " r ask again   esc close  "),
        (
            "uj",
            " enter use   e rename   D remove   r ask again   esc close ",
        ),
        ("ujj", " enter add   r ask again   esc close "),
        ("ujD", " enter remove   esc back "),
        ("uje", " enter rename   esc back "),
        ("ujj\n", " enter sign in   esc back "),
    ] {
        let shown = screen(&mut after(default(), keys), SIZE);
        assert!(shown.contains(expected), "{keys}\n{shown}");
    }
    let shown = screen(&mut after(work(), "u"), SIZE);
    assert!(shown.contains("│  e rename   D remove "), "{shown}");
}

/// The sign-in to the new account `private` with `output` on its terminal, and its number.
fn signing_in(output: &str) -> (App, u64) {
    let mut app = after(default(), "ujj\nprivate\n");
    requests(&mut app);
    let number = sign_in_says(&mut app, SIZE, output);
    (app, number)
}

/// What was typed for the agent.
fn typed(app: &mut App) -> Vec<Vec<u8>> {
    let commands = app.to_sign_in.drain(..);
    let typed = commands.filter_map(|command| match command {
        Command::Type(bytes) => Some(bytes),
        _ => None,
    });
    typed.collect()
}

fn is_cancelled(app: &App) -> bool {
    matches!(app.to_sign_in.last(), Some(Command::Close))
}

#[test]
fn a_sign_in_begins_once_with_the_size_of_its_terminal_and_follows_the_window() {
    let (mut app, _) = signing_in("");
    let begun = std::mem::take(&mut app.to_sign_in);
    let [Command::SignIn { name, size, .. }] = &begun[..] else {
        panic!("{begun:?}")
    };
    assert_eq!(name.as_str(), "private");
    assert_eq!((size.rows.get(), size.cols.get()), (28, 108));
    app.settle_sign_in();
    assert_eq!(app.to_sign_in.len(), 0);

    render(&mut app, SIZE.0 - 10, SIZE.1);
    app.settle_sign_in();
    let [Command::Resize(size)] = app.to_sign_in[..] else {
        panic!("{:?}", app.to_sign_in)
    };
    assert_eq!((size.rows.get(), size.cols.get()), (28, 98));
}

#[test]
fn what_a_sign_in_shows_is_in_no_message_for_developers() {
    let (app, _) = signing_in("the code is s3cret");
    let said = format!("{:?}", app.sign_in);
    assert!(said.contains("private"), "{said}");
    assert!(!said.contains("s3cret"), "{said}");
}

#[test]
fn the_cursor_is_where_the_agent_that_signs_in_has_it_and_hidden_if_it_hides_it() {
    for (output, column, row, is_visible) in [
        ("one\r\n\r\n\r\n\r\nPaste > ", 8, 4, true),
        ("\u{1b}[?25lone > ", 6, 0, false),
    ] {
        let (mut app, _) = signing_in(output);
        let mut terminal = render_at(&mut app, now(), SIZE);
        let area = app.hits.text(Place::SignIn).unwrap();
        assert!(area.x > 0 && area.y > 0, "{area:?}");
        let backend = terminal.backend_mut();
        assert_eq!(backend.cursor_visible(), is_visible, "{output}");
        if is_visible {
            backend.assert_cursor_position((area.x + column, area.y + row));
        }
    }
}

#[test]
fn every_key_but_ctrl_g_goes_to_the_agent_that_signs_in() {
    let (mut app, _) = signing_in("Paste code here > ");
    app.to_sign_in.clear();
    type_keys(&mut app, "qu\u{1b}");
    app.event(Event::Paste("a code".to_owned()));
    let mut released = ratatui::crossterm::event::KeyEvent::from(KeyCode::Char('x'));
    released.kind = KeyEventKind::Release;
    app.event(Event::Key(released));
    let expected = [&b"q"[..], b"u", b"\x1b", b"a code"];
    assert_eq!(typed(&mut app), expected);
    assert!(app.sign_in.is_some());

    // This is `ctrl+g` on a Russian keyboard.
    press(&mut app, control('п'));
    assert_eq!(wrong(&app), crate::input::LETTER_HINT);
    assert_eq!(typed(&mut app), [b""; 0]);
    type_keys(&mut app, "п");
    press(&mut app, control('c'));
    assert_eq!(typed(&mut app), ["п".as_bytes(), b"\x03"]);

    press(&mut app, control('g'));
    assert!(app.sign_in.is_none() && is_cancelled(&app));
    assert!(app.shows_usage, "the accounts are still there");
    let said = format!("{:?}", app.bottom);
    assert!(said.contains("The sign-in was cancelled."), "{said}");
}

/// Where `text` is on a screen of this `size`.
fn place_of(app: &mut App, size: (u16, u16), text: &str) -> (u16, u16) {
    let shown = screen(app, size);
    let found = shown.lines().zip(0..).find_map(|(line, row)| {
        let (before, _) = line.split_once(text)?;
        Some((u16::try_from(before.chars().count()).unwrap(), row))
    });
    found.unwrap_or_else(|| panic!("{shown}"))
}

#[test]
fn a_click_on_cancel_cancels_the_sign_in() {
    let (mut app, _) = signing_in("");
    let at = place_of(&mut app, SIZE, "ctrl+g cancel");
    click(&mut app, at);
    assert!(app.sign_in.is_none() && is_cancelled(&app) && app.shows_usage);
}

#[test]
fn the_wheel_leaves_the_row_that_a_question_is_about() {
    let mut app = after(default(), "ujD");
    render(&mut app, SIZE.0, SIZE.1);
    mouse(&mut app, MouseEventKind::ScrollDown, (50, 12));
    assert_eq!(app.account_choice(), Some(Choice::Account(work())));
    assert!(app.account_dialog.question.is_some());
}

#[test]
fn the_wheel_over_a_sign_in_leaves_the_row_behind_it() {
    let (mut app, _) = signing_in("");
    let adds = Some(Choice::Add(claude_code()));
    for direction in [MouseEventKind::ScrollUp, MouseEventKind::ScrollDown] {
        mouse(&mut app, direction, (50, 12));
        assert_eq!(app.account_choice(), adds);
    }
    // So this asks for a name again, and chooses no account.
    press(&mut app, control('g'));
    type_keys(&mut app, "\n");
    assert!(app.account_dialog.question.is_some());
    assert_eq!(requests(&mut app), []);
}

#[test]
fn the_row_with_the_keys_is_there_also_if_not_all_accounts_fit() {
    let mut app = after(default(), "u");
    let work = app.accounts.accounts[1].clone();
    for number in 1..=20 {
        let mut more = work.clone();
        more.name = format!("more{number}");
        more.key.id = Some(format!("{number:08x}").try_into().unwrap());
        app.accounts.accounts.insert(1 + number, more);
    }
    let size = (80, 24);
    let shown = screen(&mut app, size);
    assert!(shown.contains("› ● default"), "{shown}");
    assert!(shown.contains("│ Claude Code "), "{shown}");
    assert!(!shown.contains("more20"), "{shown}");

    type_keys(&mut app, &"j".repeat(21));
    let shown = screen(&mut app, size);
    assert!(shown.contains("›  more20"), "{shown}");
    assert!(!shown.contains("● default"), "{shown}");
    // A click means the row that is there now.
    let at = place_of(&mut app, size, "more19");
    click(&mut app, at);
    let shown = screen(&mut app, size);
    assert!(shown.contains("›  more19"), "{shown}");
}

#[test]
fn the_cross_closes_only_what_is_on_top() {
    let (mut app, _) = signing_in("");
    let cross = |app: &mut App| {
        render(app, SIZE.0, SIZE.1);
        let (_, cross) = app.hits.window();
        click(app, (cross.x + 1, cross.y));
    };
    // A click beside it would lose a sign-in that has begun.
    render(&mut app, SIZE.0, SIZE.1);
    for row in [0, SIZE.1 - 2, SIZE.1 - 1] {
        click(&mut app, (SIZE.0 - 5, row));
        assert!(app.sign_in.is_some(), "{row}");
    }
    cross(&mut app);
    assert!(app.sign_in.is_none() && is_cancelled(&app) && app.shows_usage);
    type_keys(&mut app, "\n");
    assert!(app.account_dialog.question.is_some());
    cross(&mut app);
    assert!(app.account_dialog.question.is_none() && app.shows_usage);
    cross(&mut app);
    assert!(!app.shows_usage);
}

#[test]
fn an_account_that_was_added_gets_the_keys_but_is_not_used_yet() {
    let (mut app, number) = signing_in("");
    let mut added = with_work(default()).accounts.remove(1);
    added.name = "private".to_owned();
    added.key.id = Some("00000001".to_owned().try_into().unwrap());
    let what = What::Message(Response::AccountAdded(added.clone()));
    assert!(app.sign_in_said(Update { number, what }).is_none());
    app.accounts.accounts.insert(2, added.clone());

    assert!(app.sign_in.is_none());
    assert_eq!(app.account_choice(), Some(Choice::Account(added.key)));
    assert_eq!(requests(&mut app), []);
    let shown = screen(&mut app, SIZE);
    assert!(
        shown.contains("Added private. enter lets new agents use it."),
        "{shown}"
    );
}

#[test]
fn a_sign_in_that_failed_says_why_until_a_key_closes_it() {
    for key in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
        let (mut app, number) = signing_in("The code is not valid.");
        let what = What::Lost("it failed".to_owned());
        assert!(app.sign_in_said(Update { number, what }).is_none());
        app.to_sign_in.clear();
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains("The code is not valid."), "{shown}");
        assert!(shown.contains("it failed"), "{shown}");
        app.settle_sign_in();

        type_keys(&mut app, "x");
        assert!(app.sign_in.is_some() && app.to_sign_in.is_empty());
        app.bottom = Bottom::Keys;
        press(&mut app, key);
        assert!(app.sign_in.is_none() && app.shows_usage);
        let said = format!("{:?}", app.bottom);
        assert!(!said.contains("cancelled"), "{said}");
    }
}

#[test]
fn what_another_session_says_is_not_for_the_sign_in() {
    let (mut app, number) = signing_in("");
    let lost = |number| Update {
        number,
        what: What::Lost("it failed".to_owned()),
    };
    assert!(app.sign_in_said(lost(number + 1)).is_some());
    assert!(!screen(&mut app, SIZE).contains("it failed"));
    press(&mut app, control('g'));
    assert!(app.sign_in_said(lost(number)).is_some());
}

#[test]
fn nothing_of_the_terminal_of_a_sign_in_is_in_its_debug_text() {
    let (app, _) = signing_in("the-secret");
    assert!(!format!("{:?}", app.sign_in).contains("the-secret"));
}

#[test]
fn an_account_has_no_summary_only_until_it_is_asked() {
    let too_old = asked_before(Duration::from_hours(24 * 30));
    let not_used = Usage {
        answer: found(Finding::NotUsed).remove(0).answer,
        ..Usage::unknown(work())
    };
    for (of_work, expected) in [
        (Usage::unknown(work()), "work      not asked yet "),
        (
            Usage {
                asking: true,
                ..Usage::unknown(work())
            },
            "work      asking… ",
        ),
        (too_old, "work                    "),
        (not_used, "work                    "),
        (
            usage_of_work([85, 49]),
            "work      5h ! 85% 3h41m     week   49% 1d8h ",
        ),
        (
            usage_of_work([5, 100]),
            "work      ! limit until Sat 16:00  ",
        ),
    ] {
        let mut app = after(default(), "u");
        app.usage.as_mut().unwrap()[1] = of_work;
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    let mut app = after(default(), "u");
    app.usage.as_mut().unwrap().remove(1);
    assert!(screen(&mut app, SIZE).contains("work                    "));
}

#[test]
fn a_kind_with_several_accounts_is_there_also_if_no_project_uses_it() {
    let mut app = after(default(), "u");
    app.usage = Some(vec![usage_of_codex([30, 12])]);
    let shown = screen(&mut app, SIZE);
    assert!(
        shown.contains(" Claude Code ") && shown.contains(" work "),
        "{shown}"
    );
    app.accounts = no_added_account();
    let shown = screen(&mut app, SIZE);
    assert!(
        !shown.contains(" Claude Code ") && shown.contains(" Codex "),
        "{shown}"
    );
}

#[test]
fn a_small_window_shows_the_details_only_of_the_kind_with_the_keys_and_then_none() {
    let details = |app: &mut App, rows| {
        let shown = screen(app, (80, rows));
        let claude_code = shown.contains("credits ");
        (claude_code, shown.contains("10:10"), shown)
    };
    let mut app = after(default(), "u");
    let larger = "a larger window shows more";
    let (claude_code, codex, shown) = details(&mut app, 34);
    assert!(claude_code && codex && !shown.contains(larger), "{shown}");
    let (claude_code, codex, shown) = details(&mut app, 23);
    assert!(claude_code && !codex && shown.contains(larger), "{shown}");
    type_keys(&mut app, "jjj");
    let (claude_code, codex, shown) = details(&mut app, 23);
    assert!(!claude_code && codex && shown.contains(larger), "{shown}");
    let (claude_code, codex, shown) = details(&mut app, 19);
    assert!(!claude_code && !codex && shown.contains(larger), "{shown}");
    assert!(shown.contains("› ● default"), "{shown}");
}

#[test]
fn a_file_with_the_accounts_that_cannot_be_read_says_so() {
    let mut app = after(default(), "u");
    app.accounts.problem = Some("line 3 is wrong".to_owned());
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(" accounts unavailable "), "{shown}");
    assert!(shown.contains(" line 3 is wrong "), "{shown}");
}
