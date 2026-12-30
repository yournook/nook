use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{LeadKey, Request, Response};
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;

use super::{MayChange, Part, does_now};
use crate::app::{App, Bottom};
use crate::asker::{Answer, Got, Then, Want, Work};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::project_form::{Change, Changed};
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (80, 24);
const OFF: LeadMay = LeadMay {
    issues: FromIssues::Off,
    small_things: false,
};
const BOTH: LeadMay = LeadMay {
    issues: FromIssues::Add,
    small_things: true,
};

/// The dialog of the project `app` of the group `shop`, or of the group, before the daemon has said
/// what its lead may do. Returns the lead that it was asked about too.
fn opened(entry: &str) -> (App, LeadKey) {
    let mut app = grouped(Scheme::Plain);
    if entry == "shop" {
        app.show_entry(&group("shop"));
    } else {
        app.show(&name(entry));
    }
    type_keys(&mut app, "\u{10}");
    app.asks.clear();
    type_keys(&mut app, "e");
    let ask = app.asks.pop().expect("the daemon was asked");
    assert!(app.asks.is_empty());
    assert!(matches!(ask.then, Then::LeadMay { .. }), "{ask:?}");
    let Want::Daemon(request) = ask.want else {
        panic!("{ask:?}");
    };
    let Request::LetLead {
        lead,
        issues: None,
        small_things: None,
    } = *request
    else {
        panic!("it only asks: {request:?}");
    };
    (app, lead)
}

fn tell(app: &mut App, got: Result<Response, &str>) {
    let form = app.project_form.as_ref().unwrap().number;
    app.answered(Answer {
        then: Then::LeadMay { form },
        got: got.map(Got::Response).map_err(str::to_owned),
    });
}

/// The same once the daemon has said that it may do `may`.
fn dialog(entry: &str, may: LeadMay) -> App {
    let (mut app, _) = opened(entry);
    tell(&mut app, Ok(Response::LeadMay(may)));
    app
}

fn seen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// What enter asks for, or `None` if it only closes the dialog.
fn saved(app: &mut App) -> Option<Work> {
    press(app, KeyCode::Enter);
    match app.asks.pop().map(answers::asked) {
        Some((_, Asked::Project(work))) => Some(work),
        None => {
            assert!(app.project_form.is_none());
            None
        }
        other => panic!("{other:?}"),
    }
}

fn change(issues: Option<FromIssues>, small_things: Option<bool>) -> MayChange {
    MayChange {
        issues,
        small_things,
    }
}

/// <https://github.com/yournook/nook/issues/615>
#[test]
fn the_dialog_of_a_project_and_of_a_group_shows_both_parts_and_what_a_lead_never_does() {
    for (entry, of) in [("app", of_project("app")), ("shop", of_group("shop"))] {
        let (mut app, lead) = opened(entry);
        assert_eq!(lead, of);
        let screen = seen(&mut app);
        assert!(screen.contains("issues        …"), "{screen}");

        tell(&mut app, Ok(Response::LeadMay(OFF)));
        let screen = seen(&mut app);
        for says in [
            "the lead may, without being asked",
            "issues        ‹ off ›  suggest tasks   add tasks",
            "needs you     ‹ off ›  deal with small things",
            "              never merges, approves, or drops",
        ] {
            assert!(screen.contains(says), "{says}: {screen}");
        }

        let screen = seen(&mut dialog(entry, BOTH));
        for says in [
            "issues        off   suggest tasks   ‹ add tasks ›",
            "needs you     off   ‹ deal with small things ›",
        ] {
            assert!(screen.contains(says), "{says}: {screen}");
        }
    }
    // The other dialogs have nothing to do with the lead.
    for key in ["n", "s", "D"] {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, &format!("\u{10}{key}"));
        assert!(!seen(&mut app).contains("the lead may"), "{key}");
    }
}

#[test]
fn tab_goes_through_the_rows_and_the_arrows_choose_and_stop_at_the_ends() {
    let mut app = dialog("app", OFF);
    for hint in ["tab  group", "tab  the lead", "tab  next", "tab  name"] {
        let screen = seen(&mut app);
        assert!(screen.contains(hint), "{hint}: {screen}");
        press(&mut app, KeyCode::Tab);
    }
    assert!(seen(&mut app).contains("tab  group"));

    // Back over the end, to the last row.
    press(&mut app, KeyCode::BackTab);
    press(&mut app, KeyCode::Left);
    assert!(seen(&mut app).contains("needs you     ‹ off ›"));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Right);
    assert!(seen(&mut app).contains("‹ deal with small things ›"));
    press(&mut app, KeyCode::BackTab);
    for (key, shown) in [
        (KeyCode::Right, "‹ suggest tasks ›"),
        (KeyCode::Right, "‹ add tasks ›"),
        (KeyCode::Right, "‹ add tasks ›"),
        (KeyCode::Left, "‹ suggest tasks ›"),
    ] {
        press(&mut app, key);
        let screen = seen(&mut app);
        assert!(screen.contains(shown), "{shown}: {screen}");
    }
    // What is typed there is for no field.
    type_keys(&mut app, "x");
    let may = change(Some(FromIssues::Suggest), Some(true));
    let expected = Work::LetLead {
        lead: of_project("app"),
        may,
        then: None,
    };
    assert_eq!(saved(&mut app), Some(expected));
    assert!(seen(&mut app).contains("Saving…"));
}

