//! The lead of a group. What it shares with that of a project is tested there.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use nook_test_support::TestRepo;
use rustix::fs::OFlags;
use tokio::time::Instant;

use super::super::add_task::tests::{adds, adds_with, asked};
use super::super::fixture::{Run, Talks, app, lead_of_app, project};
use super::super::issues::tests::reads_with;
use super::*;
use crate::event::ByLead;
use crate::operation::{Answer, Operation};
use crate::project::group::{self, GroupId, GroupKey, ToGroup};
use crate::project::{ProjectName, register, unregister};
use crate::protocol::{AddedTask, AskedTask, LeadTask};
use crate::scheduler::{NewTask, Work};
use crate::spawn;
use crate::task::Task;

impl Talks {
    fn id(&self) -> GroupId {
        match &self.lead {
            LeadKey::Group(id) => id.clone(),
            LeadKey::Project(name) => panic!("{name} is a project"),
        }
    }

    fn key(&self) -> GroupKey {
        GroupKey::Id(self.id())
    }

    async fn leaves(&self, name: &str) {
        let to = Some(ToGroup::None);
        let arranges = self.app.scheduler.arrange_project(project(name), None, to);
        arranges.await.unwrap();
    }

    async fn joins(&self, name: &str) {
        let to = Some(ToGroup::Existing(self.key()));
        let arranges = self.app.scheduler.arrange_project(project(name), None, to);
        arranges.await.unwrap();
    }

    async fn exits(&self, run: &Run) {
        run.begins("exit");
        self.until_over().await;
    }

    fn tasks(&self, name: &str) -> Vec<Task> {
        let store = self.app.scheduler.open_store(&project(name)).unwrap();
        store.tasks().unwrap()
    }

    async fn stop_projects(&self) {
        for name in ["api", "app"] {
            let stops = self.app.scheduler.stop_project(project(name), None, false);
            stops.await.unwrap();
        }
    }
}

/// The group `shop` with a lead whose program runs. Its projects start no task.
async fn shop() -> (Talks, TestRepo, Run) {
    let (it, api) = Talks::shop();
    let (_, run) = it.start_heard().await;
    it.stop_projects().await;
    (it, api, run)
}

fn labels(lead: &Lead) -> Vec<&str> {
    lead.copies.iter().map(|copy| copy.label.as_str()).collect()
}

/// The commit of the copy of each project, in the order of their names.
fn commits(lead: &Lead) -> Vec<Option<&str>> {
    lead.copies.iter().map(|it| it.commit.as_deref()).collect()
}

fn named(name: &str, call: &str) -> AskedTask {
    AskedTask {
        project_name: Some(name.to_owned()),
        ..asked(call)
    }
}

