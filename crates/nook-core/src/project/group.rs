//! Groups of projects, in the project registry.
//!
//! ```toml
//! [groups.group-k3x9]
//! name = "Shop"
//!
//! [projects.my-app-k3x9]
//! git_dir = "/Users/me/src/my-app/.git"
//! group = "group-k3x9"
//! ```
//!
//! The project says in which group it is, so it cannot be in two. The key of a group never
//! changes, so that what a client remembers of it survives a new name. A group has at least
//! one registered project: every change here removes those that have none left, and one that
//! an older nook or a person left behind is not shown.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use toml::Table;
use unicode_normalization::UnicodeNormalization;

use super::{DisplayName, Project, ProjectName, Registry, random_suffix};
use crate::Error;
use crate::paths::NookDir;
use crate::text::is_invisible;

/// What nook calls being in no group, which no group can be called.
pub const NO_GROUP: &str = "no group";

/// The internal name of a group, by the same rules as that of a project.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(ProjectName);

impl FromStr for GroupId {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self, Error> {
        id.parse().map(Self)
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The name of a group as people see it, without the spaces around it. It has something to
/// see and no control character, and no two groups have names that look the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct GroupName(String);

impl GroupName {
    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether a person could take `other` for this name.
    #[must_use]
    pub fn looks_like(&self, other: &str) -> bool {
        look(&self.0) == look(other)
    }
}

/// What `name` has in common with every name that looks like it: upper and lower case, full
/// and half width, an accent of its own or in the letter, the number of spaces, and characters
/// that nobody sees make no difference. Letters of two scripts that share a shape do.
fn look(name: &str) -> String {
    let seen: String = name
        .nfkc()
        .filter(|&char| !is_invisible(char))
        // To upper case first, because some letters have two lower case forms.
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfkc()
        .collect();
    seen.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl FromStr for GroupName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let name = name.trim();
        let invalid = |reason| {
            Err(Error::other(format!(
                "invalid group name {name:?}: {reason}"
            )))
        };
        let look = look(name);
        if name.chars().any(char::is_control) {
            invalid("it contains a control character")
        } else if look.is_empty() {
            invalid("it is blank")
        } else if look == NO_GROUP {
            invalid("that is what a project without a group says")
        } else {
            Ok(Self(name.to_owned()))
        }
    }
}

impl TryFrom<String> for GroupName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
    }
}

impl fmt::Display for GroupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A group, and the projects in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectGroup {
    pub id: GroupId,
    pub name: GroupName,
    /// In the order in which they were added to nook. There is at least one.
    pub projects: Vec<ProjectName>,
}

/// How a client names a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKey {
    Id(GroupId),
    /// What a person calls it. It only has to look like the name, or be the internal one.
    Name(String),
}

/// Where a project goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToGroup {
    /// Into a group that there is.
    Existing(GroupKey),
    /// Into a new group with this name.
    New(GroupName),
    /// Out of its group.
    None,
}

/// One group in `projects.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct GroupEntry {
    name: GroupName,
    #[serde(flatten)]
    unknown: Table,
}

impl Registry {
    /// Every group, in the order in which the first project of each was added.
    #[must_use]
    pub fn groups(&self) -> Vec<ProjectGroup> {
        let mut groups: Vec<ProjectGroup> = Vec::new();
        for Project { name, .. } in self.in_order_added() {
            let id = self.projects[&name].group.as_ref();
            let Some((id, entry)) = id.and_then(|id| self.groups.get_key_value(id)) else {
                continue;
            };
            match groups.iter_mut().find(|group| group.id == *id) {
                Some(group) => group.projects.push(name),
                None => groups.push(ProjectGroup {
                    id: id.clone(),
                    name: entry.name.clone(),
                    projects: vec![name],
                }),
            }
        }
        groups
    }

    /// The group that `key` names.
    fn find_group(&self, key: &GroupKey) -> Result<ProjectGroup, Error> {
        let groups = self.groups();
        let name = match key {
            GroupKey::Id(id) => {
                let found = groups.into_iter().find(|group| group.id == *id);
                return found.ok_or_else(|| Error::other("this group was removed meanwhile"));
            }
            GroupKey::Name(name) => name,
        };
        let known: Vec<_> = { groups.iter() }
            .map(|group| format!("{:?}", group.name.as_str()))
            .collect();
        { groups.into_iter() }
            .find(|group| group.name.looks_like(name) || group.id.0.as_str() == name)
            .ok_or_else(|| {
                let there_are = if known.is_empty() {
                    "there is none yet".to_owned()
                } else {
                    format!("the groups are {}", known.join(", "))
                };
                Error::other(format!(
                    "there is no group {name:?}; {there_are}; to make one, run \
                     `nook group add {name:?}` in a project"
                ))
            })
    }

