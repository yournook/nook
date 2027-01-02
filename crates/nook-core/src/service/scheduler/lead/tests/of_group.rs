use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TestRepo;

use super::*;
use crate::repository::project::group::{GroupId, ToGroup};

impl Talks {
    /// With the projects `app` and `api` in the group `shop`.
    async fn of_group() -> Self {
        let (home, toml) = with_script(&agents("kind = \"claude-code\"\n"));
        let app = App::in_home(home, "");
        fs::write(app.nook.config_file(), toml).unwrap();
        let api = TestRepo::init(app.home.path().join("api"));
        app.home.register_project("api", api.path());
        let projects = vec![app.project.clone(), "api".parse().unwrap()];
        let made = app.scheduler.add_group("shop".parse().unwrap(), projects);
        let of = LeadOf::Group(made.await.unwrap().group.id);
        Self { app, of }
    }

    fn id(&self) -> GroupId {
        let LeadOf::Group(id) = &self.of else {
            unreachable!("it is the lead of a group");
        };
        id.clone()
    }

    fn told(&self) -> String {
        fs::read_to_string(self.app.nook.group_dir(&self.id()).join("CLAUDE.md")).unwrap()
    }

    fn clone_of(&self, name: &str) -> String {
        self.app.home.path().join(name).display().to_string()
    }

    /// The directories after `--add-dir`.
    fn also(&self, run: usize) -> Vec<String> {
        let args = self.lines(run, "args").into_iter();
        let also = args.skip_while(|arg| arg != "--add-dir").skip(1);
        also.take_while(|arg| !arg.starts_with("--")).collect()
    }

    /// Takes `project` out of its group.
    async fn takes_out(&self, project: &str) -> Result<Option<String>, String> {
        let (scheduler, project) = (&self.app.scheduler, project.parse().unwrap());
        let taken = scheduler.arrange_project(project, None, Some(ToGroup::None));
        let taken = timeout(DEADLINE, taken).await.expect("it answers");
        let taken = taken.map_err(|error| describe(&error))?;
        Ok(taken.removed_group.map(|name| name.to_string()))
    }
}

#[tokio::test]
async fn the_lead_of_a_group_runs_in_its_own_directory_and_knows_every_clone() {
    let talks = Talks::of_group().await;
    talks.start(1).await;

    let dir = fs::canonicalize(talks.app.nook.group_dir(&talks.id())).unwrap();
    assert_eq!(talks.lines(1, "dir"), [dir.display().to_string()]);
    let clones = [talks.clone_of("api"), talks.clone_of("repo")];
    assert_eq!(talks.also(1), clones);
    let told = talks.told();
    assert!(told.contains("the group `shop`"), "{told}");
    for clone in clones {
        assert!(told.contains(&format!(": `{clone}`\n")), "{told}");
    }
    // It would stay as it is in the next start.
    assert_eq!(talks.option(1, "--append-system-prompt"), None);
    let settings = fs::read_to_string(talks.option(1, "--settings").unwrap()).unwrap();
    assert!(settings.contains("*nook* task approve *"), "{settings}");
    assert_eq!(talks.roles(), [Role::Lead { asks: true }]);
    assert!(!talks.app.nook.root().join("leads").exists());
}

