//! What one `nook.toml` says, and how two of them become a [`Config`].

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use nook_shell::Rules;
use toml::Table;

use super::reader::{Reader, RetrySettings};
use super::{
    Agent, Clipboard, Config, ConfigFile, Gate, IssueLabels, IssueWriting, Notify, Protect,
    RiskRule, Screen, Teardown, Worktree, file_issue, invalid,
};
use crate::Error;
use crate::update::Update;

const DEFAULT_MAX_PARALLEL: NonZeroUsize = NonZeroUsize::new(3).unwrap();
/// A build of Nook made 4.3 GB, and that of every other kind of project less than 0.3 GB, see
/// section 17 of `docs/platform-behavior.md`.
const DEFAULT_MIN_FREE_DISK: u64 = 5_000_000_000;
const DEFAULT_SETUP_TIMEOUT: Duration = Duration::from_mins(10);
/// Shorter than that of the setup, because the project is locked meanwhile.
const DEFAULT_TEARDOWN_TIMEOUT: Duration = Duration::from_mins(2);

/// The validated contents of one `nook.toml`. A setting that the file leaves
/// out is `None` or empty, so that the other file can give it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub(super) max_parallel: Option<NonZeroUsize>,
    pub(super) max_parallel_total: Option<NonZeroUsize>,
    pub(super) max_in_review: Option<NonZeroUsize>,
    pub(super) min_free_disk: Option<u64>,
    pub(super) wait_for_memory: Option<bool>,
    pub(super) agents: Vec<Agent>,
    pub(super) gates: Vec<Gate>,
    pub(super) protect: Vec<Protect>,
    pub(super) forbid: Rules,
    pub(super) risk: Vec<RiskRule>,
    pub(super) auto_pull_request: Option<bool>,
    pub(super) github_issues: IssueSettings,
    pub(super) retry: RetrySettings,
    pub(super) worktree: WorktreeSettings,
    pub(super) env: BTreeMap<String, String>,
    /// How the terminal UI notifies the user. It is about the person and not about a
    /// project, so it is not part of a [`Config`].
    pub notify: Notify,
    /// What the terminal UI does with the clipboard. Like [`Self::notify`], it is about
    /// the person.
    pub clipboard: Clipboard,
    /// How the terminal UI draws. Like [`Self::notify`], it is about the person.
    pub screen: Screen,
    /// Whether nook asks for a newer version. Like [`Self::notify`], it is about the person.
    pub update: Update,
}

/// The `[github.issues]` section of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct IssueSettings {
    pub(super) sync: Option<bool>,
    pub(super) label: Option<String>,
    pub(super) urgent_label: Option<String>,
    pub(super) low_label: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) write: Option<bool>,
    pub(super) write_labels: Option<bool>,
}

/// The `[worktree]` section of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct WorktreeSettings {
    pub(super) base: Option<String>,
    pub(super) setup: Option<String>,
    pub(super) setup_timeout: Option<Duration>,
    pub(super) teardown: Option<String>,
    pub(super) teardown_timeout: Option<Duration>,
    pub(super) copy: Option<Vec<PathBuf>>,
    pub(super) shared: Option<Vec<PathBuf>>,
    pub(super) reclaim: Option<Vec<PathBuf>>,
    pub(super) take_in_base: Option<bool>,
}

impl Settings {
    /// Parses and validates `text`, the contents of `file`.
    ///
    /// Every problem found is reported, not just the first.
    ///
    /// # Errors
    ///
    /// Fails if the text is not valid TOML or has a setting that is not valid. The error
    /// names every problem.
    pub fn parse(file: ConfigFile, text: &str) -> Result<Self, Error> {
        let root: Table = text
            .parse()
            .map_err(|error: toml::de::Error| file_issue(file, &error.to_string()))?;
        let mut reader = Reader::new(file);
        let settings = reader.settings(&root);
        if reader.issues.is_empty() {
            Ok(settings)
        } else {
            Err(invalid(file, &reader.issues))
        }
    }

    /// Whether a task can run and be checked with these settings alone.
    #[must_use]
    pub(crate) fn has_agent_and_gate(&self) -> bool {
        !self.agents.is_empty() && !self.gates.is_empty()
    }
}

