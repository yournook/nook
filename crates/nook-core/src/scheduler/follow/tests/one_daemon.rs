//! What a person or the daemon does next in the daemon that ran the task and pushed it.
//!
//! **The tests that are named here must not begin with a [copy](super::copied).** A copy has the
//! files of a task that ran and was pushed, but a new [`Scheduler`], whose memory is empty. So a
//! test that begins with one does not notice if the run or the push left something in the memory
//! that is in the way of the next step:
//!
//! - the controls of a run that is over, for which others wait
//! - the mark of a push that is over, which refuses or puts off what must not happen meanwhile
//! - a question to GitHub, after which an earlier answer does not count anymore
//! - the wake-up for the round that asks GitHub
//!
//! For each step that looks at one of these, one test does the run, the push, and the step with one
//! scheduler. Whoever adds such a step adds a test for it:
//!
//! | Step | Test |
//! |---|---|
//! | ask GitHub after a push | [`a_push_wakes_the_loop_that_asks_github`] |
//! | a conversation, a second push | `the_agent_gets_the_comments_and_the_same_pull_request_gets_the_fix` |
//! | merge | `end::a_confirmed_merge_is_done_on_github_and_closes_the_task`, also `…_squash_…` and `…_rebase_…` |
//! | close what was merged on GitHub | `teardown::a_merged_task_keeps_the_tmpdir_of_a_server_that_goes_on` |
//! | close the pull request | `end::a_closed_pull_request_leaves_the_task_and_its_branches` |
//! | drop | `submodules::a_dropped_task_goes_with_a_submodule_in_which_nothing_would_be_lost` |
//! | clean | `submodules::a_cleaned_task_goes_with_a_submodule_in_which_nothing_would_be_lost` |
//! | drop by a rule | `closing::two_tasks_from_one_issue_need_one_request_and_are_dropped_one_after_the_other` |
//! | do it again for a comment | `closing::retry::a_retry_in_a_stopped_project_waits_until_somebody_starts_it` |
//! | fix | `fix::a_fix_that_changes_nothing_leaves_the_task_as_it_was` |
//! | run the checks of GitHub again, a planned retry | `rerun::a_planned_retry_and_the_text_for_it_stay_when_the_checks_run_again` |
//! | update | `earlier::a_change_after_the_later_one_passed_keeps_it_from_a_pull_request` |
//! | recheck | `built_on::an_update_that_never_reached_the_branch_does_not_hide_a_conflict_that_was_solved` |
//! | retry | `submodules::no_program_of_a_submodule_runs_in_the_life_of_a_task`, without a push |
//! | stop the project and what runs | [`a_project_can_be_stopped_with_all_that_runs_after_a_push`] |
//! | start the daemon again | [`the_daemon_can_start_again_after_a_push`] |
//!
//! The tests of `nook-cli` have a daemon of their own, which does everything. They do this for a
//! project that is removed after a push
//! (`pull_request::a_project_is_not_removed_while_a_task_is_being_pushed`), and for a second push
//! that nobody asked for
//! (`fix::a_failed_check_is_fixed_with_enter_and_the_details_show_what_changed`).

use tokio::time::timeout;

use super::*;

/// How often GitHub was asked about pull requests.
fn rounds(fixture: &Fixture) -> usize {
    let requests = fixture.github.requests().into_iter();
    requests
        .filter(|request| request.contains("graphql"))
        .count()
}

/// The first round is that of the loop itself. The next one would come only after a day.
#[tokio::test]
async fn a_push_wakes_the_loop_that_asks_github() {
    let fixture = Fixture::pushed_here("echo mine > code").await;
    assert_eq!(rounds(&fixture), 0);

    let mut following = JoinSet::new();
    let day = Duration::from_hours(24);
    following.spawn(fixture.scheduler.clone().follow_pull_requests(day));

    let asked = spawn_blocking(move || {
        wait_until(LONG, || match rounds(&fixture) {
            2.. if fixture.task().pull_request_status.is_some() => Ok(()),
            asked => Err(asked),
        });
    });
    asked.await.unwrap();
}

#[tokio::test]
async fn a_project_can_be_stopped_with_all_that_runs_after_a_push() {
    let fixture = Fixture::pushed_here("echo mine > code").await;

    // It waits for the end of each run.
    let stopped = fixture.scheduler.stop_project(project(), None, true);
    stopped.await.unwrap();

    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[tokio::test]
async fn the_daemon_can_start_again_after_a_push() {
    let fixture = Fixture::pushed_here("echo mine > code").await;

    fixture.scheduler.plan_restart();

    let closed = fixture.scheduler.closed_to_restart();
    timeout(LONG, closed).await.expect("nothing is active");
}
