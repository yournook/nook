/// An error about a client that follows a project.
#[derive(Debug, thiserror::Error)]
pub enum SubscriptionError {
    /// A client asked to continue after an event that the project does not
    /// have.
    #[error(
        "cannot continue after event {seq}: the last event of the project is {last}, \
         so the event store is not the one that the client followed"
    )]
    EventNotFound { seq: u64, last: u64 },
}
