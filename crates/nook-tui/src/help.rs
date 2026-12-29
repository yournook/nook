//! The help: what the words, the marks, and the keys of the UI mean, in topics.

use nook_core::ui_settings::{KeyAction, Keys};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then, Want};
use crate::input::LETTER_HINT;
use crate::keys::has;
use crate::terminal::Keyboard;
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
    Lead,
    GitHub,
    Issues,
    Agents,
    Keys,
}

/// A word, a mark, or a key, and what it means. A key that can be changed is in both as
/// [`fill`](crate::keys::fill) takes it.
pub(crate) struct Meaning {
    pub(crate) term: &'static str,
    pub(crate) text: &'static str,
    pub(crate) hue: Hue,
    only: Only,
}

/// When something is said.
#[derive(Clone, Copy)]
enum Only {
    Always,
    /// For a key that only a terminal with exact keys reports.
    WithExactKeys,
    /// While all of these have their default keys.
    WithDefaults(&'static [KeyAction]),
    /// Once one of these has other keys.
    WithOthers(&'static [KeyAction]),
}

impl Meaning {
    /// Whether it is so in a terminal with `keyboard`, while `keys` are in use.
    pub(crate) fn holds_for(&self, keyboard: Keyboard, keys: &Keys) -> bool {
        let are_default = |actions: &[KeyAction]| {
            let defaults = Keys::default();
            let mut all = actions.iter();
            all.all(|&action| keys.of(action) == defaults.of(action))
        };
        match self.only {
            Only::Always => true,
            Only::WithExactKeys => keyboard == Keyboard::Exact,
            Only::WithDefaults(actions) => are_default(actions),
            Only::WithOthers(actions) => !are_default(actions),
        }
    }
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
    Meaning {
        term,
        text,
        hue,
        only: Only::Always,
    }
}

const fn says_only(only: Only, term: &'static str, text: &'static str) -> Meaning {
    Meaning {
        only,
        ..says(term, text)
    }
}

const NEAR_PROJECTS: &[KeyAction] = &[KeyAction::NextProject, KeyAction::PreviousProject];
const STEPS: &[KeyAction] = &[
    KeyAction::Left,
    KeyAction::Down,
    KeyAction::Up,
    KeyAction::Right,
];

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
            says("<next_needing>", "The next task that needs you."),
            says("<previous_needing>", "The one before."),
            says("<closed>", "Lists the closed tasks."),
            says("<new>", "Starts a new task."),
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
            // The page has no row left for a key that is only there after `□`.
            colored(
                "■ □",
                "Stopped (<stop_project>), only its retries (<allow_retries>).",
                Hue::Yellow,
            ),
        ],
        &[
            says(
                "<projects> <switch_list>",
                "Goes to the list or back, hides it.",
            ),
            says("1-9", "In the list: goes to that number."),
            says_only(
                Only::WithExactKeys,
                "ctrl+1-9",
                "The same, also from the board.",
            ),
            says("<projects.talk>", "In the list: talks to its lead."),
            says("<add_project> +", "In the list: adds a repository."),
            says("<edit_project>", "In the list: its name, its group."),
            says("<stop_project>", "In the list: stops or starts it."),
            says("<remove_project>", "Removes it there. Deletes nothing."),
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
            says("<fold> ▾ ▸", "In the list: hides or shows them."),
            says(
                "<edit_project>",
                "In the list: puts a project into a group, or renames a group.",
            ),
            says("<remove_project>", "In the list: removes only the group."),
        ],
        &[
            says(
                "<next_project/previous_project>",
                "The next one, or the one before.",
            ),
            says_only(
                Only::WithDefaults(NEAR_PROJECTS),
                "ctrl+↑ ↓",
                "The same. On macOS, Mission Control and App Exposé take them. Free \
                 them in System Settings, Keyboard, Keyboard Shortcuts, Mission Control. \
                 <next_project/previous_project> always work.",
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
            "<approve> approve",
            "Accepts every reason. Its branch is then pushed, never merged.",
            Hue::Green,
        ),
        colored(
            "<reject> reject",
            "Says what is wrong. The task stays.",
            Hue::Red,
        ),
        colored("<fix> fix", "The agent fixes what is wrong.", Hue::Blue),
        colored(
            "<resume> resume",
            "The agent goes on and remembers.",
            Hue::Blue,
        ),
        colored(
            "<retry> retry",
            "It starts over, on the same files.",
            Hue::Blue,
        ),
        colored(
            "<recheck> recheck",
            "Gates only, also on your commits.",
            Hue::Blue,
        ),
        colored(
            "<change> change",
            "Its priority and earlier tasks.",
            Hue::Blue,
        ),
        colored(
            "<prompt> edit, add",
            "What it or its next retry is told.",
            Hue::Blue,
        ),
        colored("<stop> stop", "Stops a run, or a planned resume.", Hue::Red),
        colored(
            "<drop> drop",
            "Ends it. Keeps its branch and logs.",
            Hue::Red,
        ),
        says("<asked>", "What every run was asked and told."),
        says("<other_output>", "Shows the other output of a log."),
    ]],
};