impl Config {
    /// Merges the settings for every project with those of one project, and
    /// fills in the defaults. Where both say something, `project` wins:
    ///
    /// - Single values and the keys of `[worktree]`, `[github.issues]`, `[retry]`, and
    ///   `[env]` are taken one by one.
    /// - An agent of `project` replaces the one with the same name. The agents
    ///   of `project` come first, so its first one is the default.
    /// - The gates are those of `project` if it has any, and otherwise those of
    ///   `home`, so that one file shows which gates run.
    /// - The rules for protected files, for forbidden commands, and for the risk of
    ///   both apply, so that a project cannot turn off those of `home`. Only `home`
    ///   says which commands are not forbidden by default.
    /// - Only `home` limits the tasks of all projects together, and says how much room the
    ///   machine has to have. Of two limits for the tasks in Needs review, the lower one
    ///   counts, so that a project cannot raise that of `home`.
    /// - Nook opens pull requests on its own only if neither file turns that off, so
    ///   that a project cannot turn it on against `home`.
    /// - Nook writes to issues, and sets labels there, only if a file turns that on and
    ///   neither turns it off, for the same reason.
    #[must_use]
    pub fn merge(home: Settings, project: Settings) -> Self {
        let mut agents = project.agents;
        for agent in home.agents {
            if agents.iter().all(|other| other.name != agent.name) {
                agents.push(agent);
            }
        }
        let gates = if project.gates.is_empty() {
            home.gates
        } else {
            project.gates
        };
        let mut protect_rules = home.protect;
        protect_rules.extend(project.protect);
        let mut forbid = home.forbid;
        forbid.own.extend(project.forbid.own);
        let mut risk_rules = home.risk;
        risk_rules.extend(project.risk);
        let mut env = home.env;
        env.extend(project.env);
        let (issues, issues_of_home) = (project.github_issues, home.github_issues);
        let task_label = issues.label.or(issues_of_home.label);
        let urgent_label = issues.urgent_label.or(issues_of_home.urgent_label);
        let low_label = issues.low_label.or(issues_of_home.low_label);
        let default_labels = IssueLabels::default();
        let is_on = |ours: Option<bool>, theirs: Option<bool>| {
            ours.or(theirs) == Some(true) && theirs != Some(false)
        };
        let issue_writing = if !is_on(issues.write, issues_of_home.write) {
            IssueWriting::Off
        } else if is_on(issues.write_labels, issues_of_home.write_labels) {
            IssueWriting::CommentAndLabels
        } else {
            IssueWriting::Comment
        };
        let (ours, theirs) = (project.worktree, home.worktree);
        Self {
            max_parallel: project
                .max_parallel
                .or(home.max_parallel)
                .unwrap_or(DEFAULT_MAX_PARALLEL),
            max_parallel_total: home.max_parallel_total,
            max_in_review: { home.max_in_review.into_iter() }
                .chain(project.max_in_review)
                .min(),
            min_free_disk: home.min_free_disk.unwrap_or(DEFAULT_MIN_FREE_DISK),
            wait_for_memory: home.wait_for_memory.unwrap_or(true),
            agents,
            gates,
            protect: protect_rules,
            forbid,
            risk: risk_rules,
            auto_pull_request: project.auto_pull_request.unwrap_or(true)
                && home.auto_pull_request.unwrap_or(true),
            issue_labels: IssueLabels {
                task: task_label.unwrap_or(default_labels.task),
                urgent: urgent_label.unwrap_or(default_labels.urgent),
                low: low_label.unwrap_or(default_labels.low),
            },
            issue_agent: issues.agent.or(issues_of_home.agent),
            reads_issues: issues.sync.or(issues_of_home.sync).unwrap_or(false),
            retry: project.retry.or(home.retry),
            issue_writing,
            worktree: Worktree {
                base: ours.base.or(theirs.base),
                setup: ours.setup.or(theirs.setup),
                setup_timeout: ours
                    .setup_timeout
                    .or(theirs.setup_timeout)
                    .unwrap_or(DEFAULT_SETUP_TIMEOUT),
                copy: ours.copy.or(theirs.copy).unwrap_or_default(),
                shared: ours.shared.or(theirs.shared).unwrap_or_default(),
            },
            teardown: ours.teardown.or(theirs.teardown).map(|command| Teardown {
                command,
                timeout: ours
                    .teardown_timeout
                    .or(theirs.teardown_timeout)
                    .unwrap_or(DEFAULT_TEARDOWN_TIMEOUT),
            }),
            reclaim: ours.reclaim.or(theirs.reclaim).unwrap_or_default(),
            take_in_base: ours.take_in_base.or(theirs.take_in_base).unwrap_or(true),
            env,
        }
    }
}
