use nook_protocol::project::ProjectName;
use nook_protocol::project::group::{GroupKey, ToGroup};

use super::GroupRow;
use crate::app::{App, Bottom};
use crate::asker::Work;
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::project_form::{Change, Changed};
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::{KeyCode, MouseEventKind};

const SIZE: (u16, u16) = (120, 40);

/// The dialog of `website`, which is in no group, with the keys on the row of its group. There
/// are the groups `shop`, `Shoes`, and `検索`.
fn choosing() -> App {
    let mut app = managing(Scheme::Plain);
    tell_groups(
        &mut app,
        &[
            ("shop", "shop", &["app"]),
            ("shoes", "Shoes", &["api"]),
            ("ken", "検索", &["docs"]),
        ],
    );
    app.show(&name("website"));
    type_keys(&mut app, "\u{10}e");
    press(&mut app, KeyCode::Tab);
    app
}

fn row(app: &App) -> &GroupRow {
    let form = app.project_form.as_ref().expect("the dialog is open");
    form.group.as_ref().expect("it has a group")
}

/// The rows of the list. The chosen one has `>` and the current one `✓`.
fn listed(app: &App) -> Vec<String> {
    let row = row(app);
    let rows = row.rows();
    let at = row.at(&rows);
    let all = rows.iter().enumerate().map(|(index, choice)| {
        let chosen = if index == at { ">" } else { "" };
        let check = if row.is_current(choice) { "✓" } else { "" };
        format!("{chosen}{check}{}", row.label(choice))
    });
    all.collect()
}

/// What enter asks for: another name, and another group.
#[track_caller]
fn saved(app: &mut App) -> (ProjectName, Option<String>, Option<ToGroup>) {
    app.asks.clear();
    press(app, KeyCode::Enter);
    match app.asks.pop().map(answers::asked) {
        Some((_, Asked::Project(Work::Arrange(project, name, group)))) => {
            (project, name.map(|name| name.to_string()), group)
        }
        other => panic!("{other:?}"),
    }
}

fn existing(id: &str) -> ToGroup {
    ToGroup::Existing(GroupKey::Id(id.parse().unwrap()))
}

#[test]
fn the_list_has_every_group_and_none_with_a_check_on_the_current_one() {
    let mut app = choosing();
    assert_eq!(listed(&app), ["shop", "Shoes", "検索", ">✓no group"]);

    tell_groups(&mut app, &[("shop", "shop", &["website"])]);
    assert_eq!(listed(&app), [">✓shop", "no group"]);
}

#[test]
fn typing_filters_the_list_and_offers_a_new_group_unless_one_looks_like_it() {
    for (typed, rows) in [
        ("sh", &[">shop", "Shoes", "new group “sh”", "✓no group"][..]),
        ("SHOP", &[">shop", "✓no group"]),
        (" shop ", &[">shop", "✓no group"]),
        ("ｓｈｏｐ", &[">shop", "✓no group"]),
        ("検", &[">検索", "new group “検”", "✓no group"]),
        ("tools", &[">new group “tools”", "✓no group"]),
        ("  ", &["shop", "Shoes", "検索", ">✓no group"]),
    ] {
        let mut app = choosing();
        type_keys(&mut app, typed);
        assert_eq!(listed(&app), rows, "{typed:?}");
    }
}

#[test]
fn a_name_that_no_group_can_have_is_not_offered() {
    let mut app = choosing();
    type_keys(&mut app, "no group");
    assert_eq!(listed(&app), [">✓no group"]);
}

#[test]
fn a_group_that_was_typed_exactly_is_chosen_also_if_another_one_is_before_it() {
    let mut app = choosing();
    tell_groups(
        &mut app,
        &[("long", "shopping", &["app"]), ("shop", "shop", &["api"])],
    );
    type_keys(&mut app, "shop");
    assert_eq!(listed(&app), ["shopping", ">shop", "✓no group"]);
    assert_eq!(saved(&mut app).2, Some(existing("shop")));
}