    /// Refuses `name` if a group other than `own` has one that looks the same.
    fn ensure_free(&self, name: &GroupName, own: Option<&GroupId>) -> Result<(), Error> {
        let groups = self.groups().into_iter();
        let mut others = groups.filter(|group| Some(&group.id) != own);
        match others.find(|group| group.name.looks_like(name.as_str())) {
            Some(other) => Err(Error::other(format!(
                "there is a group {:?} already",
                other.name.as_str()
            ))),
            None => Ok(()),
        }
    }

    fn insert_group(&mut self, name: GroupName) -> Result<GroupId, Error> {
        self.ensure_free(&name, None)?;
        let id = loop {
            let id: GroupId = format!("group-{}", random_suffix()).parse()?;
            if !self.groups.contains_key(&id) {
                break id;
            }
        };
        let unknown = Table::new();
        self.groups.insert(id.clone(), GroupEntry { name, unknown });
        Ok(id)
    }

    /// Does `change`, and removes the groups that have no project then. Returns their names.
    pub(super) fn regroup<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<(T, Vec<GroupName>), Error> {
        let before = self.groups();
        let done = change(self)?;
        let left = self.groups();
        let is_left = |id: &GroupId| left.iter().any(|group| group.id == *id);
        self.groups.retain(|id, _| is_left(id));
        let gone = before.into_iter().filter(|group| !is_left(&group.id));
        Ok((done, gone.map(|group| group.name).collect()))
    }

    fn take_out(&mut self, group: &ProjectGroup) -> Result<(), Error> {
        for project in &group.projects {
            self.update(project, |entry| entry.group = None)?;
        }
        Ok(())
    }
}

/// Makes a group of `projects`, which leave the groups that they were in. Returns it, and the
/// names of the groups that lost their last project and are gone.
///
/// # Errors
///
/// Fails without a project, if there is no such project, if another group has a name that looks
/// the same, and if the registry cannot be read or written.
pub fn add(
    nook: &NookDir,
    name: GroupName,
    projects: &[ProjectName],
) -> Result<(ProjectGroup, Vec<GroupName>), Error> {
    if projects.is_empty() {
        return Err(Error::other("a group needs at least one project"));
    }
    Registry::change(nook, |registry| {
        let (id, gone) = registry.regroup(|registry| {
            let id = registry.insert_group(name)?;
            for project in projects {
                registry.update(project, |entry| entry.group = Some(id.clone()))?;
            }
            Ok(id)
        })?;
        Ok((registry.find_group(&GroupKey::Id(id))?, gone))
    })
}

/// Gives the group `key` another name. Returns it as it was and as it is.
///
/// # Errors
///
/// Fails if there is no such group, if another one has a name that looks the same, and if the
/// registry cannot be read or written.
pub fn rename(
    nook: &NookDir,
    key: &GroupKey,
    name: GroupName,
) -> Result<(ProjectGroup, ProjectGroup), Error> {
    Registry::change(nook, |registry| {
        let old = registry.find_group(key)?;
        registry.ensure_free(&name, Some(&old.id))?;
        let new = ProjectGroup {
            name,
            ..old.clone()
        };
        let entry = registry.groups.entry(new.id.clone());
        entry.and_modify(|entry| entry.name = new.name.clone());
        Ok((old, new))
    })
}

/// Removes the group `key`, whose projects are then in none. Nothing else changes. Returns the
/// group as it was.
///
/// # Errors
///
/// Fails if there is no such group, and if the registry cannot be read or written.
pub fn remove(nook: &NookDir, key: &GroupKey) -> Result<ProjectGroup, Error> {
    Registry::change(nook, |registry| {
        let group = registry.find_group(key)?;
        registry.regroup(|registry| registry.take_out(&group))?;
        Ok(group)
    })
}

