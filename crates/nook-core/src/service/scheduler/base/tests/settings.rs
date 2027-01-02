//! Which `nook.toml` counts, for `docs/task-model.md#where-a-task-starts`.

use nook_protocol::base::SettingsFrom;

use crate::records::config::{LoadedConfig, load_project};
use crate::service::scheduler::base::fixture::{OnGitHub, TOML, home_settings, start_of};

fn loaded(on: &OnGitHub) -> LoadedConfig {
    load_project(&on.app.nook, &on.app.project).unwrap().1
}

fn gates(on: &OnGitHub) -> Vec<String> {
    let gates = loaded(on).config.gates.into_iter();
    gates.map(|gate| gate.name).collect()
}

fn with_gate(name: &str) -> String {
    TOML.replace("\"test\"", &format!("\"{name}\""))
}

async fn asked(on: &OnGitHub) {
    on.app.scheduler.ask_before_a_run(&on.app.project).await;
}

#[tokio::test]
async fn the_rules_of_the_person_count_together_with_the_nook_toml_of_github() {
    let on = OnGitHub::with(&TOML.replace("max_parallel = 10\n", ""));
    home_settings(
        &on.app.home,
        "max_parallel = 7\n[[protect]]\npaths = [\"mine\"]\nreason = \"It is mine\"\n",
    );
    on.others_push(
        "nook.toml",
        &with_gate("theirs").replace("max_parallel = 10\n", ""),
    );
    asked(&on).await;
    assert_eq!(gates(&on), ["theirs"]);
    let config = loaded(&on).config;
    assert_eq!(config.max_parallel.get(), 7);
    let reasons: Vec<_> = config.protect.iter().map(|rule| &*rule.reason).collect();
    assert_eq!(reasons, ["It is mine"]);
}

#[tokio::test]
async fn a_nook_toml_that_is_not_committed_does_not_count_and_the_status_says_which_one_does() {
    let on = OnGitHub::new();
    on.others_push("nook.toml", &with_gate("theirs"));
    on.app.repo.write("nook.toml", with_gate("edited"));
    assert_eq!(gates(&on), ["test"], "GitHub was not asked yet");
    asked(&on).await;
    assert_eq!(gates(&on), ["theirs"]);
    let status = on.app.scheduler.base_status(&on.app.project).await.unwrap();
    let from = SettingsFrom::GitHub {
        branch: "main".to_owned(),
        newer: 1,
    };
    assert_eq!(status.settings, Some(from));
}

#[tokio::test]
async fn a_nook_toml_that_the_person_committed_here_counts() {
    let on = OnGitHub::new();
    on.others_push("nook.toml", &with_gate("theirs"));
    on.app.repo.write("nook.toml", with_gate("mine"));
    on.app.repo.commit("not pushed");
    asked(&on).await;
    assert_eq!(gates(&on), ["mine"]);
    let from = SettingsFrom::Here {
        branch: "main".to_owned(),
        own: 1,
    };
    assert_eq!(loaded(&on).settings_from, Some(from));
}

/// Otherwise nook would never ask again, and the gates of that moment would count for ever.
#[tokio::test]
async fn take_in_base_on_github_turns_nothing_off_here() {
    let on = OnGitHub::new();
    let off = "[worktree]\ntake_in_base = false\n";
    on.others_push("nook.toml", &(with_gate("theirs") + off));
    asked(&on).await;
    assert_eq!(gates(&on), ["theirs"]);
    let stricter = on.others_push("nook.toml", &(with_gate("stricter") + off));
    asked(&on).await;
    assert_eq!(gates(&on), ["stricter"]);
    let task = on.run("echo mine > added").await;
    assert_eq!(start_of(&task).0, stricter);

    // Once it is here, it counts, for the start too.
    on.update().await.unwrap();
    on.others_push("nook.toml", &with_gate("later"));
    asked(&on).await;
    assert_eq!(gates(&on), ["stricter"]);
    assert_eq!(start_of(&on.run("echo mine > added").await).0, stricter);
}

/// Then nobody has to know which one counts.
#[tokio::test]
async fn nothing_is_said_of_a_nook_toml_that_is_the_same_on_both_sides() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    asked(&on).await;
    assert_eq!(loaded(&on).settings_from, None);
    let status = on.app.scheduler.base_status(&on.app.project).await.unwrap();
    assert!(status.can_update());
    assert_eq!(status.settings, None);
}

#[tokio::test]
async fn a_branch_that_is_not_on_github_anymore_is_forgotten() {
    let on = OnGitHub::new();
    on.others_push("nook.toml", &with_gate("theirs"));
    asked(&on).await;
    assert_eq!(gates(&on), ["theirs"]);
    on.has_no_main();
    asked(&on).await;
    assert_eq!(gates(&on), ["test"]);
}