#[tokio::test]
async fn the_conversation_goes_on_after_the_group_has_changed() {
    let mut talks = Talks::of_group().await;
    talks.start(1).await;
    talks.types("true").await;
    let id = talks.option(1, "--session-id");
    let key = GroupKey::Id(talks.id());
    let renamed = talks
        .app
        .scheduler
        .rename_group(key, "Market".parse().unwrap());
    renamed.await.unwrap();
    assert_eq!(talks.takes_out("api").await, Ok(None));
    let of_start = talks
        .app
        .scheduler
        .start_lead(talks.of.clone())
        .await
        .unwrap();
    assert_eq!(of_start.len(), 2, "the program is that of before");
    talks.types("exit").await;
    talks.until_over().await;

    let of_start = talks
        .app
        .scheduler
        .start_lead(talks.of.clone())
        .await
        .unwrap();
    assert_eq!(of_start, [talks.app.project.clone()]);
    talks.start(2).await;
    assert_eq!(talks.option(2, "--resume"), id);
    assert_eq!(talks.lines(2, "dir"), talks.lines(1, "dir"));
    assert_eq!(talks.also(2), [talks.clone_of("repo")]);
    let told = talks.told();
    assert!(told.contains("the group `Market`"), "{told}");
    assert!(!told.contains(&talks.clone_of("api")), "{told}");

    kill(&talks.app).await;
    restart(&mut talks.app).await;
    talks.start(3).await;
    assert_eq!(talks.option(3, "--resume"), id);
    assert!(talks.clear().await);
    assert!(!talks.app.nook.group_dir(&talks.id()).exists());
    talks.start(4).await;
    assert_eq!(talks.option(4, "--resume"), None);
}

#[tokio::test]
async fn a_lead_does_not_work_where_it_cannot_and_says_why() {
    let talks = Talks::of_group().await;
    let scheduler = &talks.app.scheduler;
    let why = Some("too expensive".to_owned());
    let stops = scheduler.stop_project(talks.app.project.clone(), why, false);
    stops.await.unwrap();
    let of_start = scheduler.start_lead(talks.of.clone()).await.unwrap();
    assert_eq!(of_start.len(), 2, "both are in the group");
    talks.start(1).await;
    assert_eq!(talks.also(1), [talks.clone_of("api")]);
    let told = talks.told();
    assert!(
        told.contains("now: `the project is stopped: too expensive`\n"),
        "{told}"
    );
    assert!(talks.clear().await);

    fs::remove_dir_all(talks.clone_of("api")).unwrap();
    let refused = talks.try_start().await.unwrap_err();
    for says in [
        "in no project of the group",
        "too expensive",
        "is not there",
    ] {
        assert!(refused.contains(says), "{refused}");
    }
}

