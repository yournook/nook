//! The base branch here and on GitHub, and which of the two counts.
//!
//! What GitHub has counts wherever the branch here is a part of it. A branch here with commits of
//! its own counts itself, because nobody has pushed them yet.

use std::fmt;
use std::time::SystemTime;

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::task::TaskId;
use crate::text::shell_word;

/// The base branch of the next task, as far as nook knows. It asks nobody for this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseStatus {
    pub branch: String,
    /// The last commit here.
    pub here: String,
    /// `None` if GitHub has not named a commit of it yet, or if nook does not ask there.
    pub on_github: Option<OnGitHub>,
    /// Which `nook.toml` counts for the next task. `None` if the one here says the same as that of
    /// GitHub, or if nook does not know what GitHub has.
    pub settings: Option<SettingsFrom>,
    /// What an update of the branch here left behind, until it is put back.
    #[serde(default)]
    pub unfinished: Option<Left>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnGitHub {
    pub commit: String,
    /// When GitHub named it last.
    #[serde(rename = "asked_at_ms", with = "unix_millis")]
    pub asked_at: SystemTime,
    /// How many commits the branch here has that GitHub does not have.
    pub ahead: u32,
    /// How many commits GitHub has that the branch here does not have.
    pub behind: u32,
}

impl BaseStatus {
    /// `None` if there is nothing newer on GitHub. It is as old as
    /// [`asked_at`](OnGitHub::asked_at).
    #[must_use]
    pub fn behind(&self) -> Option<String> {
        let OnGitHub { ahead, behind, .. } = *self.on_github.as_ref()?;
        let branch = &self.branch;
        match (ahead, behind) {
            (_, 0) => None,
            (0, _) => Some(say!(
                one "{branch} is {count} commit behind GitHub",
                many "{branch} is {count} commits behind GitHub",
                count = behind,
                branch
            )),
            _ => Some(say!(
                "{branch} and GitHub have diverged: {ahead} here, {behind} there",
                branch,
                ahead,
                behind
            )),
        }
    }

    /// That an update was cut off, and not everything is as before.
    #[must_use]
    pub fn unfinished(&self) -> Option<String> {
        let files = self.unfinished.as_ref()?.files.len();
        Some(say!(
            one "An update of {branch} did not finish, and {count} file is not as before",
            many "An update of {branch} did not finish, and {count} files are not as before",
            count = files,
            branch = self.branch
        ))
    }

    /// Whether `Update main` can move the branch here, or finish an earlier update.
    #[must_use]
    pub fn can_update(&self) -> bool {
        self.unfinished.is_some() || { self.on_github.as_ref() }
            .is_some_and(|it| it.ahead == 0 && it.behind > 0)
    }

    /// The name of the action.
    #[must_use]
    pub fn update(&self) -> String {
        say!("Update {branch}", branch = self.branch)
    }
}

/// Where the `nook.toml` of a run is from, if it does not say the same here and on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum SettingsFrom {
    #[serde(rename = "github")]
    GitHub {
        branch: String,
        /// How many commits the branch here does not have.
        newer: u32,
    },
    Here {
        branch: String,
        /// How many commits GitHub does not have.
        own: u32,
    },
}

impl fmt::Display for SettingsFrom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Self::GitHub { branch, newer } => say!(
                one "nook.toml counts as in {branch} on GitHub, which is {count} commit newer than here",
                many "nook.toml counts as in {branch} on GitHub, which is {count} commits newer than here",
                count = *newer,
                branch
            ),
            Self::Here { branch, own } => say!(
                one "nook.toml counts as in {branch} here, which has {count} commit that nook has not seen on GitHub",
                many "nook.toml counts as in {branch} here, which has {count} commits that nook has not seen on GitHub",
                count = *own,
                branch
            ),
        })
    }
}

