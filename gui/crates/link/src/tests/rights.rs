use std::collections::BTreeSet;

use nook_protocol::protocol::samples::features;
use serde_json::Value;

use super::*;

fn samples() -> Vec<Request> {
    let samples = features().into_iter();
    samples.flat_map(|(_, samples)| samples.requests).collect()
}

fn type_of(request: &Request) -> String {
    let value = serde_json::to_value(request).unwrap();
    value["type"].as_str().unwrap().to_owned()
}

fn allowed(rights: Rights) -> BTreeSet<String> {
    let samples = samples();
    let allowed = samples.iter().filter(|it| rights.allows(it));
    allowed.map(type_of).collect()
}

fn named(names: &str) -> BTreeSet<String> {
    names.split_whitespace().map(str::to_owned).collect()
}

/// Written down a second time, so that nobody gives a right to a request by mistake.
#[test]
fn each_right_allows_these_requests_and_no_other() {
    let look = named(
        "hello ping show_changes wait list_tasks show_task read_text count_operations \
         list_commits show_history list_issues read_issue subscribe unsubscribe watch_usage \
         refresh_usage watch_projects list_projects list_agents list_accounts",
    );
    let decide = named(
        "decide_task interrupt stop_task decline_resume recheck_task update_task retry_task \
         resume_task plan_fix fix_task plan_pull_request open_pull_request plan_merge \
         merge_pull_request clean_task drop_task",
    );
    let all: BTreeSet<_> = { Request::types().iter() }
        .map(|it| (*it).to_owned())
        .collect();
    let samples: BTreeSet<_> = samples().iter().map(type_of).collect();
    assert_eq!(samples, all, "every request has an example");

    assert_eq!(allowed(Rights::Look), look);
    assert_eq!(allowed(Rights::Decide), &look | &decide);
    assert_eq!(
        allowed(Rights::Everything),
        &all - &named("hear_agent restart_daemon")
    );
}

#[test]
fn only_who_may_do_everything_asks_about_a_directory() {
    let list = |dir: Option<&str>| Request::ListProjects {
        dir: dir.map(Into::into),
    };
    assert!(Rights::Look.allows(&list(None)));
    assert!(!Rights::Decide.allows(&list(Some("/"))));
    assert!(Rights::Everything.allows(&list(Some("/"))));
}

/// Each on a connection of its own, because some take it over.
#[test]
fn the_daemon_gets_exactly_what_is_allowed() {
    let fake = Fake::new();
    let host = fake.host();
    for rights in Rights::ALL {
        let computer = remote(&host, rights);
        for request in samples() {
            if matches!(request, Request::Hello { .. }) {
                continue;
            }
            let sent = serde_json::to_value(&request).unwrap();
            let mut raw = Raw::new(&computer);
            raw.send(&sent.to_string());
            if rights.allows(&request) {
                let got: Value = serde_json::from_str(&fake.line()).unwrap();
                assert_eq!(got, sent);
            } else {
                assert!(is_refused(raw.answer()), "{sent}");
            }
            drop(raw);
            assert_eq!(fake.next(), Got::End, "{rights:?}: {sent}");
        }
    }
}

#[test]
fn whoever_can_send_an_agent_to_work_reads_that_it_can_run_anything() {
    for rights in Rights::ALL {
        let has_warning = rights.in_full().contains("An agent can run anything");
        assert_eq!(has_warning, rights >= Rights::Decide, "{rights:?}");
        // One sentence says it all, so nothing in it is an addition to another one.
        assert!(!rights.in_full().contains("Also"), "{rights:?}");
    }
}