#[test]
fn the_choice_stops_at_the_ends_and_typing_begins_again() {
    let mut app = choosing();
    press(&mut app, KeyCode::Down);
    assert_eq!(listed(&app), ["shop", "Shoes", "検索", ">✓no group"]);
    press(&mut app, KeyCode::Up);
    assert_eq!(listed(&app), ["shop", "Shoes", ">検索", "✓no group"]);
    for _ in 0..5 {
        press(&mut app, KeyCode::Up);
    }
    assert_eq!(listed(&app), [">shop", "Shoes", "検索", "✓no group"]);

    // Not the choice of before, which is still in the list.
    press(&mut app, KeyCode::Down);
    type_keys(&mut app, "s");
    assert_eq!(
        listed(&app),
        [">shop", "Shoes", "new group “s”", "✓no group"]
    );
}

#[test]
fn enter_saves_the_name_and_the_group_together() {
    let mut app = choosing();
    type_keys(&mut app, "tools");
    press(&mut app, KeyCode::BackTab);
    type_keys(&mut app, " 2");

    let (project, named, group) = saved(&mut app);

    assert_eq!(project, name("website"));
    assert_eq!(named.as_deref(), Some("website 2"));
    assert_eq!(group, Some(ToGroup::New("tools".parse().unwrap())));
    assert!(screen(&mut app, SIZE).contains("Saving…"));
}

#[test]
fn enter_saves_only_what_changed_and_closes_if_nothing_did() {
    let mut app = choosing();
    type_keys(&mut app, "sho");
    let (_, named, group) = saved(&mut app);
    assert_eq!((named, group), (None, Some(existing("shop"))));

    let mut app = choosing();
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert!(app.project_form.is_none());
    assert!(app.asks.is_empty());

    let mut app = choosing();
    tell_groups(&mut app, &[("shop", "shop", &["website"])]);
    press(&mut app, KeyCode::Down);
    assert_eq!(saved(&mut app).2, Some(ToGroup::None));
}

#[test]
fn a_name_that_cannot_be_is_refused_and_the_group_stays_chosen() {
    let mut app = choosing();
    type_keys(&mut app, "shop");
    press(&mut app, KeyCode::Tab);
    for _ in 0.."website".len() {
        press(&mut app, KeyCode::Backspace);
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);

    let form = app.project_form.as_ref().unwrap();
    assert!(form.error.is_some());
    assert!(app.asks.is_empty());
    assert_eq!(row(&app).change(), Some(existing("shop")));
}

#[test]
fn a_choice_holds_while_another_client_changes_the_groups() {
    let mut app = choosing();
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Up);
    assert_eq!(listed(&app), ["shop", ">Shoes", "検索", "✓no group"]);

    tell_groups(
        &mut app,
        &[("shoes", "Boots", &["api"]), ("a", "a", &["app"])],
    );
    assert!(
        listed(&app).contains(&">Boots".to_owned()),
        "{:?}",
        listed(&app)
    );

    // It is gone, so nothing is chosen.
    tell_groups(&mut app, &[("a", "a", &["app"])]);
    assert_eq!(listed(&app), ["a", ">✓no group"]);
}

#[test]
fn a_group_that_another_client_made_meanwhile_is_taken_in_place_of_a_new_one() {
    let mut app = choosing();
    type_keys(&mut app, "tools");
    tell_groups(&mut app, &[("tools", "Tools", &["app"])]);
    assert_eq!(listed(&app), [">Tools", "✓no group"]);
    assert_eq!(saved(&mut app).2, Some(existing("tools")));
}

#[test]
fn closing_the_dialog_would_lose_another_group() {
    let mut app = choosing();
    assert!(!app.project_form.as_ref().unwrap().has_text());
    press(&mut app, KeyCode::Up);
    assert!(app.project_form.as_ref().unwrap().has_text());

    screen(&mut app, SIZE);
    click(&mut app, (0, 5));
    assert!(app.project_form.is_some());
}