#[test]
fn only_the_row_that_the_arrows_change_stands_out() {
    let mut app = dialog("app", OFF);
    let stands_out = |app: &mut App| {
        let buffer = render(app, SIZE.0, SIZE.1);
        let screen = text(&buffer);
        ["issues        ‹", "needs you     ‹"].map(|row| {
            let mut lines = screen.lines().zip(0..);
            let line = lines.find(|(line, _)| line.contains(row));
            let (line, y) = line.unwrap_or_else(|| panic!("{row}: {screen}"));
            let x = line.chars().position(|it| it == '‹').unwrap();
            let x = u16::try_from(x).unwrap();
            buffer[(x, y)].modifier.contains(Modifier::BOLD)
        })
    };
    // The name has the keys first, and then the group, whose choices are where the rows are.
    assert_eq!(stands_out(&mut app), [false, false]);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    assert_eq!(stands_out(&mut app), [true, false]);
    press(&mut app, KeyCode::Tab);
    assert_eq!(stands_out(&mut app), [false, true]);
}

#[test]
fn only_what_the_person_changed_is_asked_for_and_the_name_goes_with_it() {
    // Nothing, and what was changed and changed back.
    assert_eq!(saved(&mut dialog("app", BOTH)), None);
    let mut app = dialog("shop", OFF);
    press_all(&mut app, &[KeyCode::Tab, KeyCode::Right, KeyCode::Left]);
    assert!(!app.project_form.as_ref().unwrap().has_text());
    assert_eq!(saved(&mut app), None);

    // Before the daemon has said how it is, the rest can be saved.
    let (mut app, _) = opened("shop");
    type_keys(&mut app, "py");
    press(&mut app, KeyCode::Tab);
    let renamed = Work::RenameGroup("shop".parse().unwrap(), "shoppy".parse().unwrap());
    assert_eq!(saved(&mut app), Some(renamed.clone()));

    let mut app = dialog("shop", BOTH);
    type_keys(&mut app, "py");
    press_all(&mut app, &[KeyCode::BackTab, KeyCode::Left]);
    assert!(app.project_form.as_ref().unwrap().has_text());
    let both = Work::LetLead {
        lead: of_group("shop"),
        may: change(None, Some(false)),
        then: Some(Box::new(renamed)),
    };
    assert_eq!(saved(&mut app), Some(both));

    let mut app = dialog("app", OFF);
    type_keys(&mut app, "2");
    press_all(&mut app, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Right]);
    let named = Work::Arrange(name("app"), Some("app2".parse().unwrap()), None);
    let both = Work::LetLead {
        lead: of_project("app"),
        may: change(Some(FromIssues::Suggest), None),
        then: Some(Box::new(named)),
    };
    assert_eq!(saved(&mut app), Some(both));
}

fn press_all(app: &mut App, keys: &[KeyCode]) {
    for key in keys {
        press(app, *key);
    }
}

#[test]
fn a_click_chooses_and_does_nothing_once_it_is_saved() {
    let mut app = dialog("app", OFF);
    for (part, at, shown) in [
        (Part::Issues, 2, "‹ add tasks ›"),
        (Part::Issues, 1, "‹ suggest tasks ›"),
        (Part::NeedsYou, 1, "‹ deal with small things ›"),
    ] {
        render(&mut app, SIZE.0, SIZE.1);
        let place = app.hits.place(&Does::LeadMay(part, at)).unwrap();
        click(&mut app, (place.x, place.y));
        let screen = seen(&mut app);
        assert!(screen.contains(shown), "{shown}: {screen}");
    }
    // Nothing is chosen with what is right of a value.
    let row = "issues        off   ‹ suggest tasks ›  add tasks";
    let screen = seen(&mut app);
    let mut lines = screen.lines().zip(0..);
    let (line, y) = lines.find(|(line, _)| line.contains(row)).unwrap();
    for value in ["issues        off", row] {
        let (before, _) = line.split_once(value).unwrap();
        let x = before.chars().count() + value.chars().count();
        click(&mut app, (u16::try_from(x).unwrap(), y));
        let screen = seen(&mut app);
        assert!(screen.contains(row), "{value}: {screen}");
    }
    press(&mut app, KeyCode::Enter);
    app.choose_lead_may(Part::Issues, 0);
    let form = app.project_form.as_ref().unwrap();
    let asked = form.may.as_ref().unwrap().change();
    assert_eq!(asked, Some(change(Some(FromIssues::Suggest), Some(true))));
}

