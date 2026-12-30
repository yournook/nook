use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};
use tokio::time::timeout;

use super::Scheduler;
use crate::records::issue::known::IssueSync;
use crate::repository::project::ProjectName;
use crate::service::protocol::Response;
use crate::service::protocol::samples::status::sample_sync;
use crate::service::subscription::Subscription;
use crate::system::paths::NookDir;

/// The messages that `client` gets next.
async fn next(client: &mut Subscription) -> Vec<Response> {
    let messages = timeout(Duration::from_secs(30), client.next()).await;
    messages.expect("nothing is told").unwrap()
}

fn told(issues: Option<IssueSync>) -> Response {
    Response::IssueSync { issues }
}

#[tokio::test]
async fn a_client_hears_how_far_the_issues_are_read_whenever_that_changes() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    home.register_project("app", repo.path());
    let project: ProjectName = "app".parse().unwrap();
    let environment = std::iter::empty::<(&str, &str)>().collect();
    let scheduler = Scheduler::new(NookDir::new(home.nook_dir()), Arc::default(), environment);
    let mut client = scheduler.subscribe(project.clone(), None).await.unwrap();
    assert!(next(&mut client).await.contains(&told(None)));

    let mut store = scheduler.0.stores.create(&project).unwrap();
    store.save_issues(&sample_sync(), []).unwrap();
    assert_eq!(next(&mut client).await, [told(Some(sample_sync()))]);
    let mut resumed = scheduler.subscribe(project, Some(0)).await.unwrap();
    let first = next(&mut resumed).await;
    assert!(first.contains(&told(Some(sample_sync()))));

    store.forget_issues().unwrap();
    assert_eq!(next(&mut client).await, [told(None)]);
}
