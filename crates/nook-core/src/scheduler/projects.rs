//! What a client asks about the projects and changes in their list. A client may be on another
//! machine, so it cannot read the list, or look at a repository, itself.

use std::fs;
use std::path::{Path, PathBuf};

use super::Scheduler;
use crate::Error;
use crate::config::{self, Kind};
use crate::error::describe;
use crate::init::{self, Draft, Initialized, Preset};
use crate::paths::NookDir;
use crate::project::protocol::{
    AddedProject, ListedProject, Place, ProjectKey, ProjectList, ProposedFile,
};
use crate::project::{self, DisplayName, Project, ProjectName, Registry};
use crate::repositories;

impl Scheduler {
    /// The registered projects, and what `dir` is.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Registry::load`].
    pub(crate) async fn projects(&self, dir: Option<PathBuf>) -> Result<ProjectList, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let projects = registry.in_order_added().into_iter();
            Ok(ProjectList {
                projects: projects.map(|it| listed(&registry, it)).collect(),
                groups: registry.groups(),
                place: dir.map_or(Place::Elsewhere, |dir| place(&registry, &dir)),
                home: home(&this.0.nook).map(Path::to_owned),
            })
        })
        .await
    }

    /// The project that `key` names.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Registry::load`], [`Registry::resolve`], and
    /// [`Registry::find`].
    pub(crate) async fn find_project(&self, key: ProjectKey) -> Result<ListedProject, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let project = match key {
                ProjectKey::Dir(dir) => registry.resolve(&dir)?,
                ProjectKey::Name(name) => registry.find(&name)?,
            };
            Ok(listed(&registry, project))
        })
        .await
    }

    /// Changes the display name of `project`, and returns the project as it is then.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`project::rename`].
    pub(crate) async fn rename_project(
        &self,
        project: ProjectName,
        name: DisplayName,
    ) -> Result<ListedProject, Error> {
        self.blocking(move |this| {
            let project = project::rename(&this.0.nook, &project, name)?;
            this.projects_changed();
            Ok(listed(&Registry::load(&this.0.nook)?, project))
        })
        .await
    }

    /// The names of the agents of `project`. The first one is the default.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`config::load_project`].
    pub(crate) async fn agents(&self, project: ProjectName) -> Result<Vec<String>, Error> {
        self.blocking(move |this| {
            let (_, loaded) = config::load_project(&this.0.nook, &project)?;
            let agents = loaded.config.agents.into_iter();
            Ok(agents.map(|agent| agent.name).collect())
        })
        .await
    }

    /// The repositories that can be added as projects: the one in the folder `first` unless
    /// it is registered, and then those that [`repositories::find`] finds.
    ///
    /// # Errors
    ///
    /// Fails if the home directory is not known, and as [`Registry::load`] does.
    pub(crate) async fn repositories(&self, first: Option<PathBuf>) -> Result<Vec<PathBuf>, Error> {
        self.blocking(move |this| {
            let home = home(&this.0.nook);
            let home = home.ok_or_else(|| Error::other("the home directory is not known"))?;
            let registry = Registry::load(&this.0.nook)?;
            let registered: Vec<_> = registry.projects().map(|it| it.git_dir).collect();
            let mut found = repositories::find(home, &registered);
            if let Some(first) = first
                && let Err(Error::ProjectNotRegistered { repository }) = registry.resolve(&first)
            {
                // The folder may be another worktree of a repository that was found.
                found.retain(|folder| {
                    let git_dir = fs::canonicalize(folder.join(".git"));
                    !git_dir.is_ok_and(|git_dir| git_dir == repository)
                });
                found.insert(0, first);
            }
            // No other one can be registered, or be sent.
            found.retain(|folder| folder.to_str().is_some());
            Ok(found)
        })
        .await
    }

    /// The `nook.toml` that the repository with the directory `dir` can get, or `None` if it
    /// needs none. It is for the kinds of project with the names `presets`, or else for those
    /// that Nook finds. Changes nothing.
    ///
    /// # Errors
    ///
    /// Fails as [`init::propose`] does, and if there is no such kind. Also if `presets` are
    /// given and no file is needed, because the user has not agreed to go without one.
    pub(crate) async fn propose_project(
        &self,
        dir: PathBuf,
        presets: Option<Vec<String>>,
    ) -> Result<Option<ProposedFile>, Error> {
        self.blocking(move |this| {
            let Some(proposal) = init::propose(&this.0.nook, &dir)? else {
                return match presets {
                    Some(_) => Err(Error::other(
                        "a nook.toml is not needed anymore; add the project again",
                    )),
                    None => Ok(None),
                };
            };
            let presets = match presets {
                Some(names) => {
                    let wanted = names.iter().map(|name| Preset::named(name));
                    let wanted = wanted.collect::<Result<_, _>>();
                    wanted.map_err(|unknown| Error::other(unknown.to_string()))?
                }
                None => proposal.found.clone(),
            };
            Ok(Some(ProposedFile {
                path: proposal.path(),
                draft: proposal.draft(&presets, Kind::of_template()),
                presets: presets.iter().map(|it| it.name.to_owned()).collect(),
            }))
        })
        .await
    }

    /// Registers the repository with the directory `dir`, and writes `nook_toml` if it has
    /// none and needs one.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`init::init`].
    pub(crate) async fn add_project(
        &self,
        dir: PathBuf,
        nook_toml: Option<Draft>,
    ) -> Result<AddedProject, Error> {
        self.blocking(move |this| {
            let Initialized {
                registration,
                nook_toml,
                kind_hints,
            } = init::init(&this.0.nook, &dir, None, |_| Ok(nook_toml))?;
            this.projects_changed();
            let (project, how) = registration.into_parts();
            Ok(AddedProject {
                project: project.name,
                how,
                nook_toml: nook_toml.map_err(|error| describe(&error)),
                kind_hints,
            })
        })
        .await
    }
}

/// The home directory of the user, which has the data directory.
fn home(nook: &NookDir) -> Option<&Path> {
    nook.root().parent()
}

pub(super) fn listed(registry: &Registry, project: Project) -> ListedProject {
    ListedProject {
        label: registry.label(&project),
        project,
    }
}

/// What `dir` is. One that git cannot read is like one without a repository.
fn place(registry: &Registry, dir: &Path) -> Place {
    match registry.resolve(dir) {
        Ok(project) => Place::Project(project.name),
        Err(Error::ProjectNotRegistered { .. }) => {
            project::worktree_root(dir).map_or(Place::Elsewhere, Place::Unregistered)
        }
        Err(_) => Place::Elsewhere,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use nook_test_support::{TempHome, TestRepo};

    use crate::init::NookToml;
    use crate::paths::NookDir;
    use crate::project::protocol::{HowAdded, Place, ProjectKey, ProjectList};
    use crate::scheduler::Scheduler;
    use crate::scheduler::fixture::App;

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
}