#[test]
fn what_the_daemon_cannot_say_is_not_shown_as_off_and_cannot_be_changed() {
    let (mut app, _) = opened("shop");
    tell(&mut app, Err("the disk is broken"));
    let screen = seen(&mut app);
    assert_eq!(screen.matches("not known now").count(), 2, "{screen}");
    assert!(!screen.contains("off"), "{screen}");
    let why = "Nook cannot say what the lead may do: the disk is broken";
    assert!(in_one_line(&screen).contains(why), "{screen}");
    app.choose_lead_may(Part::Issues, 2);
    press_all(&mut app, &[KeyCode::Tab, KeyCode::Right]);
    assert_eq!(saved(&mut app), None);

    // Another answer says no more than none, and one for a dialog that is closed is for nobody.
    let (mut app, _) = opened("shop");
    tell(&mut app, Ok(Response::Pong));
    assert!(seen(&mut app).contains("not known now"));
    let form = app.project_form.as_ref().unwrap().number;
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "e");
    app.lead_may_answered(form, Ok(Got::Response(Response::LeadMay(BOTH))));
    assert!(seen(&mut app).contains("issues        …"));
}

#[test]
fn on_a_small_screen_the_rows_that_can_be_changed_stay() {
    let mut app = dialog("app", OFF);
    let screen = text(&render(&mut app, 80, 13));
    for row in ["name", "group", "issues", "needs you", "save"] {
        assert!(screen.contains(row), "{row}: {screen}");
    }
}

#[test]
fn the_answer_says_what_the_lead_does_now() {
    let suggests = LeadMay {
        issues: FromIssues::Suggest,
        ..OFF
    };
    for (may, says) in [
        (OFF, "It does nothing without being asked now."),
        (suggests, "It suggests tasks from issues now."),
        (
            BOTH,
            "It adds tasks from issues and deals with small things now.",
        ),
    ] {
        assert_eq!(does_now("It", may), says);
    }
    let shop = || Change::RenameGroup("shop".parse().unwrap());
    for (entry, change, is_renamed, says) in [
        (
            "app",
            Change::Rename(name("app")),
            false,
            "The lead of app suggests tasks from issues now.",
        ),
        (
            "app",
            Change::Rename(name("app")),
            true,
            "The project is now called app. Its lead suggests tasks from issues now.",
        ),
        (
            "shop",
            shop(),
            false,
            "The lead of “shop” suggests tasks from issues now.",
        ),
        (
            "shop",
            shop(),
            true,
            "The group is now called “shop”. Its lead suggests tasks from issues now.",
        ),
    ] {
        let mut app = dialog(entry, OFF);
        let form = app.project_form.as_ref().unwrap().number;
        let spaces = app.spaces.iter();
        let projects = spaces.map(|it| (project(it.project.as_str()), it.label.clone()));
        let done = Changed {
            projects: projects.collect(),
            groups: groups(&[("shop", "shop", &["app", "api"])]),
            is_renamed,
            lead_may: Some(suggests),
            ..Changed::default()
        };
        app.answered(answers::project_changed(form, change, Ok(done)));
        let Bottom::Done { text, .. } = &app.bottom else {
            panic!("{:?}", app.bottom);
        };
        assert_eq!(text, says);
        assert!(app.project_form.is_none());
    }
}

/// The part about the lead is saved first, so it can be saved although the rest was refused.
#[test]
fn a_choice_that_is_taken_back_after_an_error_is_saved_again() {
    let mut app = dialog("shop", OFF);
    type_keys(&mut app, "py");
    press_all(&mut app, &[KeyCode::Tab, KeyCode::Right]);
    let Some(Work::LetLead { may, .. }) = saved(&mut app) else {
        panic!("it asks for nothing");
    };
    assert_eq!(may, change(Some(FromIssues::Suggest), None));
    let form = app.project_form.as_ref().unwrap().number;
    let renames = Change::RenameGroup("shop".parse().unwrap());
    app.project_changed(form, &renames, Err("it is taken".to_owned()));
    press(&mut app, KeyCode::Left);
    let Some(Work::LetLead { may, .. }) = saved(&mut app) else {
        panic!("the lead would still suggest tasks");
    };
    assert_eq!(may, change(Some(FromIssues::Off), None));
}