#[test]
fn a_click_chooses_a_group_and_does_not_save_it() {
    let mut app = choosing();
    app.asks.clear();
    screen(&mut app, SIZE);
    let at = app.hits.place(&Does::Pick(1)).unwrap();
    click(&mut app, (at.x + 3, at.y));

    assert_eq!(listed(&app), ["shop", ">Shoes", "検索", "✓no group"]);
    assert!(app.asks.is_empty());
}

#[test]
fn a_click_gives_the_keys_to_the_name_or_to_the_group() {
    let mut app = choosing();
    for has_keys in [false, true] {
        screen(&mut app, SIZE);
        let at = app.hits.place(&Does::GroupRow(has_keys)).unwrap();
        click(&mut app, (at.x, at.y));
        assert_eq!(row(&app).has_keys, has_keys);
        // Without the keys, the list is not open.
        screen(&mut app, SIZE);
        assert_eq!(app.hits.place(&Does::Pick(0)).is_some(), has_keys);
    }
}

#[test]
fn nothing_changes_while_it_is_saved() {
    let mut app = choosing();
    type_keys(&mut app, "sh");
    saved(&mut app);
    let before = listed(&app);

    app.pick_project(1);
    app.choose_group_row(false);
    app.event(ratatui::crossterm::event::Event::Paste("oes".to_owned()));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Tab);

    assert_eq!(listed(&app), before);
    assert!(row(&app).has_keys);
    assert_eq!(row(&app).find.text(), "sh");
}

#[test]
fn pasted_text_and_the_wheel_are_for_the_row_with_the_keys() {
    let mut app = choosing();
    app.event(ratatui::crossterm::event::Event::Paste("sho".to_owned()));
    assert_eq!(
        listed(&app),
        [">shop", "Shoes", "new group “sho”", "✓no group"]
    );
    screen(&mut app, SIZE);
    mouse(&mut app, MouseEventKind::ScrollDown, (60, 20));
    assert_eq!(
        listed(&app),
        ["shop", ">Shoes", "new group “sho”", "✓no group"]
    );

    // The list is closed, so the arrows and the wheel choose nothing.
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Down);
    assert_eq!(row(&app).change(), Some(existing("shoes")));
}

#[test]
fn with_many_groups_the_chosen_one_is_in_view_and_the_edge_says_how_many_are_not() {
    let names: Vec<String> = (1..=12).map(|number| format!("group-{number}")).collect();
    let projects: Vec<String> = (1..=13).map(|number| format!("p{number}")).collect();
    let listed: Vec<_> = projects
        .iter()
        .map(|name| (name.as_str(), name.as_str(), Vec::new()))
        .collect();
    let mut app = projects_app(Scheme::Plain, &listed);
    let members: Vec<[&str; 1]> = projects.iter().map(|name| [name.as_str()]).collect();
    let groups: Vec<_> = names
        .iter()
        .zip(&members)
        .map(|(name, members)| (name.as_str(), name.as_str(), &members[..]))
        .collect();
    tell_groups(&mut app, &groups);
    app.show(&name("p13"));
    type_keys(&mut app, "\u{10}e");
    press(&mut app, KeyCode::Tab);

    for size in [SIZE, (80, 24)] {
        let last = screen(&mut app, size);
        assert!(last.contains("✓ no group"), "{last}");
        assert!(last.contains("group-12"), "{last}");
        assert!(!last.contains("group-1 "), "{last}");
        assert!(last.contains("↑ 5"), "{last}");
        // The text and the keys below the list are still there.
        assert!(last.contains("projects together."), "{last}");
        assert!(last.contains("enter save"), "{last}");
    }

    for _ in 0..12 {
        press(&mut app, KeyCode::Up);
    }
    let first = screen(&mut app, SIZE);
    assert!(first.contains("group-1 "), "{first}");
    assert!(!first.contains("✓ no group"), "{first}");
}

#[test]
fn a_name_of_a_group_cannot_control_the_terminal() {
    let mut app = choosing();
    tell_groups(&mut app, &[("shop", "a\u{202e}b", &["app"])]);
    let screen = screen(&mut app, SIZE);
    assert!(!screen.contains('\u{202e}'), "{screen}");
}

