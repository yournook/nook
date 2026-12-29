use std::fs;
use std::process::Command;

use tokio::time::timeout;

use super::super::fixture::{Talks, lead_of_app, project};
use super::*;
use crate::project::group::{self, ToGroup};
use crate::scheduler::fixture::DEADLINE;
use LeadState::{Answered, Waiting, Working};

/// The names and the states in `marks`.
fn said(marks: &[LeadMark]) -> Vec<(&str, LeadState)> {
    let marks = marks.iter().map(|it| (it.of.name().as_str(), it.state));
    marks.collect()
}

/// Waits until the leads of `list` stand like this.
async fn become_(marks: &mut Marks, list: &ProjectList, expected: &[(&str, LeadState)]) {
    let waits = async {
        while said(&marks.of(list)) != expected {
            marks.changed().await;
        }
    };
    let waited = timeout(DEADLINE, waits).await;
    assert!(waited.is_ok(), "{:?}, not {expected:?}", marks.of(list));
}

impl Talks {
    async fn list(&self) -> ProjectList {
        self.app.scheduler.projects(None).await.unwrap()
    }

    fn leads_there(&self, before: &[LeadKey]) -> Vec<LeadKey> {
        let before = before.iter().cloned().collect();
        self.app.scheduler.leads_there(before).into_iter().collect()
    }

    fn group(&self, name: &str, projects: &[&str]) -> LeadKey {
        let projects: Vec<_> = projects.iter().map(|it| project(it)).collect();
        let added = group::add(&self.app.nook, name.parse().unwrap(), &projects);
        LeadKey::Group(added.unwrap().0.id)
    }
}

#[tokio::test]
async fn a_mark_follows_the_lead_from_its_start_until_its_conversation_is_cleared() {
    let it = Talks::new();
    let list = it.list().await;
    let mut marks = Marks::new(it.app.scheduler.clone());
    become_(&mut marks, &list, &[("app", Waiting)]).await;

    // Nothing runs when it begins to wait.
    let starts = async {
        let (_, run) = it.start_heard().await;
        it.remembers(&run.session());
        it.prompts(&run).await;
        run
    };
    let (run, ()) = tokio::join!(starts, become_(&mut marks, &list, &[("app", Working)]));
    it.ends_turn(&run).await;
    become_(&mut marks, &list, &[("app", Answered)]).await;

    // Somebody has seen it, also in another terminal.
    let here = it.attach().await;
    become_(&mut marks, &list, &[("app", Waiting)]).await;
    drop(here);

    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    become_(&mut marks, &list, &[("app", Answered)]).await;
    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    become_(&mut marks, &list, &[("app", Waiting)]).await;
}

#[tokio::test]
async fn the_clients_that_follow_the_projects_hear_how_the_leads_stand() {
    let it = Talks::new();
    let mut watcher = it.app.scheduler.watch_projects();
    let first = timeout(DEADLINE, watcher.next()).await.unwrap();
    assert_eq!(first.projects.len(), 1, "it does not wait for the marks");
    assert_eq!(first.leads, []);
    let next = timeout(DEADLINE, watcher.next()).await.unwrap();
    assert_eq!(said(&next.leads), [("app", Waiting)]);
    let without = ProjectList {
        leads: Vec::new(),
        ..next
    };
    assert_eq!(without, first);

    // The group is new, and so is its lead.
    let name = "shop".parse().unwrap();
    let made = it.app.scheduler.add_group(name, vec![project("app")]);
    let shop = LeadKey::Group(made.await.unwrap().group.id);
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    let expected = [
        LeadMark {
            of: lead_of_app(),
            state: Answered,
        },
        LeadMark {
            of: shop,
            state: Waiting,
        },
    ];
    let hears = async { while watcher.next().await.leads != expected {} };
    timeout(DEADLINE, hears).await.expect("it hears both");
    // Whoever asks once gets the projects alone.
    assert_eq!(it.list().await.leads, []);
}

/// A list from before the change would take away what the client knows already.
#[tokio::test]
async fn after_a_change_that_could_not_be_read_a_mark_brings_the_projects_as_they_are() {
    let it = Talks::new();
    let mut watcher = it.app.scheduler.watch_projects();
    let marked = async { while watcher.next().await.leads.is_empty() {} };
    timeout(DEADLINE, marked).await.expect("it hears the mark");

    let _api = it.adds("api");
    let registry = it.app.nook.root().join("projects.toml");
    let good = fs::read(&registry).unwrap();
    fs::write(&registry, "{").unwrap();
    it.app.scheduler.projects_changed();
    let nothing = timeout(Duration::from_millis(300), watcher.next()).await;
    assert!(nothing.is_err(), "{nothing:?}");
    fs::write(&registry, good).unwrap();
    it.app.scheduler.0.leads.tell();
    let next = timeout(DEADLINE, watcher.next()).await.unwrap();
    assert_eq!(next.projects.len(), 2);
}

