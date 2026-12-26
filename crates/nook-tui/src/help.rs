//! The help: what the words, the marks, and the keys of the UI mean, in topics.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then, Want};
use crate::input::LETTER_HINT;
use crate::theme::Hue;

/// Where the documentation is. It is on GitHub until the website has pages of its own.
const DOCS: &str = "https://github.com/yournook/nook/blob/main/docs/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    Columns,
    Projects,
    Groups,
    Card,
    Gates,
    Decisions,
    Talking,
    GitHub,
    Issues,
    Agents,
    Keys,
}

/// A word, a mark, or a key, and what it means.
pub(crate) struct Meaning {
    pub(crate) term: &'static str,
    pub(crate) text: &'static str,
    pub(crate) hue: Hue,
}

/// What the help has about a topic. All of it has to fit into a terminal of 80 columns
/// and 24 rows.
pub(crate) struct Page {
    pub(crate) title: &'static str,
    /// The page below [`DOCS`] that has more about it. If only a part of the page is
    /// about it, the heading of that part follows, as GitHub links to it.
    address: &'static str,
    /// An empty row separates two of them.
    pub(crate) groups: &'static [&'static [Meaning]],
}

const fn says(term: &'static str, text: &'static str) -> Meaning {
    colored(term, text, Hue::Yellow)
}

const fn colored(term: &'static str, text: &'static str, hue: Hue) -> Meaning {
    Meaning { term, text, hue }
}

const COLUMNS: Page = Page {
    title: "The columns",
    address: "terminal-ui/board.md",
    groups: &[
        &[
            colored("Queued", "Waits for a slot or other tasks.", Hue::Dim),
            colored("Working", "It runs. \"quiet 4m\": no output.", Hue::Blue),
            says("Needs you", "Waits for you to decide or answer."),
            colored("Ready", "Passed. Its pull request is left.", Hue::Green),
            colored("closed", "Merged, cleaned, or dropped.", Hue::Dim),
            colored("4/4 running", "Slots in use, of all slots.", Hue::Dim),
            colored("before", "The chosen task needs this one.", Hue::Blue),
            colored("after", "This one needs the chosen task.", Hue::Blue),
        ],
        &[
            says("tab", "The next task that needs you."),
            says("shift+tab", "The one before."),
            says("v", "Lists the closed tasks."),
            says("n", "Starts a new task."),
            says("claude -", "The usage of your plan is unknown."),
        ],
    ],
};

const PROJECTS: Page = Page {
    title: "The projects",
    address: "terminal-ui/projects.md",
    groups: &[
        &[
            says("? ▸ · ✓", "Need you, at work, waiting, ready."),
            says("●", "Needs you, and you have not looked."),
            says("+2", "Tasks that need you elsewhere."),
            colored("!", "No connection. The numbers are old.", Hue::Red),
            colored("■", "Stopped. Nothing starts in it.", Hue::Yellow),
        ],
        &[
            says("w", "Goes to the list, or back."),
            says("1-9", "In the list: goes to that number."),
            says("b", "Hides the list, or shows it."),
            says("n +", "In the list: adds a repository."),
            says("e", "In the list: its name, its group."),
            says("s", "In the list: stops or starts it."),
            says("D", "In the list: removes the project. Nothing is deleted."),
        ],
    ],
};

const GROUPS: Page = Page {
    title: "Groups of projects",
    address: "terminal-ui/groups.md",
    groups: &[
        &[
            says("group", "Has a board with all their tasks."),
            says("11", "The first project of group 1."),
            says("z ▾ ▸", "In the list: hides or shows them."),
            says(
                "e",
                "In the list: puts a project into a group, or renames a group.",
            ),
            says("D", "In the list: removes only the group."),
        ],
        &[
            says("ctrl+j/k", "The next one, or the one before."),
            says(
                "ctrl+↑ ↓",
                "The same. On macOS, Mission Control and App Exposé take them. Free \
                 them in System Settings, Keyboard, Keyboard Shortcuts, Mission Control. \
                 ctrl+j/k always work.",
            ),
        ],
    ],
};

