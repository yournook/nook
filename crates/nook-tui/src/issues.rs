//! Starting a task from an issue on GitHub, and looking at what was asked.
//!
//! Anyone can write an issue, so its text is cleaned when it arrives, like pasted text.
//! What the user reads is then what is recorded and what the agent gets.

use std::collections::BTreeMap;

use nook_core::issue::{Issue, OpenIssue, OpenIssues};
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskId;

use crate::app::{App, Bottom};
use crate::asker::Ask;
use crate::details::Details;
use crate::field::Field;
use crate::form::Form;
use crate::text::{fold, plain};

/// What every page that Nook opens begins with.
const GITHUB: &str = "https://github.com/";

/// Where the text of a new task comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Way {
    /// The user writes it.
    Write,
    /// The user chooses an issue.
    Pick,
    /// From this issue, and the user can change it.
    Issue(Issue),
}

/// How far the list of the open issues is.
#[derive(Debug)]
pub(crate) enum Listing {
    Reading,
    Failed(String),
    Listed {
        /// Each issue with what is searched, in the form that [`fold`] gives.
        issues: Vec<(OpenIssue, String)>,
        has_more: bool,
    },
}

/// The open issues to choose from, and the texts that are not on the screen.
#[derive(Debug)]
pub(crate) struct Picker {
    pub(crate) find: Field,
    /// `None` until the user has looked at the issues.
    pub(crate) listing: Option<Listing>,
    /// The place of the chosen issue among those that match.
    pub(crate) at: usize,
    /// The first one that is shown.
    pub(crate) first: usize,
    /// What the user wrote without an issue.
    written: Field,
    /// What the user made of the texts of issues, by their numbers.
    drafts: BTreeMap<u64, Field>,
}

impl Picker {
    pub(crate) fn new() -> Self {
        Self {
            find: Field::line(),
            listing: None,
            at: 0,
            first: 0,
            written: Field::lines(),
            drafts: BTreeMap::new(),
        }
    }

    /// The issues that have what the user looks for, the newest first.
    pub(crate) fn matches(&self) -> Vec<&OpenIssue> {
        let Some(Listing::Listed { issues, .. }) = &self.listing else {
            return Vec::new();
        };
        let wanted = fold(self.find.text().trim());
        let found = issues.iter().filter(|(_, text)| text.contains(&wanted));
        found.map(|(open, _)| open).collect()
    }

    /// The chosen issue.
    pub(crate) fn chosen(&self) -> Option<&Issue> {
        let found = self.matches();
        let at = self.at.min(found.len().checked_sub(1)?);
        Some(&found[at].issue)
    }

    /// Moves the choice by `steps`. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let last = self.matches().len().saturating_sub(1);
        self.at = self.at.min(last).saturating_add_signed(steps).min(last);
    }

    /// Takes in what GitHub says.
    pub(crate) fn take(&mut self, issues: Result<OpenIssues, String>) {
        self.listing = Some(match issues {
            Err(error) => Listing::Failed(error),
            Ok(OpenIssues { issues, has_more }) => Listing::Listed {
                issues: issues.into_iter().map(cleaned).collect(),
                has_more,
            },
        });
    }

    /// Whether there is a text that is not on the screen.
    pub(crate) fn has_text(&self) -> bool {
        !self.written.text().is_empty() || !self.drafts.is_empty()
    }
}

/// `open` without what could control a terminal, and what is searched of it.
fn cleaned(open: OpenIssue) -> (OpenIssue, String) {
    let line = |text: &str| plain(text).replace(['\n', '\t'], " ");
    let open = OpenIssue {
        issue: Issue {
            title: line(&open.issue.title),
            body: plain(&open.issue.body),
            ..open.issue
        },
        labels: open.labels.iter().map(|label| line(label)).collect(),
    };
    let Issue { number, title, .. } = &open.issue;
    let text = fold(&format!("#{number} {title} {}", open.labels.join(" ")));
    (open, text)
}

impl Form {
    /// Puts the text aside and shows the issues.
    fn show_issues(&mut self) {
        let text = std::mem::replace(&mut self.text, Field::lines());
        match std::mem::replace(&mut self.way, Way::Pick) {
            Way::Write => self.picker.written = text,
            Way::Issue(issue) if text.text() != self.first => {
                self.picker.drafts.insert(issue.number, text);
            }
            Way::Issue(_) | Way::Pick => {}
        }
        self.first.clear();
        self.row = self.rows().first().copied();
    }

