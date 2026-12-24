//! How tasks belong together: what a card says about those that it waits for and those that
//! wait for it, and the way from the details of one task to those of another and back.

use nook_core::dependency::BlockerStatus;
use nook_core::event::IssueChange;
use nook_core::issue::known::KnownIssueState;
use nook_core::queue::Priority;
use nook_core::subscription::LiveTasks;
use nook_core::task::{Task, TaskId, TaskState};

use crate::app::App;
use crate::details::{Details, Item, LeadsTo};
use crate::reader::Reading;
use crate::text::width;

/// How many columns the reason of a task in the list keeps when something is said after it:
/// `task 12 failed` fits.
const REASON_KEEPS: usize = 14;

/// Where a task is, seen from the selected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// The selected one needs it.
    Before,
    /// It needs the selected one.
    After,
}

impl Side {
    /// The word that marks the task, so that color is not the only difference.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// What a card or a row of the list shows about other tasks.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Relations {
    pub(crate) side: Option<Side>,
    /// How many tasks it holds back.
    waiting: usize,
}

impl Relations {
    /// Those of `task` while `selected` is the selected one.
    pub(crate) fn of(task: &Task, selected: Option<&Task>, live: &LiveTasks) -> Self {
        let side = selected.and_then(|selected| {
            if selected.needs().contains(&task.id) {
                Some(Side::Before)
            } else if task.needs().contains(&selected.id) {
                Some(Side::After)
            } else {
                None
            }
        });
        let is_held = |other: &&Task| other.held_back_by.iter().any(|it| it.task == task.id);
        Self {
            side,
            waiting: live.tasks().filter(is_held).count(),
        }
    }

    /// What is different on GitHub since `task` started, its priority if it is to start and
    /// that is not the usual one, and how many tasks wait for it: in full, and in fewer
    /// words.
    pub(crate) fn notes(self, task: &Task) -> Option<[String; 2]> {
        let priority = task.effective_priority();
        let has_word = task.state.is_pending() && priority != Priority::Normal;
        let priority = has_word.then(|| {
            let taken_over = task.turn.as_ref().and_then(|turn| turn.taken_over);
            let from = taken_over.map(|over| format!(" for task {}", over.from));
            let word = priority.to_string();
            [word.clone() + &from.unwrap_or_default(), word]
        });
        let waiting = match self.waiting {
            0 => None,
            1 => Some("1 waits".to_owned()),
            count => Some(format!("{count} wait")),
        };
        let waiting = waiting.map(|short| [format!("{short} for this"), short]);
        let all = [changed_issue(task), priority, waiting]
            .into_iter()
            .flatten();
        all.reduce(|[full, short], [more, less]| {
            [format!("{full} · {more}"), format!("{short} · {less}")]
        })
    }
}

/// How the issue of `task` is not anymore as it was when the task started, in full and in
/// fewer words. The details have it in sentences.
fn changed_issue(task: &Task) -> Option<[String; 2]> {
    if task.state.is_closed() {
        return None;
    }
    let IssueChange {
        state,
        lost_label,
        has_new_text,
        new_blockers,
        lost_blockers,
        ..
    } = &task.issue_change;
    let state = match state {
        KnownIssueState::Open => None,
        KnownIssueState::Closed => Some("closed"),
        KnownIssueState::NotPlanned => Some("not planned"),
        KnownIssueState::Gone => Some("gone"),
    };
    let blockers = !new_blockers.is_empty() || !lost_blockers.is_empty();
    let changes = [
        state,
        has_new_text.then_some("new text"),
        blockers.then_some("other blockers"),
        lost_label.then_some("no label"),
    ];
    let changes: Vec<&str> = changes.into_iter().flatten().collect();
    let first = changes.first()?;
    Some([
        format!("issue: {}", changes.join(", ")),
        format!("issue: {first}"),
    ])
}

/// The reason that `fit` cuts to a width, with the `notes` after it, in at most `room`
/// columns. The notes get shorter first, and go before the reason says too little.
pub(crate) fn with_notes(
    notes: Option<[String; 2]>,
    room: usize,
    fit: impl Fn(usize) -> String,
) -> String {
    let Some([full, short]) = notes else {
        return fit(room);
    };
    let whole = format!("{} · {full}", fit(usize::MAX));
    if width(&whole) <= room {
        return whole;
    }
    let before = room.saturating_sub(width(&short) + 3);
    if before < REASON_KEEPS {
        return fit(room);
    }
    format!("{} · {short}", fit(before))
}