const CARD: Page = Page {
    title: "The line on a card",
    address: "terminal-ui/board.md#the-marks-on-a-card",
    groups: &[
        &[
            says("agent", "It works on a branch of its own."),
            says("gates", "Your commands judge the change."),
            says("you", "You decide, if something was found."),
            says("PR", "✓ once it can be merged now."),
        ],
        &[
            colored("⠹ ▸", "runs now; it turns if nook runs it", Hue::Blue),
            says("?", "waits for you"),
            colored("✓", "done", Hue::Green),
            colored("✗ !", "did not pass, or had an error", Hue::Red),
            colored("· -", "not yet, or not needed", Hue::Dim),
            colored("·", "no merge: a rule, or other commits", Hue::Yellow),
        ],
        &[
            says("▌ ▸", "In front of a row: it is chosen."),
            says("↑ ↓ …", "There is more than fits."),
        ],
    ],
};

const GATES: Page = Page {
    title: "Gates",
    address: "terminal-ui/gates.md",
    groups: &[
        &[
            says(
                "gate",
                "A command in nook.toml that judges a change, such as the tests.",
            ),
            says("on_fail", "What happens if it does not pass."),
            says("\"fail\"", "The task is Failed."),
            says(
                "\"review\"",
                "You judge the result. It runs after the other gates passed.",
            ),
            says(
                "exclusive",
                "With true, it waits while another such gate runs, in any project.",
            ),
            says("no gate", "Nothing was checked: you decide."),
        ],
        &[says(
            "settings",
            "~/.nook/nook.toml is for every project. A project with gates of \
                         its own uses only those.",
        )],
    ],
};

const DECISIONS: Page = Page {
    title: "Approve, reject, drop",
    address: "terminal-ui/actions.md",
    groups: &[&[
        says("● ○", "A reason not seen yet, a seen one."),
        colored(
            "a approve",
            "Accepts every reason. Its branch is then pushed, never merged.",
            Hue::Green,
        ),
        colored("r reject", "Says what is wrong. The task stays.", Hue::Red),
        colored("f fix", "The agent fixes what is wrong.", Hue::Blue),
        colored("t resume", "The agent goes on and remembers.", Hue::Blue),
        colored("T retry", "It starts over, on the same files.", Hue::Blue),
        colored("c recheck", "Only the gates run again.", Hue::Blue),
        colored("C change", "Its priority and earlier tasks.", Hue::Blue),
        colored(
            "E edit, add",
            "What it or its next retry is told.",
            Hue::Blue,
        ),
        colored("s stop", "Stops a run, or a planned resume.", Hue::Red),
        colored("D drop", "Ends it. Keeps its branch and logs.", Hue::Red),
        says("o", "What every run was asked and told."),
        says("e", "Shows the other output of a log."),
    ]],
};

const TALKING: Page = Page {
    title: "Talking to the agent",
    address: "terminal-ui/talking.md",
    groups: &[
        &[
            says("i", "Opens the conversation, or types."),
            says(
                "ctrl+g",
                "Stops typing, so nook has the keys. Until then the agent gets \
                         them all.",
            ),
            says("d", "Shows the changes, or goes back."),
            says("a", "Marks it as decided, for yourself."),
            says(
                "f",
                "Ends the conversation. Then the gates run, and if they pass, \
                         a PR opens. If you said nothing and nothing changed, all \
                         is as before.",
            ),
            says("q", "Only leaves. The agent goes on."),
        ],
        &[
            colored("⠹ working", "The agent is busy.", Hue::Mauve),
            says("? undecided", "The agent is quiet: your turn."),
            colored("✓ decided", "You pressed a.", Hue::Green),
        ],
    ],
};

const GITHUB: Page = Page {
    title: "GitHub",
    address: "terminal-ui/pull-requests.md",
    groups: &[&[
        says("PR", "Nook pushes a task that passed, and opens one."),
        says("p", "Does so by hand, once you confirm."),
        says("O", "Opens the PR or issue on GitHub."),
        says("P", "Shows it here. Or click its #40."),
        says(
            "review",
            "If it asks for changes, or a check fails, the task needs you. \
                 f lets the agent fix it, i talks to it.",
        ),
        says("c", "Runs its failed checks there again."),
        says("m", "Merges it, once you confirm."),
        says("X", "Only closes it. The task stays."),
        says("#40", "A number of GitHub. Task 18 is one of nook."),
    ]],
};