    /// Goes back to what the user wrote without an issue.
    fn show_written(&mut self) {
        if self.way == Way::Write {
            return;
        }
        self.show_issues();
        self.text = std::mem::replace(&mut self.picker.written, Field::lines());
        self.way = Way::Write;
        self.row = self.rows().first().copied();
    }

    /// Shows the text of `issue`, or what the user made of it before.
    fn show_issue(&mut self, issue: Issue) {
        let mut text = Field::lines();
        text.insert(&issue.text());
        text.text().clone_into(&mut self.first);
        self.text = self.picker.drafts.remove(&issue.number).unwrap_or(text);
        self.way = Way::Issue(issue);
        self.row = self.rows().first().copied();
    }
}

impl App {
    /// Shows the other tab of the dialog for a new task. From the text of an issue, it
    /// goes back to the issues.
    pub(crate) fn switch_tab(&mut self, form: &mut Form) {
        self.show_tab(form, form.way != Way::Pick);
    }

    /// Shows the open issues, or else what the user wrote.
    pub(crate) fn show_tab(&mut self, form: &mut Form, issues: bool) {
        form.error = None;
        if !issues {
            form.show_written();
            return;
        }
        form.show_issues();
        if !matches!(form.picker.listing, Some(Listing::Listed { .. })) {
            self.ask_for_issues(form);
        }
    }

    fn ask_for_issues(&mut self, form: &mut Form) {
        if matches!(form.picker.listing, Some(Listing::Reading)) {
            return;
        }
        form.picker.listing = Some(match self.ensure_same_version() {
            Ok(()) => {
                let project = self.spaces.shown().project.clone();
                self.asks.push(Ask::Issues {
                    form: form.number,
                    project,
                });
                Listing::Reading
            }
            Err(error) => Listing::Failed(error),
        });
    }

    /// The last task that was started from `issue` and is not closed.
    pub(crate) fn task_of(&self, issue: &Issue) -> Option<TaskId> {
        let from_it = |overview: &&TaskOverview| {
            let its = overview.issue.as_ref();
            its.is_some_and(|its| its.url == issue.url) && !overview.task.state.is_closed()
        };
        let tasks = self.spaces.shown().live.tasks().filter(from_it);
        tasks.map(|overview| overview.task.id).max()
    }

    /// Goes on with the chosen issue: to its text, or to the task that it has already.
    /// Returns whether the dialog is done.
    pub(crate) fn pick(&mut self, form: &mut Form) -> bool {
        form.error = None;
        if matches!(form.picker.listing, Some(Listing::Failed(_))) {
            // What was missing may be there now.
            self.ask_for_issues(form);
            return false;
        }
        let Some(issue) = form.picker.chosen().cloned() else {
            return false;
        };
        let Some(task) = self.task_of(&issue) else {
            form.show_issue(issue);
            return false;
        };
        if form.has_text() {
            form.error = Some(format!(
                "It has task {task}. Opening that would lose what you wrote here."
            ));
            return false;
        }
        self.close_talk();
        self.details = None;
        // The task is on the board, not in the list of the closed ones.
        self.closed = None;
        self.spaces.shown_mut().select(task);
        self.open_details();
        true
    }

    /// Shows what was asked in the details of the current task.
    pub(crate) fn show_asked(&mut self) {
        if self.current().is_none() {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
            return;
        }
        self.leave_talk();
        if self.details.is_none() {
            self.open_details();
        }
        if let Some(details) = &mut self.details {
            details.choose_asked();
        }
    }

    /// The page on GitHub that the current task has, with its name: the issue while that
    /// is what is looked at or if there is no pull request, and else the pull request.
    pub(crate) fn page(&self) -> Option<(String, &str)> {
        let overview = self.spaces.shown().live.task(self.current()?)?;
        let details = self.details.as_ref().filter(|_| self.talk.is_none());
        let looks_at_it = details.is_some_and(Details::shows_asked);
        let (name, url) = match (&overview.issue, &overview.pull_request) {
            (Some(issue), open) if looks_at_it || open.is_none() => {
                (format!("issue #{}", issue.number), &issue.url)
            }
            (_, Some(open)) => (format!("PR #{}", open.number), &open.url),
            (_, None) => return None,
        };
        // Nothing but a page is ever passed to the program that opens it.
        url.starts_with(GITHUB).then_some((name, url))
    }