fn read(path: impl AsRef<std::path::Path>) -> String {
    fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn it_works_above_a_copy_of_each_project_and_gets_no_settings_of_one() {
    let (it, api) = Talks::shop();
    it.at_home("home", "\n[env]\nOF_HOME = \"1\"\n");
    let of_app = "[env]\nOF_APP = \"1\"\n\n[[forbid]]\ncommands = [\"deploy\"]\nreason = \"r\"\n";
    it.app.repo.write_nook_toml(of_app).commit("settings");

    let (lead, run) = it.start_heard().await;

    let copies = it.app.nook.lead_copies(&it.lead);
    assert_eq!(run.dir(), copies.canonicalize().unwrap());
    assert_eq!(lead.agent, "home");
    let heads = [api.head(), it.app.repo.head()];
    assert_eq!(labels(&lead), ["api", "app"]);
    assert_eq!(commits(&lead), [Some(&*heads[0]), Some(&*heads[1])]);
    assert_eq!(lead.said, [""; 0]);
    assert_eq!(read(it.copy_of("api").join("readme")), "api\n");
    assert_eq!(read(it.copy_of("app").join("nook.toml")), of_app);
    let environment = run.environment();
    assert!(environment.contains_key("OF_HOME"));
    for name in ["OF_APP", "NOOK_PROJECT", "NOOK_BRANCH"] {
        assert!(!environment.contains_key(name), "{name}");
    }
    // What one project forbids holds for all of them.
    let deploy = Operation::Command {
        command: "deploy".to_owned(),
    };
    let answer = it.program().answer(&deploy);
    assert!(matches!(answer, Answer::Refuse(_)), "{answer:?}");

    let told = it.prompts(&run).await;
    for says in [&*heads[0], &*heads[1], "the lead of the group \"shop\""] {
        assert!(told.contains(says), "{told}");
    }
    for repo in [&api, &it.app.repo] {
        assert_eq!(repo.git(&["status", "--porcelain"]), "");
    }
}

/// Makes `api` a project that cannot be read, and nothing else.
type Breaks = fn(&Talks, &TestRepo);

#[tokio::test]
async fn a_project_that_cannot_be_read_keeps_the_lead_from_no_other_one() {
    let breaks: [(&str, Breaks); 4] = [
        ("branch", |_, api| {
            // As in a repository without a commit.
            api.git(&["update-ref", "-d", "HEAD"]);
        }),
        ("nook.toml", |_, api| {
            api.write_nook_toml("broken [").commit("broken");
        }),
        ("api", |it, api| {
            fs::rename(api.path(), it.app.home.path().join("away")).unwrap();
        }),
        // The second one of two copies cannot be made, as with a full disk.
        ("git", |it, _| {
            let gits = it.app.nook.lead_gits(&it.lead);
            fs::create_dir_all(&gits).unwrap();
            fs::write(gits.join("api"), "").unwrap();
        }),
    ];
    for (why, breaks) in breaks {
        let (it, api) = Talks::shop();
        breaks(&it, &api);
        let (lead, run) = it.start_heard().await;
        let [missing, there] = &lead.copies[..] else {
            panic!("{:?}", lead.copies);
        };
        assert_eq!(there.commit, Some(it.app.repo.head()));
        assert_eq!((&missing.commit, &there.why), (&None, &None));
        let says = missing.why.as_deref().unwrap();
        let starts = "The lead cannot read it now: ";
        assert!(says.starts_with(starts) && says.contains(why), "{says}");
        assert!(
            lead.said.contains(&format!("api: {says}")),
            "{:?}",
            lead.said
        );
        let told = it.prompts(&run).await;
        assert!(
            told.contains("\"api\": you cannot read it now, because "),
            "{told}"
        );
    }
}

#[tokio::test]
async fn a_project_that_can_be_read_again_is_there_with_the_next_message() {
    let (it, api) = Talks::shop();
    let away = it.app.home.path().join("away");
    fs::rename(api.path(), &away).unwrap();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    fs::rename(&away, api.path()).unwrap();
    let told = it.prompts(&run).await;
    assert!(told.contains(&api.head()), "{told}");
    let lead = it.show().await;
    assert_eq!((&lead.copies[0].why, &lead.said[..]), (&None, &[][..]));
    assert_eq!(read(it.copy_of("api").join("readme")), "api\n");
}

#[tokio::test]
async fn a_lead_that_can_read_no_project_does_not_start_and_says_why() {
    let (it, api) = Talks::shop();
    let away = |name: &str| it.app.home.path().join(format!("away-{name}"));
    fs::rename(api.path(), away("api")).unwrap();
    fs::rename(it.app.repo.path(), away("app")).unwrap();
    let error = it.try_start().await.unwrap_err();
    assert!(
        error.contains("it can read no project of its group: api: ") && error.contains("; app: "),
        "{error}"
    );
    assert_eq!(it.runs(), 0);
    // Without an agent, nobody can tell whether one of them has one.
    fs::remove_file(it.app.nook.root().join("nook.toml")).unwrap();
    let error = it.try_start().await.unwrap_err();
    assert!(
        error.contains("no agent can be the lead of this group")
            && error.contains("Nook cannot read all of them now: api: "),
        "{error}"
    );
    fs::rename(away("api"), api.path()).unwrap();
    fs::rename(away("app"), it.app.repo.path()).unwrap();
    it.at_home("home", "");
    it.start().await;
}

/// Else the lead would lose what was said because of a disk that is not there for a moment.
#[tokio::test]
async fn a_conversation_waits_for_the_project_that_its_agent_is_from() {
    // Two projects can call theirs the same.
    for (of_app, comes_back) in [("of-app", true), ("of-api", true), ("of-api", false)] {
        let (it, api) = Talks::shop();
        let at_home = it.app.nook.root().join("nook.toml");
        for (repo, name) in [(&api, "of-api"), (&it.app.repo, of_app)] {
            it.at_home(name, "");
            repo.write_nook_toml(&read(&at_home)).commit("an agent");
        }
        fs::remove_file(&at_home).unwrap();
        let (lead, run) = it.start_heard().await;
        assert_eq!(lead.agent, "of-api", "the first project that has one");
        it.has_a_turn(&run).await;
        it.exits(&run).await;

        let away = it.app.home.path().join("away");
        fs::rename(api.path(), &away).unwrap();
        let error = it.try_start().await.unwrap_err();
        assert!(
            error.contains("its agent \"of-api\" is not there") && error.contains("api: "),
            "{error}"
        );
        let agent = if comes_back {
            fs::rename(&away, api.path()).unwrap();
            "of-api"
        } else {
            // One for all projects comes first in any case, so nobody has to wait.
            it.at_home("home", "");
            "home"
        };
        let (lead, next) = it.start().await;
        assert_eq!((lead.conversation, &*lead.agent), (1, agent));
        assert_eq!(next.option("--resume"), Some(run.session()));
    }
}

/// Another project that cannot be read has nothing to do with that.
#[tokio::test]
async fn a_conversation_waits_for_no_other_project_than_that_of_its_agent() {
    let (it, api) = Talks::shop();
    let at_home = it.app.nook.root().join("nook.toml");
    it.at_home("one", "");
    it.app
        .repo
        .write_nook_toml(&read(&at_home))
        .commit("an agent");
    fs::remove_file(&at_home).unwrap();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    it.exits(&run).await;
    it.at_home("two", "");
    it.app
        .repo
        .write_nook_toml(&read(&at_home))
        .commit("another agent");
    fs::remove_file(&at_home).unwrap();
    fs::rename(api.path(), it.app.home.path().join("away")).unwrap();
    let (lead, _run) = it.start().await;
    assert_eq!(lead.agent, "two");
}

#[tokio::test]
async fn a_stopped_project_does_not_keep_the_lead_of_its_group_from_starting() {
    let (it, _api) = Talks::shop();
    it.stop_projects().await;
    let (lead, _run) = it.start().await;
    assert_eq!(labels(&lead), ["api", "app"]);
}

#[tokio::test]
async fn before_a_message_each_copy_gets_its_last_commit_by_itself() {
    let (it, api, run) = shop().await;
    let old = api.head();
    let away = it.app.home.path().join("away");
    fs::rename(api.path(), &away).unwrap();
    let new = it.app.repo.write("new", "new\n").commit("new");
    let told = it.prompts(&run).await;
    let line = |name: &str| {
        let start = format!("- {name:?} in ");
        let found = told.lines().find(|line| line.starts_with(&start));
        found.unwrap_or_else(|| panic!("{told}")).to_owned()
    };
    assert!(line("app").ends_with(&format!("{new}.")), "{told}");
    let of_api = line("api");
    assert!(
        of_api.contains(&format!("{old}. This can be old. ")) && of_api.contains("up to date"),
        "{told}"
    );
    assert_eq!(read(it.copy_of("app").join("new")), "new\n");
    it.ends_turn(&run).await;

    fs::rename(&away, api.path()).unwrap();
    let new = api.write("new", "new\n").commit("new");
    let told = it.prompts(&run).await;
    assert!(
        told.contains(&new) && !told.contains("can be old"),
        "{told}"
    );
}

/// The limit is one for all copies together.
#[tokio::test]
async fn without_time_the_lead_is_told_which_copies_can_be_old() {
    let (it, api, run) = shop().await;
    let old = [api.head(), it.app.repo.head()];
    for repo in [&api, &it.app.repo] {
        repo.write("new", "new\n").commit("new");
    }
    let limit = it.app.scheduler.0.leads.message_limit();
    it.app.scheduler.0.leads.set_message_limit(Duration::ZERO);
    let told = it.prompts(&run).await;
    for commit in &old {
        let says = format!("{commit}. This can be old. Nook has not looked yet");
        assert!(told.contains(&says), "{told}");
    }
    let lead = it.show().await;
    assert!(lead.copies.iter().all(|it| it.why.is_some()), "{lead:?}");
    it.ends_turn(&run).await;

    it.app.scheduler.0.leads.set_message_limit(limit);
    let told = it.prompts(&run).await;
    for repo in [&api, &it.app.repo] {
        assert!(told.contains(&repo.head()), "{told}");
    }
    assert!(!told.contains("can be old"), "{told}");
    assert_eq!(it.show().await.said, [""; 0]);
}

/// An object of a repository for which Git waits, as on a disk that does not answer.
struct Stalled {
    object: PathBuf,
    kept: PathBuf,
    pipe: PathBuf,
}

impl Stalled {
    fn new(it: &Talks, repo: &TestRepo, object: &str) -> Self {
        let id = repo.git(&["rev-parse", object]);
        let object = repo.path().join(".git/objects");
        let it = Self {
            object: object.join(&id[..2]).join(&id[2..]),
            kept: it.app.home.path().join("kept"),
            pipe: it.app.home.path().join("pipe"),
        };
        fs::rename(&it.object, &it.kept).unwrap();
        let made = spawn::output(Command::new("mkfifo").arg(&it.object)).unwrap();
        assert!(made.status.success());
        it
    }

    /// Whether a Git waits now. That one goes on and finds that the object is broken.
    fn is_awaited(&self) -> bool {
        opens(&self.object, false).is_ok()
    }

    /// Brings the object back. No Git waits for the pipe as long as somebody has what this returns.
    fn ends(self) -> File {
        fs::rename(&self.object, &self.pipe).unwrap();
        fs::rename(&self.kept, &self.object).unwrap();
        opens(&self.pipe, true).unwrap()
    }
}

/// Opens a pipe to write to it, which fails if nobody `reads` it, not even whoever opens it.
fn opens(pipe: &Path, reads: bool) -> io::Result<File> {
    let nonblock = OFlags::NONBLOCK.bits().try_into().unwrap();
    let mut options = OpenOptions::new();
    options.read(reads).write(true).custom_flags(nonblock);
    options.open(pipe)
}

#[tokio::test]
async fn a_copy_that_takes_long_does_not_hold_up_a_message() {
    let (it, api, run) = shop().await;
    let old = api.head();
    api.write("slow", "slow\n").commit("slow");
    let stalled = Stalled::new(&it, &api, "HEAD:slow");
    let leads = &it.app.scheduler.0.leads;
    let limit = leads.message_limit();
    leads.set_message_limit(Duration::from_secs(2));

    // It is answered although the copy is not done, or this would wait until the test fails.
    let told = it.prompts(&run).await;

    let says = format!("{old}. This can be old. ");
    assert!(told.contains(&says), "{told}");
    // So is the next one, although Nook is still busy with the copy.
    let told = it.prompts(&run).await;
    assert!(told.starts_with("Nook is still busy with"), "{told}");
    assert!(!it.program().is_ending());
    let _pipe = stalled.ends();
    it.ends_turn(&run).await;
    it.app.scheduler.0.leads.set_message_limit(limit);
    let told = it.prompts(&run).await;
    assert!(told.contains(&api.head()), "{told}");
    assert_eq!(read(it.copy_of("api").join("slow")), "slow\n");
}

#[tokio::test]
async fn a_repository_that_does_not_answer_is_given_up_in_time() {
    let (it, api) = Talks::shop();
    let stalled = Stalled::new(&it, &api, "HEAD");
    let name = project("api");
    let look = it.app.scheduler.blocking(move |this| {
        let mut found = this.look_up([&name].into_iter(), Instant::now());
        found.remove(&name).unwrap().map(drop)
    });
    let error = look.await.unwrap_err().error.to_string();
    assert_eq!(error, "its repository did not answer in time");
    // The thread that waits for Git ends then, and so can the test.
    let pipe = stalled.ends();
    let name = project("api");
    let look = it.app.scheduler.blocking(move |this| {
        let mut found = this.look_up([&name].into_iter(), Instant::now() + DEADLINE);
        found.remove(&name).unwrap().map(|it| it.commit)
    });
    assert_eq!(look.await.unwrap(), api.head());
    drop(pipe);
}

/// Git would ask that repository again, and nothing limits that when the lead starts.
#[tokio::test]
async fn the_copy_of_a_repository_that_did_not_answer_stays_as_it_is() {
    let (it, api, run) = shop().await;
    let old = api.head();
    it.exits(&run).await;
    let mine = it.copy_of("api").join("mine");
    fs::write(&mine, "mine\n").unwrap();
    api.write("new", "new\n").commit("new");
    let stalled = Stalled::new(&it, &api, "HEAD");
    let (lead, mut record, name) = (it.lead.clone(), it.record(), project("api"));
    let of = name.clone();
    let look = it
        .app
        .scheduler
        .blocking(move |this| this.look_up([&of].into_iter(), Instant::now()));
    let latest = look.await;
    let _pipe = stalled.ends();
    let update = it.app.scheduler.blocking(move |this| {
        let settled = this.update_copy(&lead, &mut record, 1, &name, &latest[&name], &[]);
        (settled.unwrap(), record.copies[&name].behind.clone())
    });
    let (settled, behind) = update.await;
    assert_eq!((settled.commit, settled.caught), (Some(old), vec![]));
    assert!(behind.unwrap().contains("did not answer in time"));
    assert_eq!(read(mine), "mine\n");
}

#[tokio::test]
async fn what_the_lead_changes_in_a_copy_and_beside_them_is_kept_and_named() {
    let (it, _api, run) = shop().await;
    it.prompts(&run).await;
    run.does("echo x > api/new; echo y > app/new; echo z > CLAUDE.md")
        .await;
    it.ends_turn(&run).await;
    let lead = it.show().await;
    let changes: Vec<_> = { lead.changes.iter() }
        .map(|it| (it.label.as_deref(), &it.paths[..]))
        .collect();
    let new = ["new".to_owned()];
    assert_eq!(
        changes,
        [
            (Some("api"), &new[..]),
            (Some("app"), &new[..]),
            (None, &["CLAUDE.md".to_owned()][..])
        ]
    );
    let kept = lead.changes.iter().zip(["new", "new", "CLAUDE.md"]);
    let kept: Vec<_> = kept.map(|(it, name)| read(it.files.join(name))).collect();
    assert_eq!(kept, ["x\n", "y\n", "z\n"]);
    let copies = it.app.nook.lead_copies(&it.lead);
    for gone in ["api/new", "app/new", "CLAUDE.md"] {
        assert!(!copies.join(gone).exists(), "{gone}");
    }
    let told = it.prompts(&run).await;
    assert!(
        told.contains("- beside the copies: \"CLAUDE.md\"; kept in "),
        "{told}"
    );
}

/// The lead of a project cannot go on then, because its program works in the copy that is gone.
#[tokio::test]
async fn a_copy_that_somebody_deleted_is_made_again_while_the_lead_goes_on() {
    let (it, _api, run) = shop().await;
    fs::remove_dir_all(it.copy_of("api")).unwrap();
    let told = it.prompts(&run).await;
    assert!(!it.program().is_ending(), "{told}");
    assert!(told.contains("\napi: "), "{told}");
    assert_eq!(read(it.copy_of("api").join("readme")), "api\n");
}

/// Such as after a mistake in an edit by hand. The daemon still knows where the repositories are.
#[tokio::test]
async fn a_changed_copy_is_made_again_also_if_the_list_of_projects_cannot_be_read() {
    let (it, _api, run) = shop().await;
    it.has_a_turn(&run).await;
    run.does("echo x > api/new").await;
    let list = it.app.nook.projects_file();
    let before = fs::read(&list).unwrap();
    fs::write(&list, "[").unwrap();
    let told = it.prompts(&run).await;
    fs::write(&list, before).unwrap();
    assert!(told.contains("was not brought up to date"), "{told}");
    assert!(!it.copy_of("api").join("new").exists());
    assert_eq!(read(it.copy_of("api").join("readme")), "api\n");
}

/// The program works in that directory, and would find nothing under any path from there.
#[tokio::test]
async fn a_lead_does_not_go_on_if_somebody_deleted_all_its_copies() {
    let (it, _api, run) = shop().await;
    it.has_a_turn(&run).await;
    fs::remove_dir_all(it.app.nook.lead_copies(&it.lead)).unwrap();
    let told = it.prompts(&run).await;
    let why = "Nook ended the program of the lead, because somebody deleted the directory in which it \
               worked.";
    assert_eq!(told, why);
    it.until_over().await;
    let (lead, next) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(read(next.dir().join("api/readme")), "api\n");
}

#[tokio::test]
async fn what_a_project_forbids_holds_as_soon_as_nook_has_read_it_once() {
    let (it, api) = Talks::shop();
    let rule = "[[forbid]]\ncommands = [\"deploy\"]\nreason = \"r\"\n";
    api.write_nook_toml(rule).commit("a rule");
    let deploy = Operation::Command {
        command: "deploy".to_owned(),
    };
    let refuses = || matches!(it.program().answer(&deploy), Answer::Refuse(_));
    let away = it.app.home.path().join("away");
    fs::rename(api.path(), &away).unwrap();
    let (_, run) = it.start_heard().await;
    assert!(!refuses(), "nobody knows the rule yet");
    fs::rename(&away, api.path()).unwrap();
    it.has_a_turn(&run).await;
    assert!(refuses());
    it.exits(&run).await;

    // The copy is still there for the next one, which can read it.
    fs::rename(api.path(), &away).unwrap();
    let (lead, _run) = it.start().await;
    assert!(lead.copies[0].commit.is_some(), "{lead:?}");
    assert!(refuses());
}

/// The conversation knows how the project was before, and the group changed twice before Nook looked.
#[tokio::test]
async fn a_project_that_leaves_and_comes_back_at_once_ends_the_conversation_too() {
    for is_removed in [false, true] {
        let (it, api, run) = shop().await;
        it.has_a_turn(&run).await;
        let alone = it.seat().alone().await;
        if is_removed {
            let removes = it.app.scheduler.remove_project(project("api"));
            removes.await.unwrap();
            register(&it.app.nook, api.path(), None).unwrap();
        } else {
            it.leaves("api").await;
        }
        it.joins("api").await;
        drop(alone);
        it.until_over().await;

        let (lead, _run) = it.start().await;
        assert_eq!((lead.conversation, lead.copies.len()), (2, 2));
        let why = "The lead begins a new conversation, because api has left its group.";
        assert!(lead.said.contains(&why.to_owned()), "{:?}", lead.said);
        // It is over once.
        assert_eq!(it.show().await.conversation, 2);
        assert!(!it.program().is_ending());
        assert_eq!(it.seat().gone(), []);
    }
}

/// Only the daemon knows that it was away, so it must not wait for the next start: that can be of
/// another daemon.
#[tokio::test]
async fn a_conversation_that_nobody_is_in_ends_at_once_if_a_project_leaves_and_comes_back() {
    let (it, _api, run) = shop().await;
    it.has_a_turn(&run).await;
    it.exits(&run).await;
    let alone = it.seat().alone().await;
    it.leaves("api").await;
    it.joins("api").await;
    drop(alone);
    until("the conversation is over", || it.record().talk.is_none()).await;
}

/// Nobody may go on in a conversation that knows a project which its lead must not read anymore.
#[tokio::test]
async fn a_project_that_leaves_ends_the_conversation_and_its_changes_are_kept() {
    for (runs, daemon_dies) in [(true, false), (false, false), (true, true)] {
        let (mut it, _api) = Talks::shop();
        let (_, run) = it.start_heard().await;
        it.has_a_turn(&run).await;
        // It is in the middle of an answer.
        it.prompts(&run).await;
        run.does("echo x > api/new").await;
        if !runs {
            it.exits(&run).await;
        }
        if daemon_dies {
            it.kill_daemon().await;
            group::arrange(&it.app.nook, &project("api"), None, Some(ToGroup::None)).unwrap();
            it.start_daemon().await;
        } else {
            it.leaves("api").await;
        }
        until("the copy is gone", || {
            !it.copy_of("api").exists() && it.record().talk.is_none()
        })
        .await;
        drop(it.seat().alone().await);
        assert!(it.seat().program().is_none());
        assert!(!it.app.nook.lead_git(&it.lead, &project("api")).exists());
        assert!(it.copy_of("app").join("nook.toml").exists());
        assert_eq!(read(it.change(1, 1).join("new")), "x\n");

        let (lead, next) = it.start_heard().await;
        assert_eq!((lead.conversation, labels(&lead)), (2, vec!["app"]));
        let why = "The lead begins a new conversation, because api has left its group.";
        assert!(lead.said.contains(&why.to_owned()), "{:?}", lead.said);
        let kept = "What the lead changed in the conversation 1 is kept in ";
        assert!(
            lead.said.iter().any(|it| it.starts_with(kept)),
            "{:?}",
            lead.said
        );
        assert_eq!(next.option("--resume"), None);
        let told = it.prompts(&next).await;
        assert!(!told.contains("api"), "{told}");
        let leads = it.app.scheduler.leads().await.unwrap();
        assert_eq!(leads.last().unwrap().cleared, [1]);
        assert!(it.record().ended.contains_key(&1));
    }
}

#[tokio::test]
async fn what_the_lead_changed_in_the_copy_of_a_project_that_is_nowhere_anymore_is_named() {
    let (it, _api, run) = shop().await;
    it.exits(&run).await;
    let mine = it.copy_of("api").join("mine");
    fs::write(&mine, "mine\n").unwrap();
    unregister(&it.app.nook, &project("api")).unwrap();
    let (lead, mut record) = (it.lead.clone(), it.record());
    let looks = it.app.scheduler.blocking(move |this| {
        let settled = this.look_at(&lead, &mut record, 1, &project("api"), &[]);
        settled.unwrap()
    });
    let settled = looks.await;
    assert_eq!(settled.caught.len(), 1, "{settled:?}");
    // It is empty then, and nobody can make it again.
    assert_eq!(settled.commit, None);
    assert!(!mine.exists());
}

/// Nothing is left of it that the lead could read, only something of Nook's that cannot be deleted.
#[tokio::test]
async fn a_project_that_has_left_and_had_no_copy_keeps_the_lead_from_no_other_one() {
    let (it, _api) = Talks::shop();
    let in_the_way = it.app.nook.lead_gits(&it.lead).join("api");
    fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
    fs::write(&in_the_way, "").unwrap();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    it.exits(&run).await;
    it.leaves("api").await;
    let (lead, _run) = it.start().await;
    assert_eq!((lead.conversation, labels(&lead)), (2, vec!["app"]));
    assert_eq!(it.record().copies.into_keys().collect::<Vec<_>>(), [app()]);
}

/// Else the lead could still read it.
#[tokio::test]
async fn a_lead_does_not_start_beside_the_copy_of_a_project_that_has_left() {
    for is_cleared in [false, true] {
        let (it, _api) = Talks::shop();
        let (_, run) = it.start().await;
        it.exits(&run).await;
        if is_cleared {
            // No conversation knows the project then, but its copy is still there.
            it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
        }
        assert!(it.copy_of("api").exists());
        let git = it.app.nook.lead_git(&it.lead, &project("api"));
        fs::remove_dir_all(&git).unwrap();
        fs::write(&git, "").unwrap();
        it.leaves("api").await;
        let error = it.try_start().await.unwrap_err();
        assert!(error.contains(git.to_str().unwrap()), "{error}");
        // Still known, so that it goes with the next look.
        assert!(it.record().copies.contains_key(&project("api")));
        fs::remove_file(&git).unwrap();
        let (lead, _run) = it.start().await;
        assert_eq!(labels(&lead), ["app"]);
        assert!(!it.copy_of("api").exists());
    }
}

/// The start reads the group before its project leaves, and is done after that.
#[tokio::test]
async fn a_project_that_leaves_while_the_lead_starts_ends_that_program() {
    let (it, api) = Talks::shop();
    let stalled = Stalled::new(&it, &api, "HEAD");
    let (started, _pipe) = join!(it.try_start(), async {
        until("Git waits", || stalled.is_awaited()).await;
        it.leaves("api").await;
        stalled.ends()
    });
    let started = started.unwrap();
    assert_eq!(
        (started.conversation, labels(&started)),
        (1, vec!["api", "app"])
    );
    it.until_over().await;

    let lead = it.try_start().await.unwrap();
    assert_eq!((lead.conversation, labels(&lead)), (2, vec!["app"]));
    let why = "Nook ended the program of the lead, because api has left its group.";
    assert!(lead.said.contains(&why.to_owned()), "{:?}", lead.said);
    assert!(!it.copy_of("api").exists());
}

/// The hook can come before Nook has looked after the lead.
#[tokio::test]
async fn a_message_after_a_project_has_left_ends_the_program() {
    let (it, _api, run) = shop().await;
    group::arrange(&it.app.nook, &project("api"), None, Some(ToGroup::None)).unwrap();
    let told = it.prompts(&run).await;
    let why = "Nook ended the program of the lead, because api has left its group.";
    assert_eq!(told, why);
    it.until_over().await;
}

#[tokio::test]
async fn a_project_that_joins_is_there_from_the_next_start_on() {
    let (it, _api, run) = shop().await;
    it.has_a_turn(&run).await;
    it.adds("web");
    it.joins("web").await;
    let told = it.prompts(&run).await;
    assert!(!told.contains("web") && !it.program().is_ending(), "{told}");
    assert!(!it.copy_of("web").exists());
    // The same call would not be found there again.
    let error = adds(&it, &run, named("web", "call-1")).await.unwrap_err();
    assert!(error.contains("name one of \"api\", \"app\""), "{error}");
    assert_eq!(it.tasks("web"), []);
    let error = reads_with(&it, &run, Some("web"), None).await.unwrap_err();
    assert!(error.contains("name one of \"api\", \"app\""), "{error}");
    it.ends_turn(&run).await;
    it.exits(&run).await;

    let (lead, next) = it.start_heard().await;
    assert_eq!(
        (lead.conversation, labels(&lead)),
        (1, vec!["api", "app", "web"])
    );
    let joined = "The lead also reads web from now on, because it has joined the group.";
    assert!(lead.said.contains(&joined.to_owned()), "{:?}", lead.said);
    assert_eq!(next.option("--resume"), Some(run.session()));
    let told = it.prompts(&next).await;
    let says = "It has joined the group since this conversation began.";
    assert_eq!(told.matches(says).count(), 1, "{told}");
    assert_eq!(read(it.copy_of("web").join("readme")), "web\n");
}

#[tokio::test]
async fn a_lead_goes_with_its_group_and_what_it_said_and_changed_stays() {
    for removes_projects in [false, true] {
        let (it, _api, run) = shop().await;
        it.prompts(&run).await;
        run.does("echo said; echo x > api/new").await;
        if removes_projects {
            for name in ["api", "app"] {
                let removes = it.app.scheduler.remove_project(project(name));
                timeout(DEADLINE, removes).await.unwrap().unwrap();
            }
        } else {
            it.app.scheduler.remove_group(it.key()).await.unwrap();
        }
        let copies = it.app.nook.lead_copies(&it.lead);
        until("nothing is left", || {
            !copies.exists() && it.record().is_empty()
        })
        .await;
        assert!(it.seat().program().is_none());
        assert_eq!(read(it.change(1, 1).join("new")), "x\n");
        let logs = it.app.nook.lead_conversation(&it.lead, 1);
        let log = crate::task_log::agent_stdout(&logs);
        assert!(read(log).contains("said"));
        let leads = it.app.scheduler.leads().await.unwrap();
        assert!(leads.iter().all(|lead| lead.of != it.lead));
        let error = it.try_start().await.unwrap_err();
        assert_eq!(error, "there is no such group anymore");
    }
}

/// The daemon is killed right after the group is gone from the registry.
#[tokio::test]
async fn the_next_daemon_clears_up_after_a_group_that_is_gone() {
    let (mut it, _api) = Talks::shop();
    let (_, run) = it.start_heard().await;
    run.does("trap '' HUP; echo x > app/new").await;
    it.kill_daemon().await;
    group::remove(&it.app.nook, &it.key()).unwrap();
    it.start_daemon().await;
    drop(it.seat().alone().await);
    assert!(!it.app.nook.lead_copies(&it.lead).exists());
    assert!(it.record().is_empty());
    assert_eq!(read(it.change(1, 1).join("new")), "x\n");
}

#[tokio::test]
async fn another_name_of_the_group_or_of_a_project_changes_nothing_for_the_lead() {
    let (it, _api, run) = shop().await;
    it.has_a_turn(&run).await;
    let scheduler = &it.app.scheduler;
    let store = "store".parse().unwrap();
    scheduler.rename_group(it.key(), store).await.unwrap();
    let new = "My api".parse().unwrap();
    scheduler.rename_project(project("api"), new).await.unwrap();
    it.prompts(&run).await;
    assert!(!it.program().is_ending());
    it.ends_turn(&run).await;
    it.exits(&run).await;
    let (lead, next) = it.start_heard().await;
    assert_eq!(
        (lead.conversation, labels(&lead)),
        (1, vec!["My api", "app"])
    );
    assert_eq!(lead.said, [""; 0]);
    let told = it.prompts(&next).await;
    assert!(told.contains("the lead of the group \"store\""), "{told}");
    assert!(told.contains("- \"My api\" in "), "{told}");
}

#[tokio::test]
async fn the_lead_of_a_project_and_that_of_its_group_do_not_touch_each_other() {
    let (mut it, _api) = Talks::shop();
    let of_group = it.lead.clone();
    let (_, group_run) = it.start_heard().await;
    it.lead = lead_of_app();
    let (_, app_run) = it.start_heard().await;
    it.prompts(&app_run).await;
    app_run.does("echo mine > new").await;
    it.lead = of_group.clone();
    it.prompts(&group_run).await;
    group_run.does("echo ours > app/new").await;
    it.ends_turn(&group_run).await;
    assert_eq!(read(it.change(1, 1).join("new")), "ours\n");

    // Neither what ends one of them nor what the group does reaches the other.
    it.app.scheduler.clear_lead(of_group.clone()).await.unwrap();
    it.app.scheduler.remove_group(it.key()).await.unwrap();
    it.lead = lead_of_app();
    let lead = it.show().await;
    assert_eq!((lead.conversation, lead.is_running), (1, true));
    assert!(lead.changes.is_empty(), "{lead:?}");
    assert_eq!(read(it.copy().join("new")), "mine\n");
    it.ends_turn(&app_run).await;
    assert_eq!(read(it.change(1, 1).join("new")), "mine\n");
}

/// The daemon had made one copy and not the other when it was killed.
#[tokio::test]
async fn a_daemon_that_is_killed_between_two_copies_leaves_the_rest_to_the_next_talk() {
    let (mut it, _api) = Talks::shop();
    let (first, run) = it.start().await;
    it.exits(&run).await;
    it.kill_daemon().await;
    let mut record = it.record();
    record.copies.remove(&app());
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    fs::remove_dir_all(it.copy_of("app")).unwrap();
    fs::remove_dir_all(it.app.nook.lead_git(&it.lead, &app())).unwrap();
    it.start_daemon().await;

    let (lead, _run) = it.start().await;
    assert_eq!(lead, first);
    assert!(it.copy_of("app").join("nook.toml").exists());
}

#[tokio::test]
async fn a_task_of_the_lead_of_a_group_is_for_the_named_project_and_reads_all_of_them() {
    let (it, _api, run) = shop().await;
    it.prompts(&run).await;
    let answer = adds_with(&it, &run.secret(), named("api", "call-1")).await;
    let AddedTask { task, reason } = answer.unwrap();
    assert_eq!((&task.project, &*task.label), (&project("api"), "api"));
    assert!(!reason.contains("reads only"), "{reason}");
    assert_eq!(it.tasks("app"), []);
    let [made] = &it.tasks("api")[..] else {
        panic!("there is one task");
    };
    let reach = made.reach.as_ref().unwrap();
    let reads: Vec<_> = reach.projects.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(reads, ["api", "app"]);
    let by_lead = made.by_lead.as_ref().unwrap();
    assert_eq!((&by_lead.lead, &*by_lead.label), (&it.lead, "shop"));
    assert_eq!(by_lead.describe(), "from the lead of shop, conversation 1");

    // Each project has a task 1.
    let other = adds(&it, &run, named("app", "call-2")).await.unwrap();
    assert_eq!((other.id, &other.project), (task.id, &app()));
    assert_eq!(it.show().await.tasks, [task, other]);
}

#[tokio::test]
async fn the_lead_of_a_group_has_to_say_which_project_it_means() {
    let (it, _api, run) = shop().await;
    it.adds("web");
    it.prompts(&run).await;
    for (asks, why) in [
        (
            asked("call-1"),
            "has to name the `project` of a task, one of \"api\", \"app\"",
        ),
        (
            named("web", "call-1"),
            "no project that you read in the group shop is called \"web\"",
        ),
        (named("shop", "call-1"), "name one of \"api\", \"app\""),
    ] {
        let error = adds(&it, &run, asks).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    // Two are shown as `<name> · <directory>` then, and the bare name is none of them.
    let same = || "same".parse().unwrap();
    for name in ["api", "app"] {
        let renames = it.app.scheduler.rename_project(project(name), same());
        renames.await.unwrap();
    }
    let error = adds(&it, &run, named("same", "call-1")).await.unwrap_err();
    assert!(error.contains("or more than one is"), "{error}");
    let added = adds(&it, &run, named("app", "call-1")).await.unwrap();
    assert_eq!(added.project, app());
    assert!(it.tasks("api").is_empty() && it.tasks("web").is_empty());
}

#[tokio::test]
async fn the_lead_of_a_group_can_name_a_project_by_any_name_that_is_only_its_own() {
    let (it, _api) = Talks::shop();
    let _web = it.adds("web");
    let renames = async |name: &str, to: &str| {
        let renames = it
            .app
            .scheduler
            .rename_project(project(name), to.parse().unwrap());
        renames.await.unwrap();
    };
    renames("api", "My api").await;
    let (_, run) = it.start_heard().await;
    it.stop_projects().await;
    it.prompts(&run).await;
    // The name in Nook, which the directory of the copy has too.
    let added = adds(&it, &run, named("api", "call-1")).await.unwrap();
    assert_eq!(added.project, project("api"));
    // Both are shown with their directories from now on, and only one of them is in the group.
    renames("web", "My api").await;
    let added = adds(&it, &run, named("My api", "call-2")).await.unwrap();
    assert_eq!(added.project, project("api"));
}

/// The lead has read the first project under that name, and can mean it.
#[tokio::test]
async fn no_task_is_made_under_a_name_that_went_to_another_project_meanwhile() {
    let (it, _api, run) = shop().await;
    it.prompts(&run).await;
    let renames = async |name: &str, to: &str| {
        let renames = it
            .app
            .scheduler
            .rename_project(project(name), to.parse().unwrap());
        renames.await.unwrap();
    };
    renames("api", "old").await;
    renames("app", "api").await;
    let error = adds(&it, &run, named("api", "call-1")).await.unwrap_err();
    assert!(error.contains("is called \"old\" now"), "{error}");
    assert!(it.tasks("api").is_empty() && it.tasks("app").is_empty());
    // Only one project was ever called so.
    let added = adds(&it, &run, named("old", "call-1")).await.unwrap();
    assert_eq!(added.project, project("api"));

    it.ends_turn(&run).await;
    it.exits(&run).await;
    let (_, next) = it.start_heard().await;
    it.prompts(&next).await;
    let added = adds(&it, &next, named("api", "call-2")).await.unwrap();
    assert_eq!(added.project, app());
}

#[tokio::test]
async fn the_same_call_of_the_lead_of_a_group_makes_no_second_task() {
    let (mut it, _api, run) = shop().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    let added = adds(&it, &run, named("app", "call-1")).await.unwrap();
    // The daemon is killed before the lead gets the answer.
    it.kill_daemon().await;
    it.start_daemon().await;
    let (lead, run) = it.start_heard().await;
    assert_eq!((lead.conversation, &lead.tasks), (1, &vec![added.clone()]));
    it.prompts(&run).await;
    let again = adds(&it, &run, named("app", "call-1")).await.unwrap();
    assert_eq!(again, added);
    assert_eq!(it.tasks("app").len(), 1);
}

#[tokio::test]
async fn a_project_whose_tasks_cannot_be_read_keeps_the_lead_from_no_other_one() {
    let (it, _api) = Talks::shop();
    let (_, run) = it.start_heard().await;
    let stops = it.app.scheduler.stop_project(app(), None, false);
    stops.await.unwrap();
    let database = it.app.nook.database(&project("api"));
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, "this is no database, and long enough to be read").unwrap();
    let told = it.prompts(&run).await;
    let why = "Nook cannot tell now which tasks the lead has made for api: ";
    assert!(told.contains(why), "{told}");
    let added = adds(&it, &run, named("app", "call-1")).await.unwrap();
    assert_eq!(it.show().await.tasks, std::slice::from_ref(&added));
    let tasks = it.app.scheduler.lead_tasks(it.lead.clone(), 1);
    let (tasks, unread) = tasks.await.unwrap();
    assert_eq!(tasks, [added]);
    assert!(
        unread.len() == 1 && unread[0].starts_with("api: "),
        "{unread:?}"
    );
    let error = adds(&it, &run, named("api", "call-2")).await.unwrap_err();
    assert!(error.contains("database"), "{error}");
}

#[tokio::test]
async fn a_project_outside_the_group_whose_tasks_cannot_be_read_is_not_named() {
    let (it, _api, run) = shop().await;
    it.adds("web");
    let database = it.app.nook.database(&project("web"));
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, "this is no database, and long enough to be read").unwrap();
    it.prompts(&run).await;
    let added = adds(&it, &run, named("app", "call-1")).await.unwrap();
    let tasks = it.app.scheduler.lead_tasks(it.lead.clone(), 1);
    assert_eq!(tasks.await.unwrap(), (vec![added], vec![]));
}