/// Answers for the open dialog, or for one that was closed.
fn answer(app: &mut App, change: Change, done: Result<Changed, &str>) {
    let form = app.project_form.as_ref().map_or(0, |form| form.number);
    let done = done.map_err(str::to_owned);
    app.answered(answers::project_changed(form, change, done));
}

#[test]
fn the_answer_has_the_name_also_if_the_dialog_was_closed_and_the_group_is_gone_before_it() {
    let mut app = choosing();
    press(&mut app, KeyCode::Esc);
    app.show_entry(&group("shoes"));
    type_keys(&mut app, "D");
    press(&mut app, KeyCode::Enter);
    let form = app.project_form.as_ref().unwrap().number;
    press(&mut app, KeyCode::Esc);
    let left: &[(&str, &str, &[&str])] = &[("shop", "shop", &["app"])];
    tell_groups(&mut app, left);
    let change = Change::RemoveGroup("shoes".parse().unwrap());
    let done = now(&app, left);
    app.answered(answers::project_changed(form, change, Ok(done)));
    let says = "Removed the group “Shoes”. Its projects stay in nook.";
    assert_eq!(said(&app), says);
    assert!(app.asked_about.is_empty());
}

/// What the registry has after a change:the projects of the app and these groups.
fn now(app: &App, groups_now: &[(&str, &str, &[&str])]) -> Changed {
    let spaces = app.spaces.iter();
    let projects = spaces.map(|space| (project(space.project.as_str()), space.label.clone()));
    Changed {
        projects: projects.collect(),
        groups: groups(groups_now),
        ..Changed::default()
    }
}

#[test]
fn the_answer_says_in_which_group_the_project_is() {
    for (is_in_shop, is_renamed, is_regrouped, says) in [
        (true, false, true, "website is in the group “shop” now."),
        (false, false, true, "website is in no group now."),
        (
            true,
            true,
            true,
            "The project is now called website. It is in the group “shop” now.",
        ),
        (false, true, false, "The project is now called website."),
    ] {
        let mut app = choosing();
        let mut done = now(&app, &[("shop", "shop", &["app", "website"])]);
        if !is_in_shop {
            done.groups.clear();
        }
        (done.is_renamed, done.is_regrouped) = (is_renamed, is_regrouped);
        answer(&mut app, Change::Rename(name("website")), Ok(done));
        assert_eq!(said(&app), says);
        assert!(app.project_form.is_none());
        assert_eq!(app.spaces.groups().len(), usize::from(is_in_shop));
    }
}

#[test]
fn the_answer_says_that_a_group_without_a_project_is_gone() {
    let gone = " The group “shop” had no other project and is gone.";
    let removed_group = Some("shop".parse().unwrap());

    let mut app = choosing();
    let done = Changed {
        is_regrouped: true,
        removed_group: removed_group.clone(),
        ..now(&app, &[])
    };
    answer(&mut app, Change::Rename(name("app")), Ok(done));
    assert!(said(&app).ends_with(gone), "{}", said(&app));

    let mut app = choosing();
    let done = Changed {
        removed_group,
        ..now(&app, &[])
    };
    answer(&mut app, Change::Remove(name("app")), Ok(done));
    assert!(said(&app).ends_with(gone), "{}", said(&app));
}

/// The dialog that `key` opens about the group `shop` with `app` and `api`.
fn about_shop(key: &str) -> App {
    let mut app = grouped(Scheme::Plain);
    app.show_entry(&group("shop"));
    type_keys(&mut app, "\u{10}");
    type_keys(&mut app, key);
    app
}

