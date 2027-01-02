use tokio::task::JoinSet;

use super::Scheduler;
use crate::run::tokens::Uncounted;

impl Scheduler {
    /// For tasks that have left Running. This ends after a few seconds even if nothing can be read,
    /// and the next run of each has to wait for it, or else the numbers stay unknown.
    pub(crate) async fn count_left(&self, uncounted: impl IntoIterator<Item = Uncounted>) {
        let mut counting = JoinSet::new();
        for left in uncounted {
            let this = self.clone();
            counting.spawn(async move {
                let project = left.project.clone();
                let Some(record) = left.read(this.0.supervisor.stopping()).await else {
                    return;
                };
                let records = move |this: &Self| record(this.open_store(&project));
                this.blocking(records).await;
            });
        }
        // A panic is already reported by the panic hook.
        while counting.join_next().await.is_some() {}
    }
}
