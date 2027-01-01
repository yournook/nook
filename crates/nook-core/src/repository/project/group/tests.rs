use std::fs;

use nook_test_support::TempHome;

use super::{GroupKey, GroupName, ProjectGroup, ToGroup, add, arrange, remove, rename};
use crate::Error;
use crate::repository::project::{ProjectName, Registry, unregister};
use crate::system::paths;
use crate::system::paths::NookDir;

struct Fixture {
    nook: NookDir,
    _home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        paths::create(&nook).unwrap();
        let entries = ["app", "web", "api", "docs"].iter().enumerate();
        let entries = entries.map(|(at, name)| {
            format!("[projects.{name}]\ngit_dir = \"/src/{name}/.git\"\nadded_at_ms = {at}\n")
        });
        fs::write(nook.projects_file(), entries.collect::<String>()).unwrap();
        Self { nook, _home: home }
    }

    fn groups(&self) -> Vec<String> {
        let groups = Registry::load(&self.nook).unwrap().groups().into_iter();
        let said = groups.map(|group| {
            let projects: Vec<_> = group.projects.iter().map(ProjectName::as_str).collect();
            format!("{}: {}", group.name, projects.join(" "))
        });
        said.collect()
    }

    fn add(&self, group: &str, projects: &[&str]) -> Result<Vec<String>, String> {
        let projects: Vec<_> = projects.iter().map(|it| project(it)).collect();
        let added = add(&self.nook, name(group), &projects, &mut |_| Ok(()));
        let (added, gone) = added.map_err(|error| error.to_string())?;
        assert_eq!(added.name, name(group));
        Ok(gone.iter().map(ToString::to_string).collect())
    }

    fn arrange(&self, it: &str, to: ToGroup) -> Result<Option<String>, String> {
        let gone = arrange(&self.nook, &project(it), None, Some(to), &mut |_| Ok(()));
        let gone = gone.map_err(|error| error.to_string())?;
        Ok(gone.map(|name| name.to_string()))
    }

    fn text(&self) -> String {
        fs::read_to_string(self.nook.projects_file()).unwrap()
    }

    fn projects(&self) -> usize {
        Registry::load(&self.nook).unwrap().projects().count()
    }
}

fn name(name: &str) -> GroupName {
    name.parse().unwrap()
}

fn project(name: &str) -> ProjectName {
    name.parse().unwrap()
}

fn called(name: &str) -> GroupKey {
    GroupKey::Name(name.to_owned())
}

#[test]
fn groups_stand_where_their_first_project_was_added_and_so_do_the_projects_in_them() {
    let it = Fixture::new();
    assert_eq!(it.groups().len(), 0);

    it.add("late", &["docs"]).unwrap();
    it.add("shop", &["api", "app"]).unwrap();

    assert_eq!(it.groups(), ["shop: app api", "late: docs"]);
    assert_eq!(it.projects(), 4);
}

#[test]
fn a_group_needs_a_project_that_there_is() {
    let it = Fixture::new();
    let before = it.text();

    assert!(it.add("shop", &[]).unwrap_err().contains("at least one"));
    assert!(it.add("shop", &["app", "ghost"]).is_err());

    assert_eq!(it.text(), before, "nothing is half done");
}

#[test]
fn a_group_whose_last_project_leaves_is_removed_and_named() {
    let it = Fixture::new();
    it.add("shop", &["app", "api"]).unwrap();

    assert_eq!(it.arrange("api", ToGroup::None), Ok(None));
    assert_eq!(it.groups(), ["shop: app"]);
    assert_eq!(
        it.arrange("app", ToGroup::None),
        Ok(Some("shop".to_owned()))
    );

    assert!(!it.text().contains("group"), "{}", it.text());
    assert_eq!(it.projects(), 4);
    it.add("one", &["app"]).unwrap();
    it.add("two", &["web"]).unwrap();
    let to_two = ToGroup::Existing(called("two"));
    assert_eq!(it.arrange("app", to_two), Ok(Some("one".to_owned())));
    assert_eq!(it.add("three", &["app", "web"]).unwrap(), ["two"]);
    assert_eq!(it.groups(), ["three: app web"]);
}

#[test]
fn a_removed_project_leaves_its_group_and_comes_back_without_it() {
    let it = Fixture::new();
    it.add("shop", &["app", "api"]).unwrap();

    let (_, gone) = unregister(&it.nook, &project("app"), &mut |_| Ok(())).unwrap();
    assert_eq!(gone, None);
    assert_eq!(it.groups(), ["shop: api"]);
    let (_, gone) = unregister(&it.nook, &project("api"), &mut |_| Ok(())).unwrap();

    assert_eq!(gone, Some(name("shop")));
    assert!(!it.text().contains("group"), "{}", it.text());
}

#[test]
fn removing_a_group_keeps_its_projects_and_the_other_groups() {
    let it = Fixture::new();
    it.add("shop", &["app", "api"]).unwrap();
    it.add("site", &["web"]).unwrap();

    let removed = remove(&it.nook, &called("shop"), &mut |_| Ok(())).unwrap();

    assert_eq!(removed.projects, [project("app"), project("api")]);
    assert_eq!(it.groups(), ["site: web"]);
    assert_eq!(it.projects(), 4);
    let again = remove(&it.nook, &GroupKey::Id(removed.id), &mut |_| Ok(())).unwrap_err();
    assert_eq!(again.to_string(), "this group was removed meanwhile");
}