/// Why the branch of a task starts where it does, for one that starts at the base branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedBase {
    pub branch: String,
    #[serde(flatten)]
    pub from: StartedFrom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum StartedFrom {
    #[serde(rename = "github")]
    GitHub {
        /// How many commits the branch here did not have.
        newer: u32,
        /// Whether GitHub named it for this start. Otherwise it did not answer, and the commit is
        /// the last one that it had named before.
        is_from_now: bool,
    },
    /// There is no such branch here.
    #[serde(rename = "only_on_github")]
    OnlyOnGitHub {
        /// As in [`GitHub`](Self::GitHub).
        is_from_now: bool,
    },
    Here {
        #[serde(flatten)]
        why: WhyHere,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum WhyHere {
    NoAnswer,
    OwnCommits {
        count: u32,
    },
    /// `origin` is elsewhere, or there is none.
    #[serde(rename = "not_on_github")]
    NotOnGitHub,
    /// GitHub has no branch of this name.
    NoBranch,
    /// With `take_in_base = false`.
    TurnedOff,
}

impl fmt::Display for StartedBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let branch = &self.branch;
        f.write_str(&match self.from {
            StartedFrom::GitHub {
                newer: 0,
                is_from_now: true,
            } => say!("Started at {branch}, which is the same on GitHub", branch),
            StartedFrom::GitHub {
                newer: 0,
                is_from_now: false,
            }
            | StartedFrom::Here {
                why: WhyHere::NoAnswer,
            } => {
                say!("Started at {branch} here: GitHub did not answer", branch)
            }
            StartedFrom::GitHub {
                newer,
                is_from_now: true,
            } => say!(
                one "Started at {branch} on GitHub, {count} commit newer than here",
                many "Started at {branch} on GitHub, {count} commits newer than here",
                count = newer,
                branch
            ),
            StartedFrom::GitHub {
                newer,
                is_from_now: false,
            } => say!(
                one "Started at {branch} as GitHub had it before, {count} commit newer than here: GitHub did not answer",
                many "Started at {branch} as GitHub had it before, {count} commits newer than here: GitHub did not answer",
                count = newer,
                branch
            ),
            StartedFrom::OnlyOnGitHub { is_from_now: true } => say!(
                "Started at {branch} on GitHub, because there is no such branch here",
                branch
            ),
            StartedFrom::OnlyOnGitHub { is_from_now: false } => say!(
                "Started at {branch} as GitHub had it before, because there is no such branch \
                 here: GitHub did not answer",
                branch
            ),
            StartedFrom::Here {
                why: WhyHere::OwnCommits { count },
            } => say!(
                one "Started at {branch} here, which has {count} commit that GitHub does not have",
                many "Started at {branch} here, which has {count} commits that GitHub does not have",
                count = count,
                branch
            ),
            StartedFrom::Here {
                why: WhyHere::NotOnGitHub,
            } => say!("Started at {branch} here: origin is not on GitHub", branch),
            StartedFrom::Here {
                why: WhyHere::NoBranch,
            } => say!("Started at {branch} here, because GitHub has no such branch", branch),
            StartedFrom::Here {
                why: WhyHere::TurnedOff,
            } => say!("Started at {branch} here, because take_in_base is off", branch),
        })
    }
}

/// The branch here is at the commit that GitHub has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseUpdated {
    pub branch: String,
    pub from: String,
    /// The same as `from` if there was nothing newer.
    pub to: String,
    pub commits: u32,
}

impl fmt::Display for BaseUpdated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let branch = &self.branch;
        if self.commits == 0 {
            return f.write_str(&say!("{branch} has everything that GitHub has", branch));
        }
        f.write_str(&say!(
            one "Updated {branch} with {count} commit",
            many "Updated {branch} with {count} commits",
            count = self.commits,
            branch
        ))
    }
}

/// The files that are not as they were before an update, which did not finish. nook could not put
/// them back, for example because somebody else has changed them since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub files: Vec<String>,
    /// A file with a command for each of them that puts it back. The copies are beside it.
    pub list: String,
    /// The one for the first file.
    pub command: String,
}