const TALKING: Page = Page {
    title: "Talking to the agent",
    address: "terminal-ui/talking.md",
    groups: &[
        &[
            says("<talk.talk>", "Opens it (board: <talk_to_task>), or types."),
            says(
                "ctrl+g",
                "Stops typing, so nook has the keys. Until then the agent gets \
                         them all.",
            ),
            says("<talk.other_part>", "Shows the changes, or goes back."),
            says("<decided>", "Marks it as decided, for yourself."),
            says(
                "<finish>",
                "Ends the conversation. Then the gates run, and if they pass, \
                         a PR opens. If you said nothing and nothing changed, all \
                         is as before.",
            ),
            says("<talk.back>", "Only leaves. The agent goes on."),
        ],
        &[
            colored("⠹ working", "The agent is busy.", Hue::Mauve),
            says("? undecided", "The agent is quiet: your turn."),
            colored("✓ decided", "You pressed <decided>.", Hue::Green),
        ],
    ],
};

const LEAD: Page = Page {
    title: "Talking to the lead",
    address: "terminal-ui/lead.md",
    groups: &[
        &[
            colored("◆ lead", "An agent that belongs to no task.", Hue::Mauve),
            says("<projects.talk>", "In the list: talks to it."),
            says(
                "<talk_to_project>, <talk_to_group>",
                "On the board: project, group.",
            ),
        ],
        &[
            says("ctrl+g", "Stops typing to the lead."),
            says("<lead.other_part>", "Shows the notes, or goes back."),
            says("<clear>", "Clears the conversation."),
            says("<lead.back>", "Only leaves. The lead goes on."),
        ],
        &[
            colored("▸", "It works.", Hue::Blue),
            colored("●", "It answered, or asks you.", Hue::Mauve),
            colored("◇", "It waits, with nothing new.", Hue::Dim),
            says(
                "a task",
                "Ask for one, and it is queued. The lead changes nothing itself.",
            ),
        ],
    ],
};

const GITHUB: Page = Page {
    title: "GitHub",
    address: "terminal-ui/pull-requests.md",
    groups: &[&[
        says("PR", "Nook pushes a task that passed, and opens one."),
        says("<pull_request>", "Does so by hand, once you confirm."),
        says("<page>", "Opens the PR or issue on GitHub."),
        says("<number>", "Shows it here. Or click its #40."),
        says(
            "review",
            "If it asks for changes, or a check fails, the task needs you. \
                 <details.fix> lets the agent fix it, <details.talk> talks to it.",
        ),
        says("<recheck>", "Runs its failed checks there again."),
        says("<merge>", "Merges it, once you confirm."),
        says("<close_pull_request>", "Only closes it. The task stays."),
        says("#40", "A number of GitHub. Task 18 is one of nook."),
    ]],
};

const ISSUES: Page = Page {
    title: "Issues",
    address: "terminal-ui/issues.md",
    groups: &[
        &[
            says("issue", "<new>, ctrl+t lists the open issues."),
            says("<issue_from_note>", "Opens an issue from a note."),
        ],
        &[
            says("sync #7", "Nook made the task: #7 has the label."),
            says(
                "issue:",
                "What changed there since the task started, such as closed.",
            ),
            says("<waiting_issues>", "Lists the issues that wait for you."),
            says("a", "Agrees to the text that you read."),
            says("<read_issues>", "Reads the issues with the label now."),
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
            says("<menu>", "Lists what you can do here."),
            says("<help>", "Explains the words and marks."),
            says("<open>", "Opens what is chosen."),
            says("<usage>", "How much of your plan is used."),
            says("<back> esc", "Goes one step back."),
            says(
                "ctrl+c x2",
                "Leaves nook. On the board, <board.leave> <board.leave> too.",
            ),
        ],
        &[
            says_only(
                Only::WithDefaults(STEPS),
                "<left> <down> <up> <right>",
                "Move, like the arrows.",
            ),
            says_only(
                Only::WithOthers(STEPS),
                "<left> <down> <up> <right>",
                "Move.",
            ),
            says("<first/last>", "Go to the first, and to the last."),
            says("<half_down/half_up>", "Moves further down, or up."),
            says("0-9", "On the board: 1 8 goes to task 18."),
            says(
                "<find> <next_match> <previous_match>",
                "Finds. Then goes on, or back.",
            ),
            says("<command>", "Takes a command, such as :new."),
            says("✕", "Closes. You can click the rest too."),
        ],
    ],
};

impl Topic {
    /// From top to bottom in the list.
    pub(crate) const ALL: [Self; 12] = [
        Self::Columns,
        Self::Projects,
        Self::Groups,
        Self::Card,
        Self::Gates,
        Self::Decisions,
        Self::Talking,
        Self::Lead,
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
            Self::Lead => &LEAD,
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
        self.help = Some(if self.lead.is_some() {
            Topic::Lead
        } else if self.list_has_keys() {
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
        // The key that opened it closes it too, unless it does something else here.
        let has_opened = has(&self.keys(), KeyAction::Help, key);
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            if has_opened {
                self.help = None;
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.help = None,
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
            _ if has_opened => self.help = None,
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
mod tests;