#[test]
fn a_renamed_group_keeps_its_internal_name_and_its_projects() {
    let it = Fixture::new();
    it.add("shop", &["app", "api"]).unwrap();
    it.add("site", &["web"]).unwrap();

    let (old, new) = rename(&it.nook, &called("shop"), name("Shop")).unwrap();

    assert_eq!((old.id, old.name), (new.id.clone(), name("shop")));
    assert_eq!(it.groups(), ["Shop: app api", "site: web"]);
    let taken = rename(&it.nook, &GroupKey::Id(new.id), name("SITE")).unwrap_err();
    assert_eq!(taken.to_string(), "there is a group \"site\" already");
    assert_eq!(it.groups(), ["Shop: app api", "site: web"]);
}

#[test]
fn the_name_and_the_group_of_a_project_change_in_one_step() {
    let it = Fixture::new();
    it.add("shop", &["app"]).unwrap();
    let shown = || {
        let registry = Registry::load(&it.nook).unwrap();
        registry.find_by_name(&project("api")).unwrap().display_name
    };
    let change = |name: &str, to| {
        arrange(
            &it.nook,
            &project("api"),
            Some(name.parse().unwrap()),
            to,
            &mut |_| Ok(()),
        )
    };

    let taken = change("API", Some(ToGroup::New(name("shop")))).unwrap_err();
    assert_eq!(taken.to_string(), "there is a group \"shop\" already");
    assert_eq!(shown().as_str(), "api", "neither is done");

    change("API", Some(ToGroup::New(name("back")))).unwrap();
    assert_eq!(shown().as_str(), "API");
    assert_eq!(it.groups(), ["shop: app", "back: api"]);
    change("Api", None).unwrap();
    assert_eq!(it.groups(), ["shop: app", "back: api"]);
    it.arrange("api", ToGroup::Existing(called("shop")))
        .unwrap();
    assert_eq!(shown().as_str(), "Api");
    assert_eq!(it.groups(), ["shop: app api"]);
    assert!(arrange(&it.nook, &project("ghost"), None, None, &mut |_| Ok(())).is_err());
}

#[test]
fn a_group_is_found_by_what_a_person_types_and_a_mistake_says_which_there_are() {
    let it = Fixture::new();
    let to = |group: &str| it.arrange("api", ToGroup::Existing(called(group)));
    assert_eq!(
        to("shop").unwrap_err(),
        "there is no group \"shop\"; there is none yet; to make one, run \
         `nook group add \"shop\"` in a project"
    );
    it.add("My Shop", &["app"]).unwrap();
    it.add("site", &["web"]).unwrap();
    let id = Registry::load(&it.nook).unwrap().groups()[0].id.to_string();

    for known in ["My Shop", "my  shop", &id] {
        to(known).unwrap();
        assert_eq!(it.groups(), ["My Shop: app api", "site: web"], "{known}");
        it.arrange("api", ToGroup::None).unwrap();
    }
    let unknown = to("shpo").unwrap_err();
    assert!(
        unknown.starts_with("there is no group \"shpo\"; the groups are \"My Shop\", \"site\";"),
        "{unknown}"
    );
}

#[test]
fn what_nook_does_not_know_of_a_group_stays_and_a_group_without_a_project_is_not_shown() {
    let it = Fixture::new();
    let more = "[groups.g1]\nname = \"shop\"\ncolor = \"red\"\n[groups.g2]\nname = \"old\"\n";
    let grouped = |project: &str, group: &str| {
        let entry = format!("[projects.{project}]\n");
        it.text()
            .replace(&entry, &format!("{entry}group = \"{group}\"\n"))
    };
    fs::write(it.nook.projects_file(), grouped("app", "g1") + more).unwrap();
    fs::write(it.nook.projects_file(), grouped("web", "nowhere")).unwrap();
    assert_eq!(it.groups(), ["shop: app"]);

    rename(&it.nook, &called("shop"), name("Shop")).unwrap();

    assert!(it.text().contains("color = \"red\""), "{}", it.text());
    assert_eq!(it.add("old", &["api"]).unwrap(), [""; 0]);
    // The new one has a random ID, which can have `g2` in it.
    assert!(!it.text().contains("[groups.g2]"), "{}", it.text());
    assert_eq!(it.groups(), ["Shop: app", "old: api"]);
}

#[test]
fn nothing_changes_if_a_group_may_not_go() {
    let it = Fixture::new();
    it.add("shop", &["app"]).unwrap();
    it.add("site", &["web", "docs"]).unwrap();
    let before = it.text();
    let refuse = |group: &ProjectGroup| Err(Error::other(format!("{} stays", group.name)));
    let (app, shop) = (project("app"), called("shop"));
    let to_site = || Some(ToGroup::Existing(called("site")));

    let refused = [
        remove(&it.nook, &shop, &mut { refuse }).map(drop),
        arrange(&it.nook, &app, None, to_site(), &mut { refuse }).map(drop),
        add(
            &it.nook,
            name("new"),
            &[app.clone(), project("web")],
            &mut { refuse },
        )
        .map(drop),
        unregister(&it.nook, &app, &mut { refuse }).map(drop),
    ];

    for refused in refused {
        assert_eq!(refused.unwrap_err().to_string(), "shop stays");
    }
    assert_eq!(it.text(), before);
    // Nobody is asked about one that keeps a project.
    unregister(&it.nook, &project("web"), &mut { refuse }).unwrap();
}