/// Why a task in Waiting has not started, in the few words that a card has room for: first
/// what does not go on by itself, such as `task 3 failed · after task 12, #5`.
pub(crate) fn why_it_waits(task: &Task) -> String {
    let holders = &task.held_back_by;
    let behind = { task.stuck_behind().iter() }.filter(|holder| !holders.contains(holder));
    let mut parts = Vec::new();
    let mut after = Vec::new();
    for holder in holders.iter().chain(behind) {
        let name = format!("task {}", holder.task);
        let stopped = match holder.state {
            TaskState::NeedsReview => "needs review",
            TaskState::Failed => "failed",
            TaskState::Error => "had an error",
            TaskState::Dropped => "was dropped",
            TaskState::Cleaned => "was cleaned",
            _ => {
                after.push(name);
                continue;
            }
        };
        parts.push(format!("{name} {stopped}"));
    }
    for blocker in &task.blocked_by {
        let issue = &blocker.issue;
        match blocker.status {
            BlockerStatus::Open => after.push(issue.to_string()),
            BlockerStatus::NotPlanned => parts.push(format!("{issue} is not planned")),
            BlockerStatus::Unreadable { .. } => parts.push(format!("{issue} cannot be read")),
            BlockerStatus::Task { .. } | BlockerStatus::Completed { .. } => {}
        }
    }
    if !after.is_empty() {
        parts.push(format!("after {}", after.join(", ")));
    }
    if parts.is_empty() {
        return task.reason.clone();
    }
    parts.join(" · ")
}

impl App {
    /// Opens the task or the issue that the chosen item of the details is about. Returns
    /// whether it is about one.
    pub(crate) fn follow_item(&mut self) -> bool {
        let item = self.details.as_ref().and_then(Details::current);
        match item.and_then(Item::leads_to) {
            Some(LeadsTo::Task(id)) => self.open_related(id),
            Some(LeadsTo::Issue(number)) => self.show_number(number),
            None => return false,
        }
        true
    }

    /// Opens the details of `task` over the ones that are open.
    fn open_related(&mut self, task: TaskId) {
        let number = self.next_number();
        let before = self.details.take();
        let next = Details::new(Reading::new(task, number));
        self.details = Some(next.after(before));
    }

    /// Goes back to the details from which the open ones were opened, or closes them.
    pub(crate) fn leave_details(&mut self) {
        let number = self.next_number();
        let open = self.details.take();
        self.details = open.and_then(|open| open.go_back(number));
        // That task can be gone by now.
        self.sync();
    }
}

#[cfg(test)]
mod tests {
    use nook_core::dependency::{BlockerStatus, Holder};
    use nook_core::protocol::{Response, Snapshot};
    use nook_core::queue::{Priority, TakenOver};
    use nook_core::status::StartedAt;
    use nook_core::task::{Task, TaskId, TaskState};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    use super::{Relations, Side, why_it_waits, with_notes};
    use crate::app::{App, Group, Update};
    use crate::details::Pane;
    use crate::fixtures::{self, *};
    use crate::text::fit;
    use crate::theme::Scheme;
    use crate::ui::Does;

    const SIZE: (u16, u16) = (120, 34);

    fn id(id: u64) -> TaskId {
        TaskId::new(id).unwrap()
    }