const ISSUES: Page = Page {
    title: "Issues",
    address: "terminal-ui/issues.md",
    groups: &[
        &[
            says("issue", "n, ctrl+t lists the open issues."),
            says("I", "Opens an issue from a note."),
        ],
        &[
            says("sync #7", "Nook made the task: #7 has the label."),
            says(
                "issue:",
                "What changed there since the task started, such as closed.",
            ),
            says("A", "Lists the issues that wait for you."),
            says("a", "Agrees to the text that you read."),
            says("S", "Reads the issues with the label now."),
        ],
    ],
};

const AGENTS: Page = Page {
    title: "Agents",
    address: "terminal-ui/agents.md",
    groups: &[
        &[
            says(
                "agent",
                "A command with a name in nook.toml, such as claude.",
            ),
            says("first one", "Is used unless you choose another."),
            says("run 2", "The task went back to an agent or to the gates."),
            says(
                "note",
                "The agent has to tell you something. The task goes on once you \
                         approve it.",
            ),
        ],
        &[
            says("{task}", "Stands for what you write, in the prompt there."),
            says(
                "{prompt}",
                "Stands for the whole text, in the arguments there.",
            ),
            says("to talk", "An agent needs interactive_args."),
        ],
    ],
};

const KEYS: Page = Page {
    title: "Keys",
    address: "terminal-ui.md#keys-outside-a-text-field",
    groups: &[
        &[
            says("space", "Lists what you can do here."),
            says("?", "Explains the words and marks."),
            says("enter", "Opens what is chosen."),
            says("u", "How much of your plan is used."),
            says("q esc", "Goes one step back."),
            says("ctrl+c x2", "Leaves nook. On the board, q q too."),
        ],
        &[
            says("h j k l", "Move, like the arrows."),
            says("gg G", "Go to the first, and to the last."),
            says("ctrl+d/u", "Moves further down, or up."),
            says("0-9", "On the board: 1 8 goes to task 18."),
            says("/ n N", "Finds. Then goes on, or back."),
            says(":", "Takes a command, such as :new."),
            says("✕", "Closes. You can click the rest too."),
        ],
    ],
};

impl Topic {
    /// From top to bottom in the list.
    pub(crate) const ALL: [Self; 11] = [
        Self::Columns,
        Self::Projects,
        Self::Groups,
        Self::Card,
        Self::Gates,
        Self::Decisions,
        Self::Talking,
        Self::GitHub,
        Self::Issues,
        Self::Agents,
        Self::Keys,
    ];

    pub(crate) fn page(self) -> &'static Page {
        match self {
            Self::Columns => &COLUMNS,
            Self::Projects => &PROJECTS,
            Self::Groups => &GROUPS,
            Self::Card => &CARD,
            Self::Gates => &GATES,
            Self::Decisions => &DECISIONS,
            Self::Talking => &TALKING,
            Self::GitHub => &GITHUB,
            Self::Issues => &ISSUES,
            Self::Agents => &AGENTS,
            Self::Keys => &KEYS,
        }
    }

    pub(crate) fn url(self) -> String {
        format!("{DOCS}{}", self.page().address)
    }

    /// The topic `steps` places on in the list, which has no end.
    pub(crate) fn step(self, steps: isize) -> Self {
        let last = Self::ALL.len().cast_signed();
        let at = Self::ALL.iter().position(|&topic| topic == self);
        let at = at.unwrap_or(0).cast_signed() + steps;
        Self::ALL[at.rem_euclid(last).cast_unsigned()]
    }
}

impl App {
    /// Opens the help over the screen, at the topic that fits it.
    pub(crate) fn open_help(&mut self) {
        self.help = Some(if self.list_has_keys() {
            match self.spaces.shown_group() {
                Some(_) => Topic::Groups,
                None => Topic::Projects,
            }
        } else if self.talk.is_some() {
            Topic::Talking
        } else if self.details.is_some() || self.closed.is_some() {
            Topic::Decisions
        } else {
            Topic::Columns
        });
    }