#[tokio::test]
async fn the_lead_of_a_group_is_an_agent_of_the_person() {
    let talks = Talks::of_group().await;
    fs::write(talks.app.nook.config_file(), "").unwrap();
    talks.app.repo.write_nook_toml(&agents(""));
    talks.app.repo.commit("agents of the project");
    let refused = talks.try_start().await.unwrap_err();
    assert!(
        refused.ends_with("there is no [[agent]] in ~/.nook/nook.toml"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_group_goes_with_its_lead_unless_that_works() {
    let talks = Talks::of_group().await;
    talks.start(1).await;
    talks.works().await;
    let remove = || {
        let key = GroupKey::Id(talks.id());
        timeout(DEADLINE, talks.app.scheduler.remove_group(key))
    };
    let refused = remove().await.unwrap().unwrap_err().to_string();
    assert!(
        refused.contains("`nook lead clear --group='shop'`"),
        "{refused}"
    );
    assert_eq!(talks.takes_out("api").await, Ok(None));
    let refused = talks.takes_out("app").await.unwrap_err();
    assert!(refused.contains("nothing was changed"), "{refused}");
    let removed = talks
        .app
        .scheduler
        .remove_project(talks.app.project.clone());
    let refused = removed.await.unwrap_err().to_string();
    assert!(refused.contains("nothing was changed"), "{refused}");

    assert!(talks.clear().await);
    talks.start(2).await;
    talks.is_quiet();
    let notes = talks.app.nook.group_dir(&talks.id()).join("notes.md");
    fs::write(&notes, "what the lead wrote").unwrap();
    assert_eq!(talks.takes_out("app").await, Ok(Some("shop".to_owned())));
    assert_eq!(talks.roles(), []);
    assert!(!talks.app.nook.lead(&talks.of).exists());
    assert!(notes.exists());
    let refused = talks.try_start().await.unwrap_err();
    assert!(refused.contains("was removed"), "{refused}");
}

#[tokio::test]
async fn nothing_is_touched_where_a_link_leads_to() {
    let talks = Talks::of_group().await;
    let dir = talks.app.nook.group_dir(&talks.id());
    let clone = talks.app.home.path().join("api");
    for name in ["CLAUDE.md", "AGENTS.md"] {
        fs::write(clone.join(name), "of the project").unwrap();
    }
    let is_untouched = || {
        ["CLAUDE.md", "AGENTS.md"]
            .iter()
            .all(|name| fs::read_to_string(clone.join(name)).unwrap() == "of the project")
    };
    talks.start(1).await;
    talks.types("exit").await;
    talks.until_over().await;
    fs::remove_dir_all(&dir).unwrap();
    symlink(&clone, &dir).unwrap();

    let refused = talks.try_start().await.unwrap_err();
    let says = format!(
        "{} is not a directory, so nook does not touch it",
        dir.display()
    );
    assert!(refused.contains(&says), "{refused}");
    assert!(is_untouched());

    assert!(talks.clear().await);
    assert!(fs::symlink_metadata(&dir).is_err(), "only the link is gone");
    assert!(is_untouched());
}

#[tokio::test]
async fn a_conversation_ends_also_if_its_directory_cannot_be_cleared() {
    let talks = Talks::of_group().await;
    talks.start(1).await;
    let dir = talks.app.nook.group_dir(&talks.id());
    let set_mode = |mode| fs::set_permissions(&dir, Permissions::from_mode(mode)).unwrap();
    set_mode(0o500);

    assert!(talks.clear().await);
    assert!(dir.join("CLAUDE.md").exists());
    assert!(!talks.app.nook.lead(&talks.of).exists());
    set_mode(0o700);
    talks.start(2).await;
    assert_eq!(talks.option(2, "--resume"), None);
}

#[tokio::test]
async fn who_has_to_give_up_a_conversation_is_told_a_command_that_is_safe_to_paste() {
    let talks = Talks::of_group().await;
    let nook = &talks.app.nook;
    let key = GroupKey::Id(talks.id());
    let renamed = { &talks.app.scheduler }.rename_group(key, "Mika's; `id`".parse().unwrap());
    renamed.await.unwrap();
    fs::create_dir_all(nook.account_home("0000000a".to_owned().try_into().unwrap())).unwrap();
    let account = "[chosen]\nclaude-code = \"0000000a\"\n[[account]]\nid = \"0000000a\"\n\
                   kind = \"claude-code\"\nname = \"work\"\n";
    fs::write(nook.accounts_file(), account).unwrap();
    talks.start(1).await;
    talks.types("true").await;
    talks.types("exit").await;
    talks.until_over().await;
    fs::write(nook.accounts_file(), "").unwrap();

    let refused = talks.try_start().await.unwrap_err();
    let says = r"`nook lead clear --group='Mika'\''s; `id`'` gives up its conversation";
    assert!(refused.contains(says), "{refused}");
}

/// Protects `docs/security-model.md#what-nook-protects`.
#[tokio::test]
async fn a_project_that_leaves_the_group_is_watched_as_long_as_the_lead_of_the_group_works() {
    let talks = Talks::of_group().await;
    let api_repo = TestRepo::at(talks.clone_of("api"));
    api_repo.set_user();
    api_repo.write("code", "").commit("first");
    talks.start(1).await;
    assert_eq!(talks.takes_out("api").await, Ok(None));
    let api: ProjectName = "api".parse().unwrap();
    // A task of it has ended.
    talks.app.scheduler.look_at_gates_after(&api).await;
    let gate = "[[gate]]\\nname = \"test\"\\ncommand = \"true\"\\n";
    let commits = format!(
        "(cd '{}'; printf '{gate}' > nook.toml; git add nook.toml; git commit -q -m own)",
        talks.clone_of("api")
    );
    talks.types(&commits).await;
    talks.types("exit").await;
    let stop = || {
        let store = talks.app.scheduler.0.stores.create(&api).unwrap();
        store.stop().unwrap()
    };
    until("the project is stopped", || stop().is_some()).await;
    let reason = stop().unwrap().reason.unwrap();
    assert!(
        reason.contains("in the branch main here counts instead of that of commit "),
        "{reason}"
    );
}