    /// Opens the page of the current task in the browser, or says why there is none.
    pub(crate) fn open_page(&mut self) {
        let Some((name, url)) = self.page() else {
            self.bottom = Bottom::Wrong(match self.current() {
                Some(id) => format!("Task {id} has no issue and no pull request on GitHub."),
                None => "There is no task here.".to_owned(),
            });
            return;
        };
        let url = url.to_owned();
        self.bottom = Bottom::Message(format!("Opening {name} in the browser."));
        self.asks.push(Ask::Open { url });
    }
}

#[cfg(test)]
mod tests {
    use nook_core::issue::{Issue, OpenIssue, OpenIssues};
    use nook_core::protocol::Request;
    use nook_core::subscription::TaskOverview;
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;

    use crate::app::{App, Bottom};
    use crate::asker::{Answer, Ask};
    use crate::fixtures::{
        app, issue, issues, named, open, pull_request, render, results, talk_to, task, text,
    };
    use crate::form::Row;
    use crate::issues::Way;
    use crate::parts::control;
    use crate::theme::Scheme;

    const SIZE: (u16, u16) = (120, 34);

    fn press(app: &mut App, code: KeyCode) {
        app.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    /// Presses the key for the other tab.
    fn switch(app: &mut App) {
        app.event(Event::Key(control('t')));
    }

    fn type_keys(app: &mut App, keys: &str) {
        for key in keys.chars() {
            press(app, KeyCode::Char(key));
        }
    }

    fn click(app: &mut App, area: Rect) {
        app.event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x + 2,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn screen(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    #[track_caller]
    fn shows(app: &mut App, what: &str) {
        let screen = screen(app);
        assert!(screen.contains(what), "no {what:?} on:\n{screen}");
    }

    /// What is in the field of the dialog.
    fn written(app: &App) -> &str {
        app.form.as_ref().unwrap().text.text()
    }

    fn from_issue(id: u64, state: TaskState, number: u64) -> TaskOverview {
        TaskOverview {
            issue: Some(issue(number)),
            ..task(id, state, "why", 1)
        }
    }

    /// The dialog for a new task with the issues that `answer` gives, over a board
    /// where issue 52 has a task and the tasks of the issues 55 and 49 are closed.
    fn picking(answer: Result<OpenIssues, &str>) -> App {
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Failed, "why", 1),
                from_issue(2, TaskState::NeedsReview, 52),
                from_issue(3, TaskState::Cleaned, 55),
                from_issue(4, TaskState::Dropped, 49),
            ],
        );
        screen(&mut app);
        type_keys(&mut app, "n");
        switch(&mut app);
        shows(&mut app, "Asking GitHub…");
        give(&mut app, answer);
        app
    }

    /// Answers the last question about the issues.
    #[track_caller]
    fn give(app: &mut App, answer: Result<OpenIssues, &str>) {
        let asked = app.asks.iter().rev().find_map(|ask| match ask {
            Ask::Issues { form, .. } => Some(*form),
            _ => None,
        });
        app.asks.clear();
        app.answered(Answer::Issues {
            form: asked.expect("the issues were not asked for"),
            issues: answer.map_err(str::to_owned),
        });
    }

    fn one(title: &str, body: &str) -> OpenIssues {
        OpenIssues {
            issues: vec![OpenIssue {
                issue: Issue {
                    number: 7,
                    url: "https://github.com/yournook/app/issues/7".to_owned(),
                    title: title.to_owned(),
                    body: body.to_owned(),
                },
                labels: vec!["b\u{1b}[2Jug".to_owned()],
            }],
            has_more: false,
        }
    }

    /// The prompt and the issue of the only task that was asked for.
    #[track_caller]
    fn started(app: &mut App) -> (String, Option<Issue>) {
        let mut runs = app.asks.drain(..).filter_map(|ask| match ask {
            Ask::Do {
                request: Request::Run { prompt, issue, .. },
                ..
            } => Some((prompt, issue)),
            _ => None,
        });
        let run = runs.next().expect("no task was asked for");
        assert!(runs.next().is_none());
        run
    }

    #[test]
    fn an_issue_is_found_by_its_number_its_title_and_its_label() {
        for (keys, found) in [
            ("#58", &[58][..]),
            ("ACCENTS", &[61]),
            ("ｃｓｖ", &[63, 49]),
            ("priv", &[47]),
            ("nothing has this", &[]),
        ] {
            let mut app = picking(Ok(issues()));
            press(&mut app, KeyCode::Down);
            type_keys(&mut app, keys);
            let picker = &app.form.as_ref().unwrap().picker;
            let numbers: Vec<u64> = picker.matches().iter().map(|it| it.issue.number).collect();
            assert_eq!(numbers, found, "{keys}");
            // A new search begins at the top.
            assert_eq!(picker.chosen().map(|it| it.number), found.first().copied());
            shows(
                &mut app,
                found.first().map_or("No open issue matches.", |_| "next"),
            );
        }
    }