/// Changes the display name of `project`, its group, or both in one step. What is `None` stays.
/// Returns the name of the group that lost its last project and is gone, if one did.
///
/// # Errors
///
/// Fails if there is no such project or group, if a new group would look like another one, and
/// if the registry cannot be read or written.
pub fn arrange(
    nook: &NookDir,
    project: &ProjectName,
    name: Option<DisplayName>,
    to: Option<ToGroup>,
) -> Result<Option<GroupName>, Error> {
    Registry::change(nook, |registry| {
        let ((), gone) = registry.regroup(|registry| {
            let group = match to {
                None => registry.find_by_name(project).map(|_| None)?,
                Some(ToGroup::None) => Some(None),
                Some(ToGroup::New(name)) => Some(Some(registry.insert_group(name)?)),
                Some(ToGroup::Existing(key)) => Some(Some(registry.find_group(&key)?.id)),
            };
            registry.update(project, |entry| {
                entry.name = name.or(entry.name.take());
                if let Some(group) = group {
                    entry.group = group;
                }
            })?;
            Ok(())
        })?;
        Ok(gone.into_iter().next())
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nook_test_support::TempHome;

    use super::{GroupKey, GroupName, ToGroup, add, arrange, remove, rename};
    use crate::paths::NookDir;
    use crate::project::{ProjectName, Registry, unregister};

    /// Four projects, which were added in the order `app`, `web`, `api`, `docs`.
    struct Fixture {
        nook: NookDir,
        _home: TempHome,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let nook = NookDir::new(home.nook_dir());
            nook.create().unwrap();
            let entries = ["app", "web", "api", "docs"].iter().enumerate();
            let entries = entries.map(|(at, name)| {
                format!("[projects.{name}]\ngit_dir = \"/src/{name}/.git\"\nadded_at_ms = {at}\n")
            });
            fs::write(nook.projects_file(), entries.collect::<String>()).unwrap();
            Self { nook, _home: home }
        }

        /// Each group as `name: its projects`.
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
            let added = add(&self.nook, name(group), &projects);
            let (added, gone) = added.map_err(|error| error.to_string())?;
            assert_eq!(added.name, name(group));
            Ok(gone.iter().map(ToString::to_string).collect())
        }

        fn arrange(&self, it: &str, to: ToGroup) -> Result<Option<String>, String> {
            let gone = arrange(&self.nook, &project(it), None, Some(to));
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
        // Also when it goes to another one, or a new one takes it.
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

        let (_, gone) = unregister(&it.nook, &project("app")).unwrap();
        assert_eq!(gone, None);
        assert_eq!(it.groups(), ["shop: api"]);
        let (_, gone) = unregister(&it.nook, &project("api")).unwrap();

        assert_eq!(gone, Some(name("shop")));
        assert!(!it.text().contains("group"), "{}", it.text());
    }

    #[test]
    fn removing_a_group_keeps_its_projects_and_the_other_groups() {
        let it = Fixture::new();
        it.add("shop", &["app", "api"]).unwrap();
        it.add("site", &["web"]).unwrap();

        let removed = remove(&it.nook, &called("shop")).unwrap();

        assert_eq!(removed.projects, [project("app"), project("api")]);
        assert_eq!(it.groups(), ["site: web"]);
        assert_eq!(it.projects(), 4);
        let again = remove(&it.nook, &GroupKey::Id(removed.id)).unwrap_err();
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
        let change =
            |name: &str, to| arrange(&it.nook, &project("api"), Some(name.parse().unwrap()), to);

        let taken = change("API", Some(ToGroup::New(name("shop")))).unwrap_err();
        assert_eq!(taken.to_string(), "there is a group \"shop\" already");
        assert_eq!(shown().as_str(), "api", "neither is done");

        change("API", Some(ToGroup::New(name("back")))).unwrap();
        assert_eq!(shown().as_str(), "API");
        assert_eq!(it.groups(), ["shop: app", "back: api"]);
        // What is not given stays.
        change("Api", None).unwrap();
        assert_eq!(it.groups(), ["shop: app", "back: api"]);
        it.arrange("api", ToGroup::Existing(called("shop")))
            .unwrap();
        assert_eq!(shown().as_str(), "Api");
        assert_eq!(it.groups(), ["shop: app api"]);
        assert!(arrange(&it.nook, &project("ghost"), None, None).is_err());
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
            unknown
                .starts_with("there is no group \"shpo\"; the groups are \"My Shop\", \"site\";"),
            "{unknown}"
        );
    }

    #[test]
    fn names_that_look_the_same_are_the_same() {
        let shop = name("Café Shop");
        for same in [
            "café shop",
            " CAFÉ  SHOP ",
            "Cafe\u{301} Shop",
            "Ｃａｆé\u{3000}Ｓｈｏｐ",
            "Caf\u{200b}é Shop\u{202e}",
        ] {
            assert!(shop.looks_like(same), "{same:?}");
        }
        for other in ["Cafe Shop", "CaféShop", "Café Shop 2"] {
            assert!(!shop.looks_like(other), "{other:?}");
        }
        assert!(name("ΟΔΟΣ").looks_like("οδος"));
        assert!(name("ショップ").looks_like("ｼｮｯﾌﾟ"));
    }

    #[test]
    fn a_name_has_something_to_see_and_no_control_character() {
        for (given, kept) in [(" 店 🛒 ", "店 🛒"), ("a/b", "a/b"), ("متجر", "متجر")]
        {
            assert_eq!(name(given).as_str(), kept);
        }
        for (wrong, why) in [
            ("", "it is blank"),
            ("\u{3000}", "it is blank"),
            ("\u{200b}", "it is blank"),
            ("a\nb", "it contains a control character"),
            ("a\u{1b}[31m", "it contains a control character"),
            ("No  Group", "that is what a project without a group says"),
        ] {
            let error = wrong.parse::<GroupName>().unwrap_err().to_string();
            assert!(error.ends_with(why), "{error}");
        }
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
        // Nobody sees the group `old`, so its name is free, and the next change removes it.
        assert_eq!(it.add("old", &["api"]).unwrap(), [""; 0]);
        // The new one has a random ID, which can have `g2` in it.
        assert!(!it.text().contains("[groups.g2]"), "{}", it.text());
        assert_eq!(it.groups(), ["Shop: app", "old: api"]);
    }
}