/// `docs/lead.md`: only Claude Code and Codex can be the lead.
#[test]
fn a_lead_is_there_if_an_agent_can_be_it() {
    let it = Talks::new();
    let _api = it.adds("api");
    let (app, api) = (lead_of_app(), LeadKey::Project(project("api")));
    let both = it.group("shop", &["api", "app"]);
    assert_eq!(it.leads_there(&[]), [app.clone(), both.clone()]);
    // What is known counts more than what was there before.
    let before = [app.clone(), api.clone(), both.clone()];
    assert_eq!(it.leads_there(&before), [app.clone(), both.clone()]);

    it.at_home("home", "");
    assert_eq!(it.leads_there(&[]), [api, app, both]);
}

#[test]
fn a_group_without_an_agent_for_it_has_no_lead() {
    let it = Talks::new();
    let _api = it.adds("api");
    let alone = it.group("alone", &["api"]);
    assert_eq!(it.leads_there(&[alone]), [lead_of_app()]);
}

/// A typo in the settings takes no mark away, and makes none.
#[test]
fn what_cannot_be_found_out_stays_as_it_was() {
    let it = Talks::new();
    let shop = it.group("shop", &["app"]);
    fs::write(it.app.nook.root().join("nook.toml"), "[[agent").unwrap();
    assert_eq!(it.leads_there(&[]), []);
    let both = [lead_of_app(), shop];
    assert_eq!(it.leads_there(&both), both);
    fs::remove_file(it.app.nook.root().join("nook.toml")).unwrap();
    assert_eq!(it.leads_there(&[]), both);
    fs::write(it.app.nook.root().join("projects.toml"), "no registry").unwrap();
    assert_eq!(it.leads_there(&[]), []);
    assert_eq!(it.leads_there(&both), both);
}

#[tokio::test]
async fn changed_settings_are_found_without_a_word_to_nook() {
    let it = Talks::new();
    let list = it.list().await;
    let mut marks = Marks::new(it.app.scheduler.clone());
    become_(&mut marks, &list, &[("app", Waiting)]).await;
    assert!(marks.next_look > Instant::now() + LOOK_AGAIN / 2);
    it.app.repo.write_nook_toml("").commit("no agent");
    marks.next_look = Instant::now();
    become_(&mut marks, &list, &[]).await;
}

#[test]
fn a_repository_that_does_not_answer_takes_no_mark_from_the_others() {
    let it = Talks::new();
    it.at_home("home", "");
    let api = it.adds("api");
    let both = it.group("shop", &["api", "app"]);
    // Git waits until something writes to it.
    let config = api.path().join(".git/config");
    fs::remove_file(&config).unwrap();
    let made = crate::spawn::output(Command::new("mkfifo").arg(&config)).unwrap();
    assert!(made.status.success());

    let leads = &it.app.scheduler.0.leads;
    assert_eq!(it.leads_there(&[]), [lead_of_app(), both.clone()]);
    assert!(leads.hangs(&project("api")));
    // Nobody can tell, so what was known stays. No other reader waits beside the first one.
    let all = [LeadKey::Project(project("api")), lead_of_app(), both];
    let began = std::time::Instant::now();
    assert_eq!(it.leads_there(&all), all);
    assert!(began.elapsed() < ANSWER_LIMIT);

    // The disk is back.
    let plain = config.with_extension("plain");
    fs::write(&plain, "").unwrap();
    let pipe = fs::OpenOptions::new().write(true).open(&config).unwrap();
    fs::rename(plain, &config).unwrap();
    drop(pipe);
    let began = std::time::Instant::now();
    while leads.hangs(&project("api")) {
        assert!(began.elapsed() < DEADLINE);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(it.leads_there(&[]), all);
}

/// The conversation knows more than the group has now, so it ends.
#[tokio::test]
async fn an_answer_goes_away_with_the_project_that_leaves_the_group() {
    let (it, _api) = Talks::shop();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let list = it.list().await;
    let mut marks = Marks::new(it.app.scheduler.clone());
    let shop = it.lead.name().as_str();
    let answered = [("api", Waiting), ("app", Waiting), (shop, Answered)];
    become_(&mut marks, &list, &answered).await;

    let to = Some(ToGroup::None);
    let leaves = it.app.scheduler.arrange_project(project("api"), None, to);
    leaves.await.unwrap();
    let waiting = answered.map(|(name, _)| (name, Waiting));
    become_(&mut marks, &list, &waiting).await;
}

/// The daemon was killed, or the disk was full, before the failed start could be taken back.
#[tokio::test]
async fn a_start_that_failed_hides_no_answer() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let mut record = it.record();
    record.begin_anew(2, vec![]);
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    let mut marks = Marks::new(it.app.scheduler.clone());
    become_(&mut marks, &it.list().await, &[("app", Answered)]).await;
}

/// The project was removed, and what is left of its lead could not be. It has the same name again.
#[tokio::test]
async fn the_conversation_of_a_removed_project_is_not_that_of_the_next_one() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let list = it.list().await;
    let mut marks = Marks::new(it.app.scheduler.clone());
    become_(&mut marks, &list, &[("app", Answered)]).await;

    let file = it.app.nook.lead_record(&it.lead);
    let mut record = it.record();
    record.is_removed = true;
    record.write(&file).unwrap();
    marks.projects_changed().await;
    assert_eq!(said(&marks.of(&list)), [("app", Waiting)]);

    fs::write(&file, "{").unwrap();
    marks.projects_changed().await;
    assert_eq!(marks.of(&list), [], "nobody can tell");
}