    #[test]
    fn a_task_starts_with_the_issue_and_what_the_user_adds() {
        let mut app = picking(Ok(issues()));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        shows(&mut app, "New task for issue #61");
        shows(&mut app, "From issue #61. Change the text as you like.");
        type_keys(&mut app, " Also in the sidebar.");
        press(&mut app, KeyCode::Enter);

        let (prompt, from) = started(&mut app);
        assert_eq!(
            prompt,
            "Search ignores accents\n\nBoth spellings should find both names. \
             Also in the sidebar."
        );
        assert_eq!(from, Some(issue(61)));
    }

    #[test]
    fn every_text_is_still_there_after_the_tabs_were_switched() {
        let mut app = picking(Ok(issues()));
        switch(&mut app);
        type_keys(&mut app, "My own task");
        switch(&mut app);
        type_keys(&mut app, "accents");
        press(&mut app, KeyCode::Enter);
        type_keys(&mut app, " More.");
        let changed = written(&app).to_owned();

        // From the text of the issue, over the issues, to the other tab and back.
        switch(&mut app);
        shows(&mut app, "#61");
        assert!(!screen(&mut app).contains("#63"));
        switch(&mut app);
        assert_eq!(written(&app), "My own task");
        switch(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(written(&app), changed);

        // The tabs can be clicked, and the text is sent without the issue.
        screen(&mut app);
        let tab = app.hits.form.as_ref().unwrap().tabs[0].0;
        click(&mut app, tab);
        press(&mut app, KeyCode::Enter);
        assert_eq!(started(&mut app), ("My own task".to_owned(), None));
    }

    /// What terminals send for shift and tab.
    const SHIFT_TAB: [KeyEvent; 2] = [
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
    ];

    #[test]
    fn tab_goes_through_all_rows_of_a_new_task_and_shift_tab_goes_back() {
        let rows = [
            Row::Text,
            Row::Agent,
            Row::Talk,
            Row::Branch,
            Row::Scope,
            Row::Text,
        ];
        let row = |app: &App| app.form.as_ref().unwrap().row.unwrap();
        for from_issue in [false, true] {
            for shift_tab in SHIFT_TAB {
                let mut app = picking(Ok(issues()));
                if from_issue {
                    press(&mut app, KeyCode::Enter);
                } else {
                    switch(&mut app);
                }
                type_keys(&mut app, " Mine.");
                let text = written(&app).to_owned();

                assert_eq!(row(&app), rows[0]);
                for expected in &rows[1..] {
                    press(&mut app, KeyCode::Tab);
                    assert_eq!(row(&app), *expected, "tab, {from_issue}");
                }
                for expected in rows.iter().rev().skip(1) {
                    app.event(Event::Key(shift_tab));
                    assert_eq!(row(&app), *expected, "{shift_tab:?}, {from_issue}");
                }
                assert_eq!(written(&app), text);
            }
        }
    }

    #[test]
    fn tab_and_shift_tab_stay_in_the_only_row_of_the_issues() {
        for key in SHIFT_TAB.into_iter().chain([KeyCode::Tab.into()]) {
            let mut app = picking(Ok(issues()));
            type_keys(&mut app, "c");
            press(&mut app, KeyCode::Down);
            let before = screen(&mut app);
            app.event(Event::Key(key));
            assert_eq!(screen(&mut app), before, "{key:?}");
            type_keys(&mut app, "sv");
            let find = app.form.as_ref().unwrap().picker.find.text();
            assert_eq!(find, "csv", "{key:?}");
        }
    }

    #[test]
    fn the_key_for_the_other_tab_changes_no_text_and_works_in_every_row() {
        let is_picking = |app: &App| app.form.as_ref().unwrap().way == Way::Pick;
        for tabs in 0..5 {
            let mut app = picking(Ok(issues()));
            type_keys(&mut app, "ｃｓ");
            switch(&mut app);
            // As an input method gives it, with the cursor before the last character.
            type_keys(&mut app, "検索を直");
            press(&mut app, KeyCode::Left);
            for _ in 0..tabs {
                press(&mut app, KeyCode::Tab);
            }
            switch(&mut app);
            assert!(is_picking(&app), "after {tabs} tabs");
            type_keys(&mut app, "ｖ");
            assert_eq!(app.form.as_ref().unwrap().picker.find.text(), "ｃｓｖ");
            switch(&mut app);
            type_keys(&mut app, "早く");
            assert_eq!(written(&app), "検索を早く直", "after {tabs} tabs");
        }

        // Without ctrl it is a letter, also a full-width one, and with more it is nothing.
        let mut app = picking(Ok(issues()));
        switch(&mut app);
        type_keys(&mut app, "tTｔ");
        for modifiers in [KeyModifiers::ALT, KeyModifiers::CONTROL | KeyModifiers::ALT] {
            app.event(Event::Key(KeyEvent::new(KeyCode::Char('t'), modifiers)));
        }
        assert!(!is_picking(&app));
        assert_eq!(written(&app), "tTｔ");
    }

    #[test]
    fn a_click_outside_keeps_a_text_that_is_not_on_the_screen() {
        let mut app = picking(Ok(issues()));
        switch(&mut app);
        type_keys(&mut app, "My own task");
        switch(&mut app);
        screen(&mut app);
        click(&mut app, Rect::new(0, 0, 1, 1));
        shows(&mut app, "Still open, to keep what you wrote.");
    }

    #[test]
    fn an_issue_that_has_a_task_opens_it_unless_that_loses_a_text() {
        let mut app = picking(Ok(issues()));
        type_keys(&mut app, "rate limit");
        shows(&mut app, "task 2");
        shows(&mut app, "open its task");
        press(&mut app, KeyCode::Enter);
        assert!(app.form.is_none());
        let open = app.details.as_ref().map(|details| details.task);
        assert_eq!(open, TaskId::new(2));

        let mut app = picking(Ok(issues()));
        switch(&mut app);
        type_keys(&mut app, "My own task");
        switch(&mut app);
        type_keys(&mut app, "rate limit");
        press(&mut app, KeyCode::Enter);
        shows(&mut app, "It has task 2.");

        // The tasks of these are closed.
        for (keys, title) in [
            ("config file", "New task for issue #55"),
            ("customer", "New task for issue #49"),
        ] {
            let mut app = picking(Ok(issues()));
            type_keys(&mut app, keys);
            press(&mut app, KeyCode::Enter);
            shows(&mut app, title);
        }

        // Also over the list of the closed tasks, the task of the issue opens.
        let mut app = picking(Ok(issues()));
        press(&mut app, KeyCode::Esc);
        type_keys(&mut app, "vn");
        switch(&mut app);
        give(&mut app, Ok(issues()));
        type_keys(&mut app, "rate limit");
        press(&mut app, KeyCode::Enter);
        let open = app.details.as_ref().map(|details| details.task);
        assert_eq!(open, TaskId::new(2));
    }

    #[test]
    fn the_last_of_500_issues_is_reached_and_a_click_chooses_one() {
        let all = OpenIssues {
            issues: (1..=500)
                .rev()
                .map(|number| OpenIssue {
                    issue: Issue {
                        number,
                        ..issue(61)
                    },
                    labels: Vec::new(),
                })
                .collect(),
            has_more: true,
        };
        let mut app = picking(Ok(all));
        shows(&mut app, "↓ 490 more, and older ones on GitHub");
        for _ in 0..600 {
            press(&mut app, KeyCode::Down);
        }
        shows(&mut app, "#1 ");
        shows(&mut app, "↑ 490  ↓ 0 more");
        let rows = &app.hits.form.as_ref().unwrap().issues;
        let (first, count) = (rows[0].0, rows.len());
        assert_eq!(count, 10);
        click(&mut app, first);
        shows(&mut app, "New task for issue #10");
    }

    #[test]
    fn without_issues_or_github_the_other_tab_still_starts_a_task() {
        let none = OpenIssues {
            issues: Vec::new(),
            has_more: false,
        };
        for (answer, says) in [
            (Ok(none), "The repository has no open issue."),
            (Err("no login"), "No login"),
        ] {
            let mut app = picking(answer);
            shows(&mut app, says);
            press(&mut app, KeyCode::Enter);
            switch(&mut app);
            type_keys(&mut app, "My own task");
            press(&mut app, KeyCode::Enter);
            assert_eq!(started(&mut app), ("My own task".to_owned(), None));
        }
        // What was missing is asked for again.
        let mut app = picking(Err("no login"));
        press(&mut app, KeyCode::Enter);
        give(&mut app, Ok(issues()));
        shows(&mut app, "#63");
    }

    #[test]
    fn an_issue_cannot_change_the_screen_and_is_recorded_as_it_was_read() {
        let mut app = picking(Ok(one(
            "--yolo\u{1b}[2J",
            "a\r\n\u{1b}]0;title\u{7}b\u{202e}c",
        )));
        shows(&mut app, "#7    --yolo");
        shows(&mut app, "bug");
        press(&mut app, KeyCode::Enter);
        shows(&mut app, "Issue #7: --yolo");
        // What changes the direction of text is made visible.
        assert!(!screen(&mut app).contains('\u{202e}'));
        press(&mut app, KeyCode::Enter);

        let (prompt, from) = started(&mut app);
        assert_eq!(prompt, "Issue #7: --yolo\n\na\nb\u{202e}c");
        let from = from.unwrap();
        assert_eq!((&*from.title, &*from.body), ("--yolo", "a\nb\u{202e}c"));
    }

    #[test]
    fn what_was_asked_is_shown_from_every_screen() {
        let mut overview = from_issue(1, TaskState::NeedsReview, 52);
        overview.prompt = Some(format!("{}\n\nKeep it short.", issue(52).text()));
        let found = results(&overview);
        let (mut overview_closed, closed_results) = (overview.clone(), found.clone());
        let mut from_board = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut from_board);
        type_keys(&mut from_board, "o");
        crate::fixtures::give_results(&mut from_board, found.clone());

        let mut from_details = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut from_details);
        open(&mut from_details, found.clone(), &named);
        type_keys(&mut from_details, "Go");

