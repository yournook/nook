//! Work on a disk that may never answer.

use std::fmt::Display;
use std::sync::mpsc;
use std::thread::{Builder, JoinHandle};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::timeout;

/// Does work on a thread of its own, and gives up on it if it does not go on.
#[derive(Debug)]
pub(super) struct Stuck<K> {
    /// How long work may give no sign.
    pub(super) patience: Duration,
    /// The threads that gave none, each with what it is about.
    threads: Vec<(K, JoinHandle<()>)>,
}

impl<K: PartialEq> Stuck<K> {
    pub(super) fn new(patience: Duration) -> Self {
        let threads = Vec::new();
        Self { patience, threads }
    }

    /// Does `work` for `whom`, which is about `key`, and returns what it returns. `work` gets what
    /// gives a sign and says whether to go on. Without a sign for too long, its thread is left alone,
    /// and ends as soon as it gives one. Returns `None` then, and as long as that thread hangs.
    pub(super) async fn run<T: Send + 'static>(
        &mut self,
        key: K,
        whom: impl Display,
        work: impl FnOnce(&mut dyn FnMut() -> bool) -> T + Send + 'static,
    ) -> Option<T> {
        self.threads.retain(|(_, thread)| !thread.is_finished());
        if self.threads.iter().any(|(other, _)| *other == key) {
            return None;
        }
        let (sign, signs) = watch::channel(());
        let (tell, told) = mpsc::channel();
        let thread = Builder::new().name("measure".to_owned()).spawn(move || {
            let done = work(&mut || sign.send(()).is_ok());
            // Nobody is there any more if it took too long.
            let _ = tell.send(done);
        });
        match thread {
            Ok(thread) => {
                if !until_ended(signs, self.patience).await {
                    tracing::warn!(
                        "the disk does not answer while Nook looks at worktrees of {whom}, and it \
                         measures none on that disk until it does"
                    );
                    self.threads.push((key, thread));
                }
            }
            Err(error) => tracing::warn!(%error, "could not start a thread to look at worktrees"),
        }
        told.try_recv().ok()
    }
}

/// Waits until `signs` ends. Returns whether it did, and did not stop giving signs for `patience`.
async fn until_ended(mut signs: watch::Receiver<()>, patience: Duration) -> bool {
    loop {
        match timeout(patience, signs.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return true,
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests;
