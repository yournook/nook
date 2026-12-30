//! Every integration test of this crate, in one binary.
//!
//! macOS checks each new executable on its first run, one at a time, at about
//! 0.3 s each. With one binary per file, `cargo mutants` waited for about 40 of
//! these checks for every mutant.

#![allow(clippy::duplicate_mod, reason = "the files share the module `common`")]

#[path = "../account.rs"]
mod account;
#[path = "../account_opencode.rs"]
mod account_opencode;
#[path = "../act.rs"]
mod act;
#[path = "../after.rs"]
mod after;
#[path = "../agent_limits.rs"]
mod agent_limits;
#[path = "../auto_retry.rs"]
mod auto_retry;
#[path = "../autostart.rs"]
mod autostart;
#[path = "../behind.rs"]
mod behind;
#[path = "../board.rs"]
mod board;
#[path = "../by_hand.rs"]
mod by_hand;
#[path = "../clean.rs"]
mod clean;
#[path = "../cli.rs"]
mod cli;
#[path = "../conflicts.rs"]
mod conflicts;
#[path = "../conversation.rs"]
mod conversation;
#[path = "../daemon.rs"]
mod daemon;
#[path = "../decide.rs"]
mod decide;
#[path = "../details.rs"]
mod details;
#[path = "../disk.rs"]
mod disk;
#[path = "../drop.rs"]
mod drop;
#[path = "../during.rs"]
mod during;
#[path = "../e2e_script.rs"]
mod e2e_script;
#[path = "../first_task.rs"]
mod first_task;
#[path = "../fix.rs"]
mod fix;
#[path = "../follow.rs"]
mod follow;
#[path = "../groups.rs"]
mod groups;
#[path = "../history.rs"]
mod history;
#[path = "../home_config.rs"]
mod home_config;
#[path = "../hook.rs"]
mod hook;
#[path = "../host.rs"]
mod host;
#[path = "../init.rs"]
mod init;
#[path = "../interactive.rs"]
mod interactive;
#[path = "../issues.rs"]
mod issues;
#[path = "../judgment.rs"]
mod judgment;
#[path = "../launch.rs"]
mod launch;
#[path = "../lead.rs"]
mod lead;
#[path = "../lead_codex.rs"]
mod lead_codex;
#[path = "../left.rs"]
mod left;
#[path = "../leftovers.rs"]
mod leftovers;
#[path = "../licenses.rs"]
mod licenses;
#[path = "../made.rs"]
mod made;
#[path = "../measure_script.rs"]
mod measure_script;
#[path = "../mutants_script.rs"]
mod mutants_script;
#[path = "../nightly_failure.rs"]
mod nightly_failure;
#[path = "../note.rs"]
mod note;
#[path = "../notify.rs"]
mod notify;
#[path = "../old_git.rs"]
mod old_git;
#[path = "../other_machine.rs"]
mod other_machine;
#[path = "../output.rs"]
mod output;
#[path = "../presets.rs"]
mod presets;
#[path = "../project_history.rs"]
mod project_history;
#[path = "../project_stop.rs"]
mod project_stop;
#[path = "../projects.rs"]
mod projects;
#[path = "../prompt.rs"]
mod prompt;
#[path = "../protect.rs"]
mod protect;
#[path = "../pull_request.rs"]
mod pull_request;
#[path = "../recheck.rs"]
mod recheck;
#[path = "../recovery.rs"]
mod recovery;
#[path = "../refs.rs"]
mod refs;
#[path = "../release.rs"]
mod release;
#[path = "../rename.rs"]
mod rename;
#[path = "../resume.rs"]
mod resume;
#[path = "../resume_codex.rs"]
mod resume_codex;
#[path = "../retry.rs"]
mod retry;
#[path = "../retry_stop.rs"]
mod retry_stop;
#[path = "../risk.rs"]
mod risk;
#[path = "../room.rs"]
mod room;
#[path = "../run.rs"]
mod run;
#[path = "../run_file.rs"]
mod run_file;
#[path = "../sandbox.rs"]
mod sandbox;
#[path = "../scope.rs"]
mod scope;
#[path = "../several_issues.rs"]
mod several_issues;
#[path = "../starts_of_git.rs"]
mod starts_of_git;
#[path = "../status.rs"]
mod status;
#[path = "../stop.rs"]
mod stop;
#[path = "../subscribe.rs"]
mod subscribe;
#[path = "../talk.rs"]
mod talk;
#[path = "../task_stop.rs"]
mod task_stop;
#[path = "../tell.rs"]
mod tell;
#[path = "../transitions.rs"]
mod transitions;
#[path = "../trial.rs"]
mod trial;
#[path = "../ui.rs"]
mod ui;
#[path = "../update.rs"]
mod update;
#[path = "../usage.rs"]
mod usage;
#[path = "../usage_limit.rs"]
mod usage_limit;
#[path = "../weakened_tests.rs"]
mod weakened_tests;