    fn screen(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    /// Reads the results of the open details, as the reader does.
    fn read(app: &mut App) {
        let task = app.details.as_ref().unwrap().task;
        let results = results_of(app, task);
        give_results(app, results);
    }

    fn press(app: &mut App, code: KeyCode) {
        app.event(Event::Key(code.into()));
    }

    fn click_at(app: &mut App, (column, row): (u16, u16)) {
        let button = MouseButton::Left;
        for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
            app.event(Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }));
        }
    }

    /// Clicks at the right end of the place that does this.
    fn click(app: &mut App, does: &Does) {
        screen(app);
        let area = app.hits.place(does).unwrap();
        click_at(app, (area.right() - 1, area.y));
    }

    /// The task of the open details.
    fn open_task(app: &App) -> Option<u64> {
        app.details.as_ref().map(|open| open.task.get())
    }

    /// The lists of the open details that are about other tasks and issues.
    fn lists(app: &App) -> Vec<String> {
        let mut rows = Vec::new();
        for section in &app.details.as_ref().unwrap().sections {
            let related = { section.items.iter() }.filter(|item| item.leads_to().is_some());
            let related: Vec<String> = related
                .map(|item| format!("{}, {}", item.text, item.right))
                .collect();
            if !related.is_empty() {
                rows.push(section.title.clone());
                rows.extend(related);
            }
        }
        rows
    }

    fn sides(app: &App, selected: u64) -> Vec<(u64, Side)> {
        let live = &app.spaces.shown().live;
        let selected = live.task(id(selected));
        let side = |task: &Task| Relations::of(task, selected, live).side;
        live.tasks()
            .filter_map(|task| Some((task.id.get(), side(task)?)))
            .collect()
    }

    #[test]
    fn only_the_tasks_directly_before_and_after_the_selected_one_are_marked() {
        let app = related(Scheme::Plain, 3);
        assert_eq!(sides(&app, 3), [(2, Side::Before), (5, Side::After)]);
        let of_two = [(1, Side::Before), (3, Side::After), (4, Side::After)];
        assert_eq!(sides(&app, 2), of_two);
        assert_eq!(sides(&app, 8), []);
        let live = &app.spaces.shown().live;
        let none = Relations::of(live.task(id(2)).unwrap(), None, live);
        assert_eq!(none.side, None);
    }

    #[test]
    fn the_marks_are_words_in_the_board_and_in_the_list_until_the_projects_have_the_keys() {
        for (size, before, after) in [
            (SIZE, "2 ── before ─", "5 ── after ─"),
            (
                (80, 24),
                "2 wait       before",
                "after task 3                    after",
            ),
        ] {
            let mut app = related(Scheme::Plain, 3);
            let shown = text(&render(&mut app, size.0, size.1));
            assert!(shown.contains(before), "{shown}");
            assert!(shown.contains(after), "{shown}");
            press_keys(&mut app, "w");
            let shown = text(&render(&mut app, size.0, size.1));
            assert!(!shown.contains("before"), "{shown}");
        }
    }

    #[test]
    fn a_task_says_how_many_wait_for_it_and_its_priority_until_it_starts() {
        let app = related(Scheme::Plain, 3);
        let live = &app.spaces.shown().live;
        let notes = |task: &Task| Relations::of(task, None, live).notes(task);
        let of = |number| notes(live.task(id(number)).unwrap());
        let both = |full: &str, short: &str| Some([full.to_owned(), short.to_owned()]);

        // Task 2 needed it, and is not held back anymore.
        assert_eq!(of(1), None);
        assert_eq!(of(2), both("2 wait for this", "2 wait"));
        let three = both("urgent · 1 waits for this", "urgent · 1 waits");
        assert_eq!(of(3), three);
        assert_eq!(of(4), both("low", "low"));
        assert_eq!(of(5), None);

        let mut taken_over = live.task(id(5)).unwrap().clone();
        taken_over.turn.as_mut().unwrap().taken_over = Some(TakenOver {
            priority: Priority::Urgent,
            from: id(9),
        });
        assert_eq!(notes(&taken_over), both("urgent for task 9", "urgent"));
        let started = Task {
            priority: Priority::Urgent,
            ..task(9, TaskState::Running, "setup finished", 5)
        };
        assert_eq!(notes(&started), None);
    }

    #[test]
    fn the_notes_get_shorter_and_go_before_the_reason_says_too_little() {
        let reason = "a reason of 24 character";
        let cut = |room| fit(reason, room);
        let notes = || Some(["2 wait for this".to_owned(), "2 wait".to_owned()]);
        let said = |room| with_notes(notes(), room, cut);

        assert_eq!(said(42), format!("{reason} · 2 wait for this"));
        assert_eq!(said(41), format!("{reason} · 2 wait"));
        assert_eq!(said(33), format!("{reason} · 2 wait"));
        assert_eq!(said(32), "a reason of 24 charact… · 2 wait");
        assert_eq!(said(23), "a reason of 2… · 2 wait");
        assert_eq!(said(22), "a reason of 24 charac…");
        assert_eq!(with_notes(None, 23, cut), "a reason of 24 charact…");
    }

    #[test]
    fn a_card_says_first_what_does_not_go_on_by_itself() {
        use TaskState::{Cleaned, Dropped, Error, Failed, NeedsReview, Running};
        let said = |on: &[(u64, TaskState)]| why_it_waits(&waits_for(9, on, None));
        assert_eq!(said(&[(1, Running)]), "after task 1");
        assert_eq!(said(&[(1, Failed)]), "task 1 failed");
        assert_eq!(said(&[(1, NeedsReview)]), "task 1 needs review");
        assert_eq!(said(&[(1, Error)]), "task 1 had an error");
        assert_eq!(said(&[(1, Dropped)]), "task 1 was dropped");
        assert_eq!(said(&[(1, Cleaned)]), "task 1 was cleaned");
        let several = said(&[(1, Running), (3, Failed), (4, Running)]);
        assert_eq!(several, "task 3 failed · after task 1, task 4");

        let why = "no answer".to_owned();
        let of_issues = Task {
            blocked_by: vec![
                blocker(5, BlockerStatus::Open),
                blocker(6, BlockerStatus::Completed { base_commit: None }),
                blocker(7, BlockerStatus::NotPlanned),
                blocker(8, BlockerStatus::Unreadable { why }),
                blocker(9, BlockerStatus::Task { task: id(1) }),
            ],
            ..waits_for(9, &[(1, Running)], None)
        };
        let expected = "#7 is not planned · #8 cannot be read · after task 1, #5";
        assert_eq!(why_it_waits(&of_issues), expected);

        // A task that it is stuck behind is named once, also if it needs it directly.
        let mut stuck = waits_for(9, &[(1, Dropped)], None);
        let dropped = |task| Holder {
            task: id(task),
            state: Dropped,
        };
        stuck.turn.as_mut().unwrap().stuck_behind = vec![dropped(1), dropped(2)];
        let expected = "task 1 was dropped · task 2 was dropped";
        assert_eq!(why_it_waits(&stuck), expected);

        // Nothing is known to hold it back yet.
        assert_eq!(said(&[]), "a task is not done");
    }

    #[test]
    fn in_80_columns_every_task_that_waits_says_why() {
        let shown = text(&render(&mut related(Scheme::Plain, 3), 80, 24));
        for (title, why) in [
            ("Move the settings", "after task 2 · urgent · 1 waits"),
            ("Drop the old settings", "after task 3"),
            ("Write the manual", "after task 2 · low"),
            ("Send the export", "task 6 failed"),
            ("Translate the menu", "after #9"),
        ] {
            let row = shown.lines().find(|row| row.contains(title)).unwrap();
            assert!(row.contains(why), "{why}\n{shown}");
        }
    }

    #[test]
    fn tasks_that_wait_are_in_the_order_in_which_they_start() {
        let app = related(Scheme::Plain, 3);
        let board = app.spaces.shown().board();
        let queued = board.column(Group::Queued).iter();
        // Nobody knows when 7 and 8 start.
        let order: Vec<u64> = queued.map(|id| id.get()).collect();
        assert_eq!(order, [3, 5, 4, 7, 8]);
    }

    #[test]
    fn a_search_finds_what_a_card_says_and_what_is_below_the_board() {
        for (needle, found) in [
            ("task 6 failed", 7),
            ("after #9", 8),
            ("task 6 (failed)", 7),
        ] {
            let mut app = related(Scheme::Plain, 3);
            app.find(needle, true);
            let selected = app.spaces.shown().selected;
            assert_eq!(selected, Some(id(found)), "{needle}");
        }
    }

    #[test]
    fn the_details_list_what_a_task_depends_on_and_what_needs_it() {
        let app = related_details(Scheme::Plain, 3);
        let expected = [
            "Depends on",
            "task 2  Parse the new config, running",
            "Needed by",
            "task 5  Drop the old settings, waiting",
        ];
        assert_eq!(lists(&app), expected);
        // Before the task starts, they are right after what was asked.
        assert_eq!(app.details.unwrap().sections[1].title, "Depends on");

        let app = related_details(Scheme::Plain, 2);
        let expected = [
            "Depends on",
            "task 1  Read the old config, merged",
            "Needed by",
            "task 3  Move the settings, waiting",
            "task 4  Write the manual, waiting",
        ];
        assert_eq!(lists(&app), expected);
        // Later, what the task did comes first.
        let details = app.details.unwrap();
        let titles = details.sections.iter().map(|section| &section.title);
        let titles: Vec<&String> = titles.collect();
        assert_eq!(titles[titles.len() - 2..], ["Depends on", "Needed by"]);

        // A task that nothing belongs to has no list.
        let alone = vec![task(1, TaskState::Error, "a", 1)];
        let mut app = fixtures::app(Scheme::Plain, alone);
        app.open_details();
        app.settle_details();
        read(&mut app);
        assert_eq!(lists(&app), [""; 0]);
    }

    #[test]
    fn the_text_about_another_task_says_why_it_is_where_it_is() {
        for (keys, says) in [
            (
                "G",
                ["Write the manual", "waiting: waits for task 2 (running)"],
            ),
            ("Gkk", ["Read the old config", "merged: merged"]),
        ] {
            let mut app = related_details(Scheme::Plain, 2);
            press_keys(&mut app, keys);
            let shown = screen(&mut app);
            for says in says {
                assert!(shown.contains(&format!("│ {says} ")), "{says}\n{shown}");
            }
        }
        // How long an agent is quiet would not go on there.
        let mut app = related_details(Scheme::Plain, 3);
        press_keys(&mut app, "j");
        let shown = screen(&mut app);
        assert!(shown.contains("│ running  "), "{shown}");
        assert!(shown.contains("▸ ▸ task 2"), "it stands still\n{shown}");
    }

    #[test]
    fn the_details_say_where_the_branch_started_if_that_is_known() {
        let says = |contains: Option<&[u64]>| {
            let mut app = related(Scheme::Plain, 2);
            app.open_details();
            app.settle_details();
            let mut results = results_of(&app, id(2));
            results.details.start = contains.map(|contains| StartedAt {
                commit: "1f3c5a7d9b".to_owned(),
                contains: contains.iter().map(|&task| id(task)).collect(),
            });
            give_results(&mut app, results);
            press_keys(&mut app, "j");
            screen(&mut app)
        };
        let shown = says(Some(&[1, 9]));
        assert!(shown.contains("│ where it started  "), "{shown}");
        assert!(shown.contains(" where it started ─"), "{shown}");
        let item = "│ ▸ 1f3c5a7 with the changes of task 1,";
        assert!(shown.contains(item), "{shown}");
        let whole = "│ Its branch started at 1f3c5a7 with the changes of task 1,";
        assert!(shown.contains(whole), "{shown}");
        assert!(shown.contains("│ 1f3c5a7d9b "), "{shown}");
        let shown = says(Some(&[]));
        assert!(shown.contains("│ ▸ 1f3c5a7 without changes of other tasks"));
        assert!(!says(None).contains("where it started"));
    }

    #[test]
    fn the_lists_follow_the_other_tasks_and_come_with_the_results() {
        let mut app = related(Scheme::Plain, 3);
        app.open_details();
        app.settle_details();
        assert_eq!(lists(&app), [""; 0]);
        read(&mut app);
        assert_eq!(lists(&app).len(), 4);

        let passed = Task {
            prompt: Some("Parse the new config".to_owned()),
            ..task(2, TaskState::Passed, "every gate passed", 5)
        };
        put(&mut app, passed);
        assert_eq!(lists(&app)[1], "task 2  Parse the new config, passed");
        assert_eq!(lists(&app).len(), 4, "none is there twice");
    }

    #[test]
    fn enter_goes_through_a_chain_of_three_tasks_and_esc_all_the_way_back() {
        for back in [KeyCode::Esc, KeyCode::Char('q')] {
            let mut app = related_details(Scheme::Plain, 5);
            // The last one is merged, so it is not on the board.
            for (keys, task) in [("j\n", 3), ("j\n", 2), ("Gkk\n", 1)] {
                press_keys(&mut app, keys);
                assert_eq!(open_task(&app), Some(task));
                assert_eq!(app.wanted().unwrap().task, id(task));
                read(&mut app);
            }

            for (task, chosen) in [(2, 1), (3, 2), (5, 3)] {
                press(&mut app, back);
                assert_eq!(open_task(&app), Some(task));
                // Nobody followed the task meanwhile, so its results are read again.
                let details = app.details.as_ref().unwrap();
                assert!(details.reading.known().is_none());
                read(&mut app);
                // The same item is chosen as before.
                let shown = screen(&mut app);
                let says = format!("enter opens task {chosen}.");
                assert!(shown.contains(&says), "{says}\n{shown}");
            }
            press(&mut app, back);
            assert_eq!(open_task(&app), None);
            assert_eq!(app.spaces.shown().selected, Some(id(5)));
        }
    }

    #[test]
    fn a_click_goes_from_task_to_task_and_the_button_goes_back() {
        let mut app = related_details(Scheme::Plain, 5);
        for task in [3, 2] {
            // What the task depends on is right after what was asked.
            click(&mut app, &Does::Item(1));
            assert_eq!(open_task(&app), Some(task));
            read(&mut app);
        }
        for task in [Some(3), Some(5), None] {
            click(&mut app, &Does::Key(KeyCode::Char('q').into()));
            assert_eq!(open_task(&app), task);
        }

        // The cross closes all of them.
        let mut app = related_details(Scheme::Plain, 5);
        click(&mut app, &Does::Item(1));
        assert_eq!(open_task(&app), Some(3));
        screen(&mut app);
        let (_, cross) = app.hits.window();
        click_at(&mut app, (cross.x, cross.y));
        assert_eq!(open_task(&app), None);
    }

    #[test]
    fn enter_and_a_click_on_anything_else_do_what_they_did() {
        let mut app = related_details(Scheme::Plain, 3);
        let pane = |app: &App| app.details.as_ref().unwrap().pane;
        click(&mut app, &Does::Item(0));
        assert_eq!(open_task(&app), Some(3));
        press(&mut app, KeyCode::Enter);
        assert_eq!((open_task(&app), pane(&app)), (Some(3), Pane::Text));
        press(&mut app, KeyCode::Esc);

        // The text about a task can be read without opening that.
        press_keys(&mut app, "jl");
        assert_eq!((open_task(&app), pane(&app)), (Some(3), Pane::Text));
        press(&mut app, KeyCode::Esc);
        assert_eq!((open_task(&app), pane(&app)), (Some(3), Pane::List));
    }

    #[test]
    fn the_button_and_the_menu_say_where_q_goes() {
        let mut app = related_details(Scheme::Plain, 3);
        let says = |app: &mut App, what: &str| {
            let shown = screen(app);
            assert!(shown.contains(what), "{what}\n{shown}");
        };
        says(&mut app, "q close");
        press_keys(&mut app, " ");
        says(&mut app, "back to the board");
        press(&mut app, KeyCode::Esc);

        press_keys(&mut app, "j\n");
        read(&mut app);
        says(&mut app, "q back");
        press_keys(&mut app, " ");
        says(&mut app, "back to task 3");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        press_keys(&mut app, "l");
        says(&mut app, "q back");
        press_keys(&mut app, " ");
        says(&mut app, "back to the list");

        let mut app = related(Scheme::Plain, 3);
        press_keys(&mut app, "v\n");
        read(&mut app);
        press_keys(&mut app, " ");
        says(&mut app, "back to the closed tasks");
    }

    #[test]
    fn going_back_to_a_task_that_is_gone_closes_the_details() {
        let mut app = related_details(Scheme::Plain, 5);
        press_keys(&mut app, "j\n");
        let mut tasks = related_tasks();
        tasks.retain(|task| task.id != id(5));
        let snapshot = Snapshot { seq: 2, tasks };
        from_daemon(&mut app, Update::Message(Response::Snapshot(snapshot)));
        assert_eq!(open_task(&app), Some(3));
        press(&mut app, KeyCode::Esc);
        assert_eq!(open_task(&app), None);
    }

    #[test]
    fn tab_ends_the_way_back_and_changes_nothing_if_no_task_needs_the_user() {
        let mut app = related_details(Scheme::Plain, 3);
        press_keys(&mut app, "j\n\t");
        assert_eq!(open_task(&app), Some(6));
        press(&mut app, KeyCode::Esc);
        assert_eq!(open_task(&app), None);

        let mut tasks = related_tasks();
        tasks.retain(|task| task.id.get() < 6);
        let mut app = fixtures::app(Scheme::Plain, tasks);
        app.spaces.shown_mut().select(id(3));
        app.open_details();
        app.settle_details();
        read(&mut app);
        press_keys(&mut app, "j\n\t");
        assert_eq!(open_task(&app), Some(2));
        assert_eq!(app.spaces.shown().selected, Some(id(3)));
        press(&mut app, KeyCode::Esc);
        assert_eq!(open_task(&app), Some(3));
    }
}