        overview.task.state = TaskState::Running;
        overview.interactive = true;
        let mut from_talk = app(Scheme::Plain, vec![overview]);
        screen(&mut from_talk);
        talk_to(&mut from_talk, 1, SIZE, b"ready");
        crate::fixtures::give_results(&mut from_talk, found);
        from_talk.event(Event::Key(control('g')));
        type_keys(&mut from_talk, "o");

        overview_closed.task.state = TaskState::Cleaned;
        let mut from_closed = app(Scheme::Plain, vec![overview_closed]);
        screen(&mut from_closed);
        type_keys(&mut from_closed, "vo");
        crate::fixtures::give_results(&mut from_closed, closed_results);

        let apps = [
            Box::new(from_board),
            Box::new(from_details),
            Box::new(from_talk),
            Box::new(from_closed),
        ];
        for mut app in apps {
            for line in [
                "asked  from GitHub",
                "#52 Login has no rate limit",
                "https://github.com/yournook/app/issues/52",
                "The whole text that the agent got:",
                "Keep it short.",
            ] {
                shows(&mut app, line);
            }
        }
    }

    #[test]
    fn the_page_is_that_of_the_issue_or_else_of_the_pull_request() {
        let opened = |overview: &TaskOverview, keys: &str| {
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            screen(&mut app);
            if !keys.is_empty() {
                open(&mut app, results(overview), &named);
            }
            type_keys(&mut app, keys);
            app.asks.clear();
            type_keys(&mut app, "O");
            let urls = app.asks.drain(..).map(|ask| match ask {
                Ask::Open { url } => url,
                other => panic!("{other:?}"),
            });
            (urls.collect::<Vec<_>>(), app.bottom)
        };
        let mut overview = from_issue(1, TaskState::Passed, 52);
        let issue = "https://github.com/yournook/app/issues/52";
        let pull = "https://github.com/yournook/app/pull/40";
        assert_eq!(opened(&overview, "").0, [issue]);
        overview.pull_request = Some(pull_request(1));
        assert_eq!(opened(&overview, "").0, [pull]);
        assert_eq!(opened(&overview, "o").0, [issue]);
        assert_eq!(opened(&overview, "G").0, [pull]);

        // Only a page on GitHub is opened.
        overview.pull_request = None;
        overview.issue.as_mut().unwrap().url = "file:///etc/passwd".to_owned();
        overview.issue.as_mut().unwrap().number = 1;
        for overview in [&overview, &task(1, TaskState::Passed, "why", 1)] {
            let (urls, says) = opened(overview, "");
            assert_eq!(urls, Vec::<String>::new());
            assert!(matches!(says, Bottom::Wrong(_)), "{says:?}");
        }
    }
}
