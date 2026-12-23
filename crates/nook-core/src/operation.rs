//! What an agent asks Nook before each of its operations.
//!
//! An agent whose kind has a [`Hook`] runs `nook hook` before each operation, which sends
//! [`Request::AskOperation`](crate::protocol::Request::AskOperation) to the daemon. Each run
//! of such an agent has a secret of its own in its environment. The secret alone says which
//! task asks, so no task can speak for another one, and it is worth nothing after the run.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
pub use nook_agent::{Answer, Hook, Operation, Refusal};

use crate::Error;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The variable with the secret of the run.
pub const SECRET: &str = "NOOK_HOOK_SECRET";

/// The variable with the data directory of the daemon to ask. The `[env]` of a project can
/// change `HOME`, so `nook hook` must not look there.
pub const DIR: &str = "NOOK_HOOK_DIR";

/// The runs of agents that can ask now.
#[derive(Debug)]
pub struct Hooks {
    dir: PathBuf,
    /// The program that the agents run, as it was when the daemon started: Linux gives no
    /// useful path anymore after an update has replaced it.
    program: Option<PathBuf>,
    runs: Mutex<HashMap<String, (ProjectName, TaskId)>>,
    refused: OnceLock<String>,
}

impl Hooks {
    /// No run yet. The agents will ask the daemon of `nook`.
    #[must_use]
    pub fn new(nook: &NookDir) -> Self {
        Self {
            dir: nook.root().to_owned(),
            program: std::env::current_exe().ok(),
            runs: Mutex::default(),
            refused: OnceLock::new(),
        }
    }

    /// Refuses every operation whose JSON contains `text` from now on. Only for tests.
    pub(crate) fn refuse(&self, text: String) {
        // Only the first text counts, and the daemon sets one.
        let _ = self.refused.set(text);
    }

    /// The absolute path of `nook`.
    pub(crate) fn program(&self) -> Result<&Path, Error> {
        let program = self.program.as_deref();
        program.ok_or_else(|| Error::other("could not find the nook executable"))
    }

    /// Lets the agent of the task `id` ask until the returned value is dropped.
    pub(crate) fn begin(&self, project: &ProjectName, id: TaskId) -> Result<Asking<'_>, Error> {
        let secret = new_secret()
            .map_err(|error| Error::failed("could not make a secret for the agent", error))?;
        self.runs().insert(secret.clone(), (project.clone(), id));
        Ok(Asking {
            hooks: self,
            secret,
        })
    }

    /// Answers the agent whose run has `secret`.
    ///
    /// # Errors
    ///
    /// Fails if no agent that runs now has this secret.
    pub fn ask(&self, secret: &str, operation: &Operation) -> Result<Answer, Error> {
        let run = self.runs().get(secret).cloned();
        let (project, id) =
            run.ok_or_else(|| Error::other("no agent that runs now has this secret"))?;
        tracing::debug!(project = project.as_str(), task = %id, "an agent asks");
        let Some(text) = self.refused.get() else {
            return Ok(Answer::Allow);
        };
        let operation = serde_json::to_string(operation)
            .map_err(|error| Error::failed("could not write the operation as JSON", error))?;
        if !operation.contains(text) {
            return Ok(Answer::Allow);
        }
        Ok(Answer::Refuse(Refusal {
            reason: format!("Nook refuses this for a test: {operation}"),
            instead: "Go on without it.".to_owned(),
        }))
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<String, (ProjectName, TaskId)>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A run whose agent can ask. Its secret ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Asking<'a> {
    hooks: &'a Hooks,
    secret: String,
}

impl Asking<'_> {
    /// What the agent needs in its environment.
    pub(crate) fn variables(&self) -> BTreeMap<String, String> {
        let dir = self.hooks.dir.display().to_string();
        BTreeMap::from([
            (SECRET.to_owned(), self.secret.clone()),
            (DIR.to_owned(), dir),
        ])
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.hooks.runs().remove(&self.secret);
    }
}

/// 32 random bytes of the system as text.
fn new_secret() -> std::io::Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(STANDARD.encode(bytes))
}
