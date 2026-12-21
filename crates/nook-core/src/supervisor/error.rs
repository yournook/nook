/// An error about a process that the daemon supervises.
#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    /// A supervised process could not be started.
    #[error("could not start {program:?}")]
    SpawnProcess {
        program: String,
        #[source]
        source: std::io::Error,
    },
    /// The exit of a supervised process could not be read.
    #[error("could not wait for the process {pgid}")]
    WaitProcess {
        pgid: u32,
        #[source]
        source: std::io::Error,
    },
    /// The processes that an interactive agent may have left could not be found.
    #[error("could not list the processes")]
    ListProcesses(#[source] std::io::Error),
    /// Processes were left in these process groups after `SIGKILL`.
    #[error("processes are still alive in the process groups {}", format_pgids(.pgids))]
    ProcessGroupSurvived { pgids: Vec<u32> },
    /// The ID of the current boot could not be read, so a process group could
    /// not be recorded for crash recovery.
    #[error("could not read the boot ID")]
    ReadBootId(#[source] std::io::Error),
}

fn format_pgids(pgids: &[u32]) -> String {
    pgids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
