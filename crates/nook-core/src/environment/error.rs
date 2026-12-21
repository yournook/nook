use std::path::PathBuf;

/// An error about the environment of the login shell.
#[derive(Debug, thiserror::Error)]
pub enum EnvironmentError {
    /// The login shell gave no environment, so the daemon does not start.
    #[error(
        "could not load the environment from the login shell {}: {reason}; \
         fix the shell's profile so `{} -l -c env` succeeds quickly (stderr: {stderr:?})",
        shell.display(),
        shell.display()
    )]
    LoginShell {
        shell: PathBuf,
        reason: String,
        stderr: String,
    },
}