#[test]
fn e_on_a_group_renames_it_and_the_same_name_asks_for_nothing() {
    let id = || "shop".parse().unwrap();
    let mut app = about_shop("e");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert!(app.project_form.is_none());
    assert!(app.asks.is_empty());

    let mut app = about_shop("e");
    type_keys(&mut app, "py\n");
    let asked = app.asks.pop().map(answers::asked).unwrap().1;
    let work = Work::RenameGroup(id(), "shoppy".parse().unwrap());
    assert_eq!(asked, Asked::Project(work));

    let done = now(&app, &[("shop", "shoppy", &["app", "api"])]);
    answer(&mut app, Change::RenameGroup(id()), Ok(done));
    assert_eq!(said(&app), "The group is now called “shoppy”.");

    let done = now(&app, &[]);
    answer(&mut app, Change::RenameGroup(id()), Ok(done));
    assert_eq!(said(&app), "The group was renamed, and is gone meanwhile.");
}

#[test]
fn a_blank_name_of_a_group_is_refused_in_the_dialog() {
    let mut app = about_shop("e");
    app.asks.clear();
    for _ in 0..4 {
        press(&mut app, KeyCode::Backspace);
    }
    press(&mut app, KeyCode::Enter);
    let error = app.project_form.as_ref().unwrap().error.clone().unwrap();
    assert!(error.contains("it is blank"), "{error}");
    assert!(app.asks.is_empty());
}

#[test]
fn d_on_a_group_removes_only_the_group_and_says_what_stays() {
    let mut app = about_shop("D");
    let shown = screen(&mut app, SIZE);
    for part in ["Remove the group shop", "app, api", "Nothing is deleted"] {
        assert!(shown.contains(part), "no {part:?} in\n{shown}");
    }
    press(&mut app, KeyCode::Enter);
    let asked = app.asks.pop().map(answers::asked).unwrap().1;
    let id = || "shop".parse().unwrap();
    assert_eq!(asked, Asked::Project(Work::RemoveGroup(id())));

    // The daemon tells the list before it answers. Only the answer says what was done.
    tell_groups(&mut app, &[]);
    assert_eq!(app.later, None);
    let done = now(&app, &[]);
    answer(&mut app, Change::RemoveGroup(id()), Ok(done));
    assert_eq!(
        said(&app),
        "Removed the group “shop”. Its projects stay in nook."
    );
    assert_eq!(app.spaces.iter().count(), 4);
}

#[test]
fn a_change_of_a_group_that_fails_after_its_dialog_was_closed_is_told() {
    let id = || "shop".parse().unwrap();
    for (change, start) in [
        (Change::RenameGroup(id()), "The group was not renamed: "),
        (Change::RemoveGroup(id()), "The group was not removed: "),
        (Change::Rename(name("app")), "app was not changed: "),
    ] {
        let mut app = grouped(Scheme::Plain);
        answer(&mut app, change, Err("the disk is full"));
        assert_eq!(
            app.bottom,
            Bottom::Wrong(format!("{start}the disk is full"))
        );
    }
}

#[test]
fn a_dialog_about_a_group_that_is_gone_does_not_open() {
    let mut app = grouped(Scheme::Plain);
    app.open_project_form(Change::RenameGroup("other".parse().unwrap()));
    assert!(app.project_form.is_none());
}

#[test]
fn a_long_name_in_the_list_of_groups_ends_one_column_before_the_border() {
    let long = "a".repeat(90);
    let mut app = managing(Scheme::Plain);
    tell_groups(&mut app, &[("long", &long, &["app"])]);
    app.show(&name("website"));
    type_keys(&mut app, "\u{10}e");
    press(&mut app, KeyCode::Tab);
    let screen = screen(&mut app, SIZE);
    assert!(screen.contains("a… │"), "{screen}");
}

#[test]
fn a_group_that_nobody_asked_to_remove_here_is_named_as_the_list_has_it() {
    let id = || "shop".parse().unwrap();
    for (name, called) in [("shop", "Shoes"), ("other", "shop")] {
        let mut app = managing(Scheme::Plain);
        tell_groups(&mut app, &[(name, "Shoes", &["app"])]);
        let done = now(&app, &[]);
        answer(&mut app, Change::RemoveGroup(id()), Ok(done));
        let expected = format!("Removed the group “{called}”. Its projects stay in nook.");
        assert_eq!(said(&app), expected);
    }
}
