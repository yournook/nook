use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nook_test_support::{TempHome, TestRepo};

use crate::repository::project::protocol::{HowAdded, Place, ProjectKey, ProjectList};
use crate::service::init::NookToml;
use crate::service::scheduler::Scheduler;
use crate::service::scheduler::fixture::App;
use crate::system::paths::NookDir;

struct Fixture {
    scheduler: Scheduler,
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let environment = std::iter::empty::<(&str, &str)>().collect();
        Self {
            scheduler: Scheduler::new(nook, Arc::default(), environment),
            home,
        }
    }

    fn repo(&self, path: &str) -> TestRepo {
        TestRepo::init(self.home.path().join(path))
    }

    async fn add(&self, repo: &TestRepo) -> HowAdded {
        let added = self.scheduler.add_project(repo.path().into(), None).await;
        added.unwrap().how
    }

    async fn list(&self, dir: Option<&Path>) -> ProjectList {
        let dir = dir.map(Path::to_owned);
        self.scheduler.projects(dir).await.unwrap()
    }

    async fn labels(&self) -> Vec<String> {
        let projects = self.list(None).await.projects.into_iter();
        projects.map(|it| it.label).collect()
    }

    async fn repositories(&self, first: Option<&Path>) -> Vec<PathBuf> {
        let first = first.map(Path::to_owned);
        self.scheduler.repositories(first).await.unwrap()
    }
}

#[tokio::test]
async fn the_list_says_what_a_directory_is_and_where_the_home_is() {
    let it = Fixture::new();
    let (shop, blog) = (it.repo("shop"), it.repo("blog"));
    it.add(&shop).await;
    for repo in [&shop, &blog] {
        fs::create_dir(repo.path().join("src")).unwrap();
    }

    let in_shop = it.list(Some(&shop.path().join("src"))).await;
    let in_blog = it.list(Some(&blog.path().join("src"))).await;

    assert_eq!(in_shop.home.as_deref(), Some(it.home.path()));
    let name = in_shop.projects[0].project.name.clone();
    assert_eq!(in_shop.place, Place::Project(name));
    let root = blog.path().canonicalize().unwrap();
    assert_eq!(in_blog.place, Place::Unregistered(root));
    for dir in [None, Some(it.home.path())] {
        assert_eq!(it.list(dir).await.place, Place::Elsewhere);
    }
}

#[tokio::test]
async fn a_project_is_found_by_a_directory_and_by_name() {
    let it = Fixture::new();
    let shop = it.repo("shop");
    let find = |key| it.scheduler.find_project(key);
    let by_dir = || ProjectKey::Dir(shop.path().into());
    let by_name = || ProjectKey::Name("shop".to_owned());
    let error = find(by_dir()).await.unwrap_err().to_string();
    assert!(error.contains("is not registered with nook"), "{error}");
    assert!(find(by_name()).await.is_err());

    it.add(&shop).await;

    let found = find(by_dir()).await.unwrap();
    assert_eq!(found.label, "shop");
    assert_eq!(find(by_name()).await.unwrap(), found);
}

#[tokio::test]
async fn a_rename_changes_the_labels_of_the_others_too() {
    let it = Fixture::new();
    it.add(&it.repo("a/api")).await;
    it.add(&it.repo("b/api")).await;
    let before = it.list(None).await.projects;
    assert_ne!(
        before[0].label, before[1].label,
        "the labels tell them apart"
    );
    let rename = |project: &str| {
        let name = "shop".parse().unwrap();
        it.scheduler.rename_project(project.parse().unwrap(), name)
    };

    let renamed = rename(before[0].project.name.as_str()).await.unwrap();

    assert_eq!(renamed.label, "shop");
    assert_eq!(renamed.project.display_name.as_str(), "shop");
    assert_eq!(it.labels().await, ["shop", "api"]);
    assert!(rename("ghost").await.is_err());
}

#[tokio::test]
async fn the_agents_are_those_of_the_settings() {
    let agent = |name| format!("[[agent]]\nname = \"{name}\"\ncommand = \"true\"\nargs = []\n");
    let app = App::new(&[agent("one"), agent("two")].concat());

    let agents = app.scheduler.agents(app.project.clone()).await.unwrap();

    assert_eq!(agents, ["one", "two"]);
}

#[tokio::test]
async fn the_repositories_below_the_home_are_offered_until_they_are_registered() {
    let it = Fixture::new();
    let (blog, shop) = (it.repo("code/blog"), it.repo("code/shop"));
    shop.write("README", "hi").commit("init");
    let topic = it.home.path().join("code/topic");
    shop.git(&["worktree", "add", "-b", "topic", topic.to_str().unwrap()]);
    let [blog_dir, shop_dir] = [&blog, &shop].map(TestRepo::path);

    assert_eq!(it.repositories(None).await, [blog_dir, shop_dir]);
    let first = it.repositories(Some(shop_dir)).await;
    assert_eq!(first, [shop_dir, blog_dir]);
    let first = it.repositories(Some(&topic)).await;
    assert_eq!(first, [&*topic, blog_dir], "the repository is there once");

    it.add(&shop).await;
    for first in [None, Some(shop_dir), Some(&*topic)] {
        assert_eq!(it.repositories(first).await, [blog_dir]);
    }
}

#[tokio::test]
async fn a_file_is_proposed_for_the_wanted_kinds_and_written_as_it_was_shown() {
    let it = Fixture::new();
    let shop = it.repo("shop");
    shop.write("go.mod", "module shop\n");
    let propose = |presets: Option<&[&str]>| {
        let names = presets.map(|names| names.iter().map(|&name| name.to_owned()).collect());
        it.scheduler.propose_project(shop.path().into(), names)
    };

    let found = propose(None).await.unwrap().unwrap();
    assert_eq!(found.presets, ["go"]);
    assert!(found.draft.text.contains("go test"), "{found:?}");
    assert!(propose(Some(&["nope"])).await.is_err());
    let chosen = propose(Some(&["rust"])).await.unwrap().unwrap();
    assert_eq!(chosen.presets, ["rust"]);
    assert!(chosen.path.ends_with("shop/nook.toml"), "{chosen:?}");
    assert!(!shop.path().join("nook.toml").exists());
    assert_eq!(it.labels().await, [""; 0], "nothing is registered");

    let text = chosen.draft.text.clone();
    let added = it
        .scheduler
        .add_project(shop.path().into(), Some(chosen.draft));
    let added = added.await.unwrap();
    assert_eq!(added.how, HowAdded::New);
    assert_eq!(added.nook_toml, Ok(NookToml::Created(chosen.path.clone())));
    assert_eq!(fs::read_to_string(chosen.path).unwrap(), text);

    // It has a file now, so there is nothing to show.
    assert_eq!(propose(None).await.unwrap(), None);
    let refused = propose(Some(&["rust"])).await.unwrap_err().to_string();
    assert!(refused.contains("not needed anymore"), "{refused}");
    assert_eq!(it.add(&shop).await, HowAdded::Already);
    let project = added.project;
    it.scheduler.remove_project(project).await.unwrap();
    assert_eq!(it.add(&shop).await, HowAdded::Again);
    assert_eq!(it.labels().await, ["shop"]);
}

#[tokio::test]
async fn a_folder_without_a_repository_is_refused() {
    let it = Fixture::new();

    let refused = it.scheduler.add_project(it.home.path().into(), None).await;

    let error = refused.unwrap_err().to_string();
    assert!(error.contains("is not in a Git repository"), "{error}");
    assert_eq!(it.labels().await, [""; 0]);
}