    /// Does what `key` does while the help shows `topic`.
    pub(crate) fn help_key(&mut self, topic: Topic, key: KeyEvent) {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | '?') => self.help = None,
            KeyCode::BackTab | KeyCode::Char('k') | KeyCode::Up => {
                self.help = Some(topic.step(-1));
            }
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.help = Some(topic.step(-1));
            }
            KeyCode::Tab | KeyCode::Char('j') | KeyCode::Down => {
                self.help = Some(topic.step(1));
            }
            KeyCode::Enter => self.read_more(topic),
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    /// Opens the page about `topic` in the browser.
    pub(crate) fn read_more(&mut self, topic: Topic) {
        self.bottom = Bottom::done("Opening the page in the browser.");
        self.asks.push(Ask {
            want: Want::Open(topic.url()),
            then: Then::Tried,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;
    use std::collections::BTreeSet;

    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};
    use ratatui::layout::Rect;

    use super::{Meaning, Topic};
    use crate::app::{App, Bottom};

    use crate::canvas::{THICK, THIN};
    use crate::fixtures::*;
    use crate::menu::tests::{Made, screens};
    use crate::motion::TURN;
    use crate::parts::control;
    use crate::theme::Scheme;
    use crate::ui::Does;

    const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

    fn middle(area: Rect) -> (u16, u16) {
        (area.x + area.width / 2, area.y)
    }

    fn with_keys(mut app: App, size: (u16, u16), keys: &str) -> App {
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        render(&mut app, size.0, size.1);
        app
    }

    fn talking(size: (u16, u16)) -> App {
        let mut app = talking_like_the_design(Scheme::Plain, size);
        app.event(Event::Key(control('g')));
        app
    }

    /// A kind of screen, the topic that fits it, and how to make it.
    type Kind = (&'static str, Topic, Box<dyn Fn() -> App>);

    fn kinds(size: (u16, u16)) -> Vec<Kind> {
        let board = || {
            let states = [
                TaskState::NeedsReview,
                TaskState::Running,
                TaskState::Dropped,
            ];
            let tasks = states.into_iter().zip(1..);
            let tasks = tasks.map(|(state, id)| task(id, state, "why", 1));
            app(Scheme::Plain, tasks.collect())
        };
        let board = move |keys| move || with_keys(board(), size, keys);
        vec![
            ("board", Topic::Columns, Box::new(board(""))),
            (
                "no task",
                Topic::Columns,
                Box::new(move || with_keys(app(Scheme::Plain, vec![]), size, "")),
            ),
            ("details", Topic::Decisions, Box::new(board("\n"))),
            ("closed", Topic::Decisions, Box::new(board("v"))),
            ("closed details", Topic::Decisions, Box::new(board("v\n"))),
            (
                "projects",
                Topic::Projects,
                Box::new(move || with_keys(managing(Scheme::Plain), size, "w")),
            ),
            (
                "no project",
                Topic::Projects,
                Box::new(move || with_keys(no_project(Scheme::Plain), size, "")),
            ),
            (
                "conversation",
                Topic::Talking,
                Box::new(move || talking(size)),
            ),
        ]
    }

    #[test]
    fn it_opens_at_the_topic_of_the_screen_and_each_way_out_leaves_the_screen_as_it_was() {
        for size in SIZES {
            for (name, topic, make) in kinds(size) {
                for way in ["esc", "q", "?", "cross", "outside"] {
                    let mut app = make();
                    let before = render(&mut app, size.0, size.1);

                    press(&mut app, KeyCode::Char('?'));
                    let shown = text(&render(&mut app, size.0, size.1));
                    assert_eq!(app.help, Some(topic), "{name}");
                    assert!(shown.contains("─ help ─"), "{name}: {shown}");
                    let (frame, cross) = app.hits.window();
                    match way {
                        "esc" => press(&mut app, KeyCode::Esc),
                        "cross" => click(&mut app, middle(cross)),
                        "outside" => click(&mut app, (frame.x - 1, frame.y)),
                        key => press_keys(&mut app, key),
                    }

                    assert_eq!(app.help, None, "{name}: {way}");
                    app.pointer = None;
                    let after = render(&mut app, size.0, size.1);
                    assert_eq!(after, before, "{name}: {way}");
                    assert_eq!(app.bottom, Bottom::Keys, "{name}: {way}");
                }
            }
        }
    }

    #[test]
    fn a_click_on_its_button_opens_it_on_every_screen_also_while_the_user_types_to_the_agent() {
        for size in SIZES {
            let typing = move || talking_like_the_design(Scheme::Plain, size);
            let mut all = kinds(size);
            all.push(("typing", Topic::Talking, Box::new(typing)));
            for (name, topic, make) in all {
                let mut app = make();
                let before = render(&mut app, size.0, size.1);
                let button = app.hits.button(KeyCode::Char('?'));
                let button = button.unwrap_or_else(|| panic!("{name} {size:?}"));
                click(&mut app, middle(button));
                assert_eq!(app.help, Some(topic), "{name}");

                // Nothing that is typed or pasted reaches the agent.
                app.to_session.clear();
                press(&mut app, KeyCode::Char('x'));
                app.event(Event::Paste("text".to_owned()));
                assert!(app.to_session.is_empty(), "{name}");

                press(&mut app, KeyCode::Esc);
                app.pointer = None;
                assert_eq!(render(&mut app, size.0, size.1), before, "{name}");
            }
        }
    }

    #[test]
    fn in_a_field_the_button_is_not_there_and_its_key_is_a_letter() {
        let mut app = with_keys(app(Scheme::Plain, vec![]), (120, 34), "/what?");

        assert_eq!(app.help, None);
        assert!(matches!(&app.bottom, Bottom::Find(field) if field.text() == "what?"));
        assert_eq!(app.hits.button(KeyCode::Char('?')), None);
        press(&mut app, KeyCode::Esc);
        press_keys(&mut app, ":help\n");
        assert_eq!(app.help, Some(Topic::Columns));
    }

    #[test]
    fn every_topic_is_reached_by_keys_by_the_wheel_and_by_a_click() {
        let size = (80, 24);
        let mut app = with_keys(app(Scheme::Plain, vec![]), size, "?");
        for next in [
            KeyCode::Char('j'),
            KeyCode::Down,
            KeyCode::Tab,
            KeyCode::Char('ｊ'),
        ] {
            for topic in Topic::ALL {
                assert_eq!(app.help, Some(topic), "{next:?}");
                press(&mut app, next);
            }
            assert_eq!(app.help, Some(Topic::Columns), "it goes round");
        }
        for before in [KeyCode::Char('k'), KeyCode::Up, KeyCode::BackTab] {
            press(&mut app, before);
            assert_eq!(app.help, Some(Topic::Keys), "{before:?}");
            press(&mut app, KeyCode::Down);
        }
        render(&mut app, size.0, size.1);
        mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
        assert_eq!(app.help, Some(Topic::Projects));
        mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
        assert_eq!(app.help, Some(Topic::Columns));
        for topic in Topic::ALL {
            let row = app.hits.place(&Does::Topic(topic)).unwrap();
            click(&mut app, (row.x, row.y));
            assert_eq!(app.help, Some(topic));
        }
    }

    #[test]
    fn no_key_reaches_the_screen_behind_it() {
        let size = (120, 34);
        for (name, _, make) in kinds(size) {
            let mut app = make();
            let before = render(&mut app, size.0, size.1);
            app.asks.clear();
            press(&mut app, KeyCode::Char('?'));
            for key in (' '..='~').filter(|key| !matches!(key, '?' | 'q')) {
                press(&mut app, KeyCode::Char(key));
            }
            assert!(app.help.is_some() && app.asks.is_empty(), "{name}");
            press(&mut app, KeyCode::Esc);
            assert_eq!(render(&mut app, size.0, size.1), before, "{name}");
        }
    }

    #[test]
    fn nothing_that_it_says_is_cut_off() {
        for size in SIZES {
            for topic in Topic::ALL {
                let mut app = app(Scheme::Plain, vec![]);
                app.help = Some(topic);
                let screen = text(&render(&mut app, size.0, size.1));
                // What is at the right of the rule, in one line.
                let right = |line: &str| {
                    let inside = line.split('│').nth(2)?;
                    Some(inside.split_whitespace().collect::<Vec<_>>().join(" "))
                };
                let rows: Vec<String> = screen.lines().filter_map(right).collect();
                let said = rows.join(" ");
                let groups = topic.page().groups.iter().copied();
                for Meaning { term, text, .. } in groups.flatten() {
                    let wanted = format!("{term} {text}");
                    assert!(said.contains(&wanted), "{size:?} {wanted}: {screen}");
                }
                assert!(rows.concat().contains(&topic.url()), "{size:?}: {screen}");
                assert!(!screen.contains("a larger window"), "{size:?}: {screen}");
            }
        }
        let mut app = app(Scheme::Plain, vec![]);
        app.help = Some(Topic::Keys);
        let screen = text(&render(&mut app, 80, 18));
        assert!(screen.contains("a larger window shows more"), "{screen}");
        for (width, height) in [(1, 1), (5, 3), (30, 8), (40, 24)] {
            render(&mut app, width, height);
        }
    }

    /// The words of every term.
    fn terms(topics: &[Topic]) -> BTreeSet<&'static str> {
        let groups = topics.iter().flat_map(|topic| topic.page().groups);
        let meanings = groups.copied().flatten();
        meanings.flat_map(|it| it.term.split(' ')).collect()
    }

    /// Every screen that has a key list or a mark of its own.
    fn every_screen(size: (u16, u16)) -> Vec<Made> {
        let mut all = screens(size);
        all.push((
            "closed tasks".to_owned(),
            Box::new(move || {
                let app = app(Scheme::Plain, like_the_design_with_pull_requests());
                with_keys(app, size, "v")
            }),
        ));
        all.push((
            "pull requests".to_owned(),
            Box::new(move || {
                let app = app(Scheme::Plain, like_the_design_with_pull_requests());
                with_keys(app, size, "")
            }),
        ));
        all.push((
            "reasons".to_owned(),
            Box::new(move || {
                let (overview, results) = several_signals();
                let mut app = with_keys(app(Scheme::Plain, vec![overview]), size, "");
                open(&mut app, results, &named);
                with_keys(app, size, "j")
            }),
        ));
        for keys in ["", "w"] {
            all.push((
                format!("projects {keys}"),
                Box::new(move || with_keys(managing(Scheme::Plain), size, keys)),
            ));
        }
        all.push((
            "no project".to_owned(),
            Box::new(move || with_keys(no_project(Scheme::Plain), size, "")),
        ));
        all
    }

    #[test]
    fn every_key_of_the_list_of_keys_is_explained() {
        for size in SIZES {
            for (name, make) in every_screen(size) {
                let app = make();
                // The keys of the list of projects mean something else there.
                let explained = if app.list_has_keys() {
                    terms(&[Topic::Projects, Topic::Groups, Topic::Keys])
                } else {
                    terms(&Topic::ALL)
                };
                for entry in app.sections().iter().flat_map(|it| &it.entries) {
                    for key in entry.label.split(' ') {
                        assert!(explained.contains(key), "{name}: {} ({key})", entry.label);
                    }
                }
            }
        }
    }

    #[test]
    fn every_mark_that_is_drawn_is_explained() {
        let explained = terms(&Topic::ALL).into_iter().collect::<String>();
        let borders: String = [&THIN, &THICK]
            .map(|it| {
                [
                    it.top_left,
                    it.top_right,
                    it.bottom_left,
                    it.bottom_right,
                    it.horizontal,
                    it.vertical,
                ]
                .concat()
            })
            .concat();
        let mut marks = BTreeSet::new();
        for size in SIZES {
            for (_, make) in every_screen(size) {
                let screen = text(&render(&mut make(), size.0, size.1));
                marks.extend(screen.chars().filter(|char| !char.is_ascii()));
                // A mark of ASCII is alone, or before a step or a number.
                for word in
                    screen.split(|char: char| char.is_whitespace() || borders.contains(char))
                {
                    let name = word.trim_start_matches(['?', '!', '-']);
                    if name.is_empty()
                        || ["agent", "gates", "you", "PR"].contains(&name)
                        || name.parse::<u64>().is_ok()
                    {
                        marks.extend(word.strip_suffix(name).unwrap().chars());
                    }
                }
            }
        }
        marks.retain(|&mark| !borders.contains(mark) && !mark.is_alphanumeric());

        // The help shows one of the marks that a running one goes through.
        let turning: String = TURN.concat();
        let turned = |mark| if turning.contains(mark) { '⠹' } else { mark };
        let marks: BTreeSet<char> = marks.into_iter().map(turned).collect();

        for mark in "·▸⠹?✓✗!-●○▌↓…✕".chars() {
            assert!(marks.contains(&mark), "{mark} was not drawn: {marks:?}");
        }
        for mark in marks {
            assert!(explained.contains(mark), "{mark} is not explained");
        }
    }

    /// The headings of `page` as GitHub links to them. One that is a link has no text
    /// below it, because its section has moved to another page.
    fn anchors(page: &str) -> Vec<String> {
        let headings = page.lines().filter(|line| line.starts_with("##"));
        let headings = headings.filter(|line| !line.contains('['));
        let anchor = |line: &str| {
            let title = line.trim_start_matches('#').trim().to_lowercase();
            let title = title.replace(' ', "-");
            title
                .chars()
                .filter(|char| char.is_alphanumeric() || *char == '-')
                .collect()
        };
        headings.map(anchor).collect()
    }

    #[test]
    fn every_topic_opens_a_page_that_exists_at_a_heading_that_has_text() {
        let size = (80, 24);
        for topic in Topic::ALL {
            let url = topic.url();
            let docs = "https://github.com/yournook/nook/blob/main/docs/";
            let address = url.strip_prefix(docs).unwrap_or_else(|| panic!("{url}"));
            let (file, anchor) = match address.split_once('#') {
                Some((file, anchor)) => (file, Some(anchor)),
                None => (address, None),
            };
            let path = format!("{}/../../docs/{file}", env!("CARGO_MANIFEST_DIR"));
            let page = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{url}: {err}"));
            if let Some(anchor) = anchor {
                let anchors = anchors(&page);
                assert!(anchors.iter().any(|it| it == anchor), "{url}: {anchors:?}");
            }

            for way in ["enter", "link", "button"] {
                let mut app = app(Scheme::Plain, vec![]);
                app.help = Some(topic);
                render(&mut app, size.0, size.1);
                let (link, button) = (
                    app.hits.place(&Does::Page).unwrap(),
                    app.hits.buttons()[0].0,
                );
                match way {
                    "enter" => press(&mut app, KeyCode::Enter),
                    "link" => click(&mut app, (link.x, link.bottom() - 1)),
                    _ => click(&mut app, middle(button)),
                }
                let Some((_, Asked::Open(asked))) = app.asks.pop().map(answers::asked) else {
                    panic!("{way} opens nothing");
                };
                assert_eq!(asked, url, "{way}");
                assert_eq!(app.help, Some(topic), "{way}: the help stays open");
            }
        }
    }

    #[test]
    fn it_says_at_once_when_no_browser_could_be_opened_and_hides_nothing_for_it() {
        let size = (80, 24);
        let mut app = with_keys(app(Scheme::Plain, vec![]), size, "?\n");
        let result = Err("No browser could be opened.".to_owned());
        app.answered(answers::tried(result));

        let screen = text(&render(&mut app, size.0, size.1));
        assert!(screen.contains("No browser could be opened."), "{screen}");
        assert!(screen.contains("enter read more"), "{screen}");
        assert!(screen.contains('╰'), "the frame is whole: {screen}");
    }

    #[test]
    fn a_task_that_changes_behind_it_does_not_close_it() {
        let mut app = with_keys(
            app(Scheme::Plain, vec![task(1, TaskState::Running, "why", 1)]),
            (120, 34),
            "?j",
        );
        put(&mut app, task(1, TaskState::Failed, "why", 1));
        assert_eq!(app.help, Some(Topic::Projects));
        assert_eq!(app.spaces.shown().selected, TaskId::new(1));
    }
}
