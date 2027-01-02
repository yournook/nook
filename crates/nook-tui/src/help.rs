use nook_words::say;

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then, Want};
use crate::console::Whom;
use crate::input::letter_hint;
use crate::keys::has;
use crate::terminal::Keyboard;
use crate::theme::Hue;
use nook_client::ui_settings::{KeyAction, Keys};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// On GitHub until the website has pages of its own.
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
    Terminal,
    GitHub,
    Issues,
    Agents,
    Keys,
}

/// A key that can be changed is in both as [`fill`](crate::keys::fill) takes it.
pub(crate) struct Meaning {
    pub(crate) term: &'static str,
    pub(crate) text: &'static str,
    pub(crate) hue: Hue,
    only: Only,
}

#[derive(Clone, Copy)]
enum Only {
    Always,
    WithExactKeys,
    WithDefaults(&'static [KeyAction]),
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

/// An empty row separates two groups. All of it has to fit into a terminal of 80 columns and 24
/// rows, in every language.
pub(crate) type Groups = Vec<Vec<Meaning>>;

fn says(term: &'static str, text: &'static str) -> Meaning {
    colored(term, text, Hue::Yellow)
}

fn colored(term: &'static str, text: &'static str, hue: Hue) -> Meaning {
    Meaning {
        term,
        text,
        hue,
        only: Only::Always,
    }
}

fn says_only(only: Only, term: &'static str, text: &'static str) -> Meaning {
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

fn columns() -> Groups {
    vec![
        vec![
            colored(
                say!("Queued"),
                say!("Waits for a slot or other tasks."),
                Hue::Dim,
            ),
            colored(
                say!("Working"),
                say!("It runs. \"quiet 4m\": no output."),
                Hue::Blue,
            ),
            says(
                say!("Needs you"),
                say!("Waits for you to decide or answer."),
            ),
            colored(
                say!("Ready"),
                say!("Passed. Its pull request is left."),
                Hue::Green,
            ),
            colored(
                say!("4 of 4"),
                say!("Slots in use, of all slots."),
                Hue::Dim,
            ),
            colored(
                say!("Before", as "beside the chosen task"),
                say!("The chosen task needs this one."),
                Hue::Blue,
            ),
            colored(
                say!("After", as "beside the chosen task"),
                say!("This one needs the chosen task."),
                Hue::Blue,
            ),
        ],
        vec![
            says("<next_needing>", say!("The next task that needs you.")),
            says("<previous_needing>", say!("The one before.")),
            says("<closed>", say!("Merged, cleaned, or dropped tasks.")),
            says("<new>", say!("Starts a new task.")),
            says("claude -", say!("The usage of your plan is unknown.")),
        ],
    ]
}

fn projects() -> Groups {
    vec![
        vec![
            says("? ▸ · ✓", say!("Need you, at work, waiting, ready.")),
            says("●", say!("Needs you, and you have not looked.")),
            says("+2", say!("Tasks that need you elsewhere.")),
            colored("!", say!("No connection. The numbers are old."), Hue::Red),
            colored(
                "■",
                say!("Stopped. <stop_project> starts it again."),
                Hue::Yellow,
            ),
        ],
        vec![
            says(
                "<projects> <switch_list>",
                say!("Goes to the list or back, hides it."),
            ),
            says("1-9", say!("In the list: goes to that number.")),
            says_only(
                Only::WithExactKeys,
                "ctrl+1-9",
                say!("The same, also from the board."),
            ),
            says("<projects.talk>", say!("In the list: talks to its lead.")),
            says("<add_project> +", say!("In the list: adds a repository.")),
            says("<edit_project>", say!("In the list: its name, its group.")),
            says("<stop_project>", say!("In the list: stops or starts it.")),
            says(
                "<remove_project>",
                say!("Removes it there. Deletes nothing."),
            ),
        ],
    ]
}

fn groups() -> Groups {
    vec![
        vec![
            says(say!("Group"), say!("Has a board with all their tasks.")),
            says("11", say!("The first project of group 1.")),
            says("<fold> ▾ ▸", say!("In the list: hides or shows them.")),
            says(
                "<edit_project>",
                say!("In the list: puts a project into a group, or renames a group."),
            ),
            says(
                "<remove_project>",
                say!("In the list: removes only the group."),
            ),
        ],
        vec![
            says(
                "<next_project/previous_project>",
                say!("The next one, or the one before."),
            ),
            says_only(
                Only::WithDefaults(NEAR_PROJECTS),
                "ctrl+↑ ↓",
                say!(
                    "The same. On macOS, Mission Control and App Exposé take them. Free \
                 them in System Settings, Keyboard, Keyboard Shortcuts, Mission Control. \
                 <next_project/previous_project> always work."
                ),
            ),
        ],
    ]
}

fn card() -> Groups {
    vec![
        vec![
            says(
                say!("Agent", as "a step of a task"),
                say!("It works on a branch of its own."),
            ),
            says(
                say!("Gates", as "a step of a task"),
                say!("Your commands judge the change."),
            ),
            says(
                say!("You", as "the step of the person"),
                say!("You decide, if something was found."),
            ),
            says(say!("PR"), say!("✓ once it can be merged now.")),
        ],
        vec![
            colored("⠹ ▸", say!("Runs now; it turns if nook runs it"), Hue::Blue),
            says("?", say!("Waits for you")),
            colored("✓", say!("Done"), Hue::Green),
            colored("✗ !", say!("Did not pass, or had an error"), Hue::Red),
            colored("· -", say!("Not yet, or not needed"), Hue::Dim),
            colored("·", say!("No merge: a rule, or other commits"), Hue::Yellow),
        ],
        vec![
            says("▌ ▸", say!("In front of a row: it is chosen.")),
            says("↑ ↓ …", say!("There is more than fits.")),
        ],
    ]
}

fn gates() -> Groups {
    vec![
        vec![
            says(
                say!("Gate"),
                say!("A command in nook.toml that judges a change, such as the tests."),
            ),
            says("on_fail", say!("What happens if it does not pass.")),
            says("\"fail\"", say!("The task is Failed.")),
            says(
                "\"review\"",
                say!("You judge the result. It runs after the other gates passed."),
            ),
            says(
                "exclusive",
                say!("With true, it waits while another such gate runs, in any project."),
            ),
            says(
                say!("No gate", as "in the help"),
                say!("Nothing was checked: you decide."),
            ),
        ],
        vec![says(
            say!("Settings"),
            say!(
                "~/.nook/nook.toml is for every project. A project with gates of \
                         its own uses only those."
            ),
        )],
    ]
}

fn decisions() -> Groups {
    vec![vec![
        says("● ○", say!("A reason not seen yet, a seen one.")),
        colored(
            say!("<approve> Approve"),
            say!("Accepts every reason. Its branch is then pushed, never merged."),
            Hue::Green,
        ),
        colored(
            say!("<reject> Reject"),
            say!("Says what is wrong. The task stays."),
            Hue::Red,
        ),
        colored(
            say!("<fix> Fix"),
            say!("The agent fixes what is wrong."),
            Hue::Blue,
        ),
        colored(
            say!("<resume> Resume"),
            say!("The agent goes on and remembers."),
            Hue::Blue,
        ),
        colored(
            say!("<retry> Retry"),
            say!("It starts over, on the same files."),
            Hue::Blue,
        ),
        colored(
            say!("<recheck> Recheck"),
            say!("Gates only, also on your commits."),
            Hue::Blue,
        ),
        colored(
            say!("<change> Change"),
            say!("Its priority and earlier tasks."),
            Hue::Blue,
        ),
        colored(
            say!("<prompt> Edit, add"),
            say!("What it or its next retry is told."),
            Hue::Blue,
        ),
        colored(
            say!("<stop> Stop"),
            say!("Stops a run, or a planned resume."),
            Hue::Red,
        ),
        colored(
            say!("<drop> Drop"),
            say!("Ends it. Keeps its branch and logs."),
            Hue::Red,
        ),
        says("<asked>", say!("What every run was asked and told.")),
        says("<other_output>", say!("Shows the other output of a log.")),
    ]]
}

fn talking() -> Groups {
    vec![
        vec![
            says(
                "<talk.talk>",
                say!("Opens it (board: <talk_to_task>), or types."),
            ),
            says(
                "ctrl+g",
                say!(
                    "Stops typing, so nook has the keys. Until then the agent gets \
                         them all."
                ),
            ),
            says(
                "<talk.other_part>",
                say!("Shows the changes, or goes back."),
            ),
            says("<decided>", say!("Marks it as decided, for yourself.")),
            says(
                "<finish>",
                say!(
                    "Ends the conversation. Then the gates run, and if they pass, \
                         a PR opens. If you said nothing and nothing changed, all \
                         is as before."
                ),
            ),
            says("<talk.back>", say!("Only leaves. The agent goes on.")),
        ],
        vec![
            colored(say!("⠹ Working"), say!("The agent is busy."), Hue::Mauve),
            says(say!("? Undecided"), say!("The agent is quiet: your turn.")),
            colored(
                say!("✓ Decided"),
                say!("You pressed <decided>."),
                Hue::Green,
            ),
        ],
    ]
}

fn lead() -> Groups {
    vec![
        vec![
            colored(
                say!("◆ Lead"),
                say!("An agent that belongs to no task."),
                Hue::Mauve,
            ),
            says("<projects.talk>", say!("In the list: talks to it.")),
            says("<talk_to_project>", say!("On the board: the same.")),
            says("<talk_to_group>", say!("On the board: that of the group.")),
        ],
        vec![
            says("ctrl+g", say!("Stops typing to the lead.")),
            says("<clear>", say!("Clears the conversation.")),
            says("<lead.back>", say!("Only leaves. The lead goes on.")),
        ],
        vec![
            says(
                say!("Its rights"),
                say!(
                    "It may do what you may, in the project itself, or in all those of the group."
                ),
            ),
            says(
                say!("A task"),
                say!("Ask for one: it runs nook, as you do."),
            ),
        ],
    ]
}

fn terminal() -> Groups {
    vec![
        vec![
            says(
                "<terminal_of_task>",
                say!("Your shell, with the task's files."),
            ),
            says("<terminal_of_project>", say!("The same in the clone.")),
            says(
                "<details.terminal>",
                say!("In the details: that of the task."),
            ),
            colored(
                ">",
                say!("In the list: one is open in the clone."),
                Hue::Blue,
            ),
        ],
        vec![
            says("ctrl+g", say!("Stops typing into the terminal.")),
            says("<terminal.back>", say!("Only leaves. What runs goes on.")),
            says(
                "<close_terminal>",
                say!("Closes it, and ends what runs in it."),
            ),
        ],
        vec![
            says(
                say!("Commits"),
                say!("Count as yours. <details.recheck> runs the gates."),
            ),
            says(say!("An agent"), say!("Can never open or read it.")),
        ],
    ]
}

fn github() -> Groups {
    vec![vec![
        says(
            say!("PR"),
            say!("nook pushes a task that passed, and opens one."),
        ),
        says("<pull_request>", say!("Does so by hand, once you confirm.")),
        says("<page>", say!("Opens the PR or issue on GitHub.")),
        says(
            say!("Review"),
            say!(
                "If it asks for changes, or a check fails, the task needs you. \
                 <details.fix> lets the agent fix it, <details.talk> talks to it."
            ),
        ),
        says("<recheck>", say!("Runs its failed checks there again.")),
        says("<merge>", say!("Merges it, once you confirm.")),
        says(
            "<hold_merge>",
            say!("Keeps nook from merging it by itself, or lets it again."),
        ),
        says(
            "<close_pull_request>",
            say!("Only closes it. The task stays."),
        ),
        says("<update_base>", say!("Updates the base branch here.")),
        says("#40", say!("A number of GitHub, not of a task.")),
    ]]
}

fn issues() -> Groups {
    vec![
        vec![
            says(say!("Issue"), say!("<new>, ctrl+t lists the open issues.")),
            says("<issue_from_note>", say!("Opens an issue from a note.")),
        ],
        vec![
            says(
                say!("Sync #7"),
                say!("nook made the task: #7 has the label."),
            ),
            says(
                say!("Issue:"),
                say!("What changed there since the task started, such as closed."),
            ),
            says(
                "<waiting_issues>",
                say!("Lists the issues that wait for you."),
            ),
            says("a", say!("Agrees to the text that you read.")),
            says(
                "<read_issues>",
                say!("Reads the issues with the label now."),
            ),
        ],
    ]
}

fn agents() -> Groups {
    vec![
        vec![
            says(
                say!("Agent"),
                say!("A command with a name in nook.toml, such as claude."),
            ),
            says(
                say!("First one"),
                say!("Is used unless you choose another."),
            ),
            says(
                say!("Run 2"),
                say!("The task went back to an agent or to the gates."),
            ),
            says(
                say!("Note"),
                say!(
                    "The agent has to tell you something. The task goes on once you \
                         approve it."
                ),
            ),
        ],
        vec![
            says(
                "{task}",
                say!("Stands for what you write, in the prompt there."),
            ),
            says(
                "{prompt}",
                say!("Stands for the whole text, in the arguments there."),
            ),
            says(say!("To talk"), say!("An agent needs interactive_args.")),
        ],
    ]
}

fn keys() -> Groups {
    vec![
        vec![
            says("<menu>", say!("Lists what you can do here.")),
            says("<help>", say!("Explains the words and marks.")),
            says("<open>", say!("Opens what is chosen.")),
            says(
                "<usage> <update_nook> <settings>",
                say!("Your usage, updates, and settings."),
            ),
            says("<back> esc", say!("Goes one step back.")),
            says(
                "ctrl+c x2",
                say!("Leaves nook. On the board, <board.leave> <board.leave> too."),
            ),
        ],
        vec![
            says_only(
                Only::WithDefaults(STEPS),
                "<left> <down> <up> <right>",
                say!("Move, like the arrows."),
            ),
            says_only(
                Only::WithOthers(STEPS),
                "<left> <down> <up> <right>",
                say!("Move."),
            ),
            says("<first/last>", say!("Go to the first, and to the last.")),
            says("<half_down/half_up>", say!("Moves further down, or up.")),
            says("0-9", say!("On the board: 1 8 goes to task 18.")),
            says(
                "<find> <next_match> <previous_match>",
                say!("Finds. Then goes on, or back."),
            ),
            says("<command>", say!("Takes a command, such as :new.")),
            says("✕", say!("Closes. You can click the rest too.")),
        ],
    ]
}

impl Topic {
    /// From top to bottom in the list.
    pub(crate) const ALL: [Self; 13] = [
        Self::Columns,
        Self::Projects,
        Self::Groups,
        Self::Card,
        Self::Gates,
        Self::Decisions,
        Self::Talking,
        Self::Lead,
        Self::Terminal,
        Self::GitHub,
        Self::Issues,
        Self::Agents,
        Self::Keys,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Columns => say!("The columns"),
            Self::Projects => say!("The projects"),
            Self::Groups => say!("Groups of projects"),
            Self::Card => say!("The line of a task"),
            Self::Gates => say!("Gates"),
            Self::Decisions => say!("Approve, reject, drop"),
            Self::Talking => say!("Talking to the agent"),
            Self::Lead => say!("Talking to the lead"),
            Self::Terminal => say!("Your terminal"),
            Self::GitHub => say!("GitHub"),
            Self::Issues => say!("Issues"),
            Self::Agents => say!("Agents"),
            Self::Keys => say!("Keys"),
        }
    }

    /// The page below [`DOCS`] that has more about it, with the heading of the part that is about
    /// it, as GitHub links to it.
    fn address(self) -> &'static str {
        match self {
            Self::Columns => "terminal-ui/board.md",
            Self::Projects => "terminal-ui/projects.md",
            Self::Groups => "terminal-ui/groups.md",
            Self::Card => "terminal-ui/board.md#the-marks-on-a-card",
            Self::Gates => "terminal-ui/gates.md",
            Self::Decisions => "terminal-ui/actions.md",
            Self::Talking => "terminal-ui/talking.md",
            Self::Lead => "terminal-ui/lead.md",
            Self::Terminal => "terminal-ui/terminal.md",
            Self::GitHub => "terminal-ui/pull-requests.md",
            Self::Issues => "terminal-ui/issues.md",
            Self::Agents => "terminal-ui/agents.md",
            Self::Keys => "terminal-ui.md#keys-outside-a-text-field",
        }
    }

    pub(crate) fn groups(self) -> Groups {
        match self {
            Self::Columns => columns(),
            Self::Projects => projects(),
            Self::Groups => groups(),
            Self::Card => card(),
            Self::Gates => gates(),
            Self::Decisions => decisions(),
            Self::Talking => talking(),
            Self::Lead => lead(),
            Self::Terminal => terminal(),
            Self::GitHub => github(),
            Self::Issues => issues(),
            Self::Agents => agents(),
            Self::Keys => keys(),
        }
    }

    pub(crate) fn url(self) -> String {
        format!("{DOCS}{}", self.address())
    }

    pub(crate) fn step(self, steps: isize) -> Self {
        let last = Self::ALL.len().cast_signed();
        let at = Self::ALL.iter().position(|&topic| topic == self);
        let at = at.unwrap_or(0).cast_signed() + steps;
        Self::ALL[at.rem_euclid(last).cast_unsigned()]
    }
}

impl App {
    pub(crate) fn open_help(&mut self) {
        self.help = Some(if let Some(console) = &self.console {
            match console.whom {
                Whom::Lead(_) => Topic::Lead,
                Whom::Shell(_) => Topic::Terminal,
            }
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
                self.bottom = Bottom::Wrong(letter_hint().to_owned());
            }
            _ => {}
        }
    }

    pub(crate) fn read_more(&mut self, topic: Topic) {
        self.bottom = Bottom::done(say!("Opening the page in the browser."));
        self.asks.push(Ask {
            want: Want::Open(topic.url()),
            then: Then::Tried,
        });
    }
}

#[cfg(test)]
mod tests;