/// Why the branch here stays where it is. Nothing has changed then, also no file, unless something
/// is [`Left`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseRefusal {
    pub branch: String,
    #[serde(flatten)]
    pub why: WhyNotUpdated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum WhyNotUpdated {
    #[serde(rename = "not_on_github")]
    NotOnGitHub,
    /// GitHub has no branch of this name.
    NoBranch,
    NoAnswer {
        detail: String,
    },
    /// The address of `origin` or another Git setting that decides whom nook asks changed while
    /// somebody was at work who must not change it. The project is stopped for it.
    WhomNookAsks,
    OwnCommits {
        count: u32,
    },
    /// The person has changed these files, or has files there that Git does not track.
    InTheWay {
        files: Vec<String>,
    },
    /// The worktree of the task has the branch checked out.
    UsedByTask {
        task: TaskId,
    },
    /// What Git said, for example about a rebase that goes on.
    Git {
        said: String,
    },
    /// The disk of the `place` is too full.
    NoRoom {
        place: String,
        /// In bytes, as `free`.
        needed: u64,
        free: u64,
    },
    /// Git failed halfway.
    Unfinished {
        said: String,
        #[serde(flatten)]
        left: Left,
    },
    /// An earlier update left this, and nothing has changed since.
    EarlierUnfinished {
        #[serde(flatten)]
        left: Left,
    },
}

/// So many files are named.
const NAMED: usize = 3;

const MB: u64 = 1_000_000;

impl Left {
    fn named(&self) -> String {
        let more = if self.files.len() > NAMED {
            ", …"
        } else {
            ""
        };
        let named: Vec<_> = self.files.iter().take(NAMED).map(String::as_str).collect();
        named.join(", ") + more
    }
}