/// The lead looked when the project was still in its group.
#[tokio::test]
async fn no_task_is_made_in_a_project_that_has_left_the_group_meanwhile() {
    let (it, _api, _run) = shop().await;
    let by_lead = ByLead {
        lead: it.lead.clone(),
        label: "shop".to_owned(),
        conversation: 1,
        call: "call-1".to_owned(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    };
    let makes = |name: &str| {
        let new = NewTask::new(project(name), Work::Prompt("Fix it.".to_owned()));
        let by_lead = Some(Box::new(by_lead.clone()));
        it.app.scheduler.request_by(new, None, by_lead)
    };
    group::arrange(&it.app.nook, &project("api"), None, Some(ToGroup::None)).unwrap();
    let error = makes("api").unwrap_err().to_string();
    assert!(
        error.contains("api is not in the group shop anymore"),
        "{error}"
    );
    assert_eq!(it.tasks("api"), []);
    // The last one has no other to read.
    assert_eq!(makes("app").unwrap().reach, None);
}

#[tokio::test]
async fn the_agent_of_a_task_that_cannot_read_the_others_gets_a_task_without_them() {
    let (it, _api) = Talks::shop();
    let toml = "[[agent]]\nname = \"plain\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";
    it.app.repo.write_nook_toml(toml).commit("an agent");
    let (_, run) = it.start_heard().await;
    it.stop_projects().await;
    it.prompts(&run).await;
    let mut asks = named("app", "call-1");
    let first = adds_with(&it, &run.secret(), asks.clone()).await.unwrap();
    let [made] = &it.tasks("app")[..] else {
        panic!("there is one task");
    };
    assert_eq!((made.agent.as_deref(), &made.reach), (Some("plain"), &None));
    let says = "reads only its own project";
    assert!(first.reason.contains(says), "{}", first.reason);
    "call-2".clone_into(&mut asks.call);
    asks.project_name = Some("api".to_owned());
    adds(&it, &run, asks).await.unwrap();
    assert!(it.tasks("api")[0].reach.is_some());
}

#[tokio::test]
async fn the_conversation_of_a_group_is_listed_cleared_and_read_like_that_of_a_project() {
    let (it, _api) = Talks::shop();
    let command = format!("`nook lead --group {}`", it.id());
    let clears = || it.app.scheduler.clear_lead(it.lead.clone());
    let error = clears().await.unwrap_err().to_string();
    let none = format!("nobody has talked with the lead of this group yet; {command} does");
    assert_eq!(error, none);
    let attaches = it
        .app
        .scheduler
        .attach_lead(it.lead.clone(), TerminalSize::DEFAULT);
    let error = attaches.await.unwrap_err().to_string();
    let none = format!("the lead of this group does not run; {command} starts it again");
    assert_eq!(error, none);

    let (_, run) = it.start_heard().await;
    it.stop_projects().await;
    it.prompts(&run).await;
    let added: LeadTask = adds(&it, &run, named("api", "call-1")).await.unwrap();
    let leads = it.app.scheduler.leads().await.unwrap();
    let of: Vec<_> = leads.iter().map(|lead| lead.of.clone()).collect();
    let api = LeadKey::Project(project("api"));
    assert_eq!(of, [api, lead_of_app(), it.lead.clone()]);
    let shop = &leads[2];
    assert_eq!(shop.label, "shop");
    let reads: Vec<_> = shop.reads.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(reads, ["api", "app"]);
    assert!(shop.lead.as_ref().unwrap().is_running);

    run.does("echo x > api/new").await;
    let cleared = clears().await.unwrap();
    assert_eq!(
        (cleared.conversation, &cleared.tasks[..]),
        (1, &[added.clone()][..])
    );
    assert_eq!(cleared.changes[0].label.as_deref(), Some("api"));
    let error = clears().await.unwrap_err().to_string();
    let none = "the last conversation with the lead of this group was cleared; ";
    assert!(
        error.starts_with(none) && error.contains(&command),
        "{error}"
    );
    let tasks = it.app.scheduler.lead_tasks(it.lead.clone(), 1);
    assert_eq!(tasks.await.unwrap(), (vec![added], vec![]));
}

/// Each project numbers its own tasks, and people read what the lead made in the order of that.
#[tokio::test]
async fn the_tasks_of_a_group_are_in_the_order_in_which_they_were_made() {
    let (it, _api, run) = shop().await;
    it.prompts(&run).await;
    let second = adds(&it, &run, named("api", "call-1")).await.unwrap();
    let first = adds(&it, &run, named("app", "call-2")).await.unwrap();
    let database = it.app.nook.database(&app());
    crate::store::fixture::update_events(&database, "recorded_at = 1");
    let made = vec![first, second];
    assert_eq!(it.show().await.tasks, made);

    // Whoever was there when somebody removed the group still gets their names.
    it.app.scheduler.remove_group(it.key()).await.unwrap();
    let tasks = |lead| it.app.scheduler.lead_tasks(lead, 1);
    assert_eq!(tasks(it.lead.clone()).await.unwrap(), (made, vec![]));
    let error = tasks(project("web").into()).await.unwrap_err().to_string();
    assert!(error.contains("web"), "{error}");
}

/// Else a group that somebody makes later would get the lead of the one before.
#[tokio::test]
async fn a_group_with_the_name_of_an_earlier_one_has_a_lead_of_its_own() {
    let (it, _api, _run) = shop().await;
    it.app.scheduler.remove_group(it.key()).await.unwrap();
    let projects: Vec<ProjectName> = vec![app()];
    let adds = it
        .app
        .scheduler
        .add_group("shop".parse().unwrap(), projects);
    let made = adds.await.unwrap();
    assert_ne!(made.group.id, it.id());
    let next = it.app.scheduler.start_lead(made.group.id.into()).await;
    let next = next.unwrap();
    assert_eq!((next.conversation, labels(&next)), (1, vec!["app"]));
}

/// The clone is another one with the same internal name then.
#[tokio::test]
async fn a_project_that_was_removed_and_added_again_is_in_the_group_only_if_somebody_says_so() {
    let (it, api) = Talks::shop();
    unregister(&it.app.nook, &project("api")).unwrap();
    register(&it.app.nook, api.path(), None).unwrap();
    let (lead, _run) = it.start().await;
    assert_eq!(labels(&lead), ["app"]);
}
