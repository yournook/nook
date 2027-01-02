use nook_protocol::config::event::samples::sample_config;
use nook_protocol::event::ConfigRecorded;
use nook_protocol::pull_request::IfNookMerges;
use nook_protocol::pull_request::event::samples::sample_status;
use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::records::store::fixture::{created, recorded};

#[test]
fn github_has_decided_only_if_it_says_both() {
    for (mergeability, rules, expected) in [
        (Mergeability::Clean, Rules::Met, true),
        (Mergeability::Unknown, Rules::Met, false),
        (Mergeability::Clean, Rules::Unknown, false),
        (Mergeability::Unknown, Rules::Unknown, false),
    ] {
        let answer = PullRequestStatus {
            mergeability,
            rules,
            ..sample_status()
        };
        assert_eq!(has_decided(&answer), expected, "{answer:?}");
    }
}

/// The next run can have read its `nook.toml` from another commit.
#[test]
fn whether_github_has_the_settings_is_looked_up_once_for_each_commit() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    let used = repo.write("nook.toml", "").commit("settings");
    let commit = repo.write("code", "x").commit("later");
    let config = ConfigRecorded {
        config_commit: used.clone(),
        ..sample_config()
    };
    let events = recorded([
        Event::TaskCreated(created("nook/1")),
        Event::ConfigRecorded(config),
    ]);
    let task = { events.iter() }.fold(None, Task::after).unwrap();
    for (known, are_there) in [
        (None, true),
        (Some("01d"), true),
        // That it was not there then is no news here.
        (Some(&*used), false),
    ] {
        let mut status = PullRequestStatus {
            if_nook_merges: Some(Box::new(IfNookMerges {
                default_branch: Some(DefaultBranch {
                    name: "main".to_owned(),
                    commit: commit.clone(),
                }),
                settings: known.map(|known| SettingsThere {
                    commit: known.to_owned(),
                    are_there: false,
                }),
                ..IfNookMerges::default()
            })),
            ..sample_status()
        };
        let (environment, mut fetches) = (Environment::default(), Fetches::default());
        look(repo.path(), &environment, &task, &mut status, &mut fetches).unwrap();
        let found = status.if_nook_merges.unwrap().settings.unwrap();
        assert_eq!((&*found.commit, found.are_there), (&*used, are_there));
    }
}
