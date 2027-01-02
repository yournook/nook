//! Getting the commits that one round needs from the remote.

use std::path::Path;

use crate::Error;
use crate::records::pull_request::{FETCH_TIMEOUT, fetch, fetch_base};
use crate::repository::bases::has_commit;
use crate::system::environment::Environment;

/// Each try can take a minute, so once the remote has not answered, it is not asked again in the
/// same round. What is here already is still found.
#[derive(Debug, Default)]
pub(in super::super) struct Fetches {
    no_answer: Option<[String; 2]>,
}

impl Fetches {
    pub(super) fn get(
        &mut self,
        repo: &Path,
        environment: &Environment,
        commit: &str,
    ) -> Result<(), Error> {
        self.unless_silent(repo, commit, || fetch(repo, environment, commit))
    }

    /// See [`fetch_base`].
    pub(in super::super) fn get_base(
        &mut self,
        repo: &Path,
        environment: &Environment,
        commit: &str,
    ) -> Result<(), Error> {
        self.unless_silent(repo, commit, || {
            fetch_base(FETCH_TIMEOUT, repo, environment, commit)
        })
    }

    fn unless_silent(
        &mut self,
        repo: &Path,
        commit: &str,
        get: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some([what, detail]) = self.no_answer.clone()
            && !has_commit(repo, commit)?
        {
            return Err(Error::NoAnswer { what, detail });
        }
        get().inspect_err(|error| {
            if let Error::NoAnswer { what, detail } = error {
                self.no_answer = Some([what, detail].map(Clone::clone));
            }
        })
    }
}

#[cfg(test)]
mod tests;