impl fmt::Display for BaseRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let branch = &self.branch;
        f.write_str(&match &self.why {
            WhyNotUpdated::NotOnGitHub => say!(
                "{branch} was not updated, because origin is not a repository on GitHub. \
                 Update it with git pull.",
                branch
            ),
            WhyNotUpdated::NoBranch => say!(
                "{branch} was not updated, because GitHub has no such branch. \
                 Push it with git push -u origin {word}.",
                branch,
                word = shell_word(branch)
            ),
            WhyNotUpdated::NoAnswer { detail } => say!(
                "{branch} was not updated, because GitHub did not answer: {detail}. \
                 Try it again when you are online.",
                branch,
                detail
            ),
            WhyNotUpdated::WhomNookAsks => say!(
                "{branch} was not updated, because while an agent or a lead worked, a Git setting \
                 of the repository changed that decides how nook reaches GitHub. Look at it with \
                 git config --local --list, and start the project again.",
                branch
            ),
            WhyNotUpdated::OwnCommits { count } => say!(
                one "{branch} was not updated, because it has {count} commit that GitHub does not have. \
                     Push it, or take in what GitHub has with git pull --rebase.",
                many "{branch} was not updated, because it has {count} commits that GitHub does not have. \
                      Push them, or take in what GitHub has with git pull --rebase.",
                count = *count,
                branch
            ),
            WhyNotUpdated::InTheWay { files } => {
                let named = files.iter().take(NAMED).map(String::as_str);
                let named = named.collect::<Vec<_>>().join(", ");
                match files.len().saturating_sub(NAMED) {
                    0 => say!(
                        "{branch} was not updated, because your changes are in the way: {files}. \
                         Commit them, or move them away.",
                        branch,
                        files = named
                    ),
                    more => say!(
                        "{branch} was not updated, because your changes are in the way: {files}, \
                         and {more} more. Commit them, or move them away.",
                        branch,
                        files = named,
                        more
                    ),
                }
            }
            WhyNotUpdated::UsedByTask { task } => say!(
                "{branch} was not updated, because task {task} has it checked out in its worktree. \
                 Check out another branch there.",
                branch,
                task
            ),
            WhyNotUpdated::Git { said } => {
                say!("{branch} was not updated, because Git refused it: {said}", branch, said)
            }
            WhyNotUpdated::NoRoom {
                place,
                needed,
                free,
            } => say!(
                "{branch} was not updated, because the disk of {place} has {free} MB free, and the \
                 update needs up to {needed} MB. Make room there, and try it again.",
                branch,
                place,
                free = free / MB,
                needed = needed.div_ceil(MB)
            ),
            WhyNotUpdated::Unfinished { said, left } => say!(
                "{branch} was not updated, because Git refused it: {said}. These files are not as \
                 before: {files}. {list} has a command for each that puts it back, such as \
                 {command}",
                branch,
                said,
                files = left.named(),
                list = left.list,
                command = left.command
            ),
            WhyNotUpdated::EarlierUnfinished { left } => say!(
                "{branch} was not updated, because an earlier update did not finish, and these \
                 files are not as before: {files}. Put them back or commit them, and try it again. \
                 {list} has a command for each that puts it back, such as {command}",
                branch,
                files = left.named(),
                list = left.list,
                command = left.command
            ),
        })
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{
        BaseRefusal, BaseStatus, BaseUpdated, Left, OnGitHub, SettingsFrom, WhyNotUpdated,
    };
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    /// `main` here, with so many commits of its own, and so many that it lacks.
    #[must_use]
    pub fn base(ahead: u32, behind: u32) -> BaseStatus {
        let branch = || "main".to_owned();
        let settings = match (ahead, behind) {
            (0, 0) => None,
            (0, newer) => Some(SettingsFrom::GitHub {
                branch: branch(),
                newer,
            }),
            (own, _) => Some(SettingsFrom::Here {
                branch: branch(),
                own,
            }),
        };
        BaseStatus {
            branch: branch(),
            here: "ba5e".to_owned(),
            on_github: Some(OnGitHub {
                commit: "ba5e2".to_owned(),
                asked_at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
                ahead,
                behind,
            }),
            settings,
            unfinished: None,
        }
    }

    #[must_use]
    pub fn left() -> Left {
        Left {
            files: ["a", "b", "c", "d"].map(str::to_owned).to_vec(),
            list: "/update/put-back.txt".to_owned(),
            command: "cp -p /update/copies/0 /clone/a".to_owned(),
        }
    }

    #[must_use]
    pub fn refusals() -> Vec<BaseRefusal> {
        let whys = [
            WhyNotUpdated::NotOnGitHub,
            WhyNotUpdated::NoBranch,
            WhyNotUpdated::NoAnswer {
                detail: "no answer after 30 seconds".to_owned(),
            },
            WhyNotUpdated::WhomNookAsks,
            WhyNotUpdated::OwnCommits { count: 2 },
            WhyNotUpdated::InTheWay {
                files: vec![".env".to_owned()],
            },
            WhyNotUpdated::UsedByTask {
                task: TaskId::new(7).unwrap(),
            },
            WhyNotUpdated::Git {
                said: "You have not concluded your merge".to_owned(),
            },
            WhyNotUpdated::NoRoom {
                place: "/clone".to_owned(),
                needed: 12_000_001,
                free: 3_999_999,
            },
            WhyNotUpdated::Unfinished {
                said: "external filter failed".to_owned(),
                left: left(),
            },
            WhyNotUpdated::EarlierUnfinished { left: left() },
        ];
        let refusal = |why| BaseRefusal {
            branch: "main".to_owned(),
            why,
        };
        whys.into_iter().map(refusal).collect()
    }

    #[must_use]
    pub fn all() -> Samples {
        let updated = Response::BaseUpdated(BaseUpdated {
            branch: "main".to_owned(),
            from: "ba5e".to_owned(),
            to: "ba5e2".to_owned(),
            commits: 3,
        });
        let here_only = BaseStatus {
            on_github: None,
            ..base(0, 0)
        };
        let unfinished = BaseStatus {
            unfinished: Some(left()),
            ..base(0, 3)
        };
        let statuses = [
            Some(base(0, 3)),
            Some(base(2, 0)),
            Some(here_only),
            Some(unfinished),
            None,
        ];
        let statuses = statuses.map(|base| Response::ProjectBase { base });
        let refused = refusals().into_iter().map(Response::BaseNotUpdated);
        Samples {
            requests: vec![Request::UpdateBase {
                project: "app".parse().unwrap(),
            }],
            responses: std::iter::once(updated)
                .chain(refused)
                .chain(statuses)
                .collect(),
            ..Samples::default()
        }
    }
}

#[cfg(test)]
mod tests;
