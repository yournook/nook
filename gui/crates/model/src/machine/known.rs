use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nook_client::{Following, unexpected};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{ProjectGroup, ProjectList, Response};
use nook_protocol::subscription::LiveTasks;

use crate::clean::one_line;
use crate::snapshot::{Link, MachineId, ProjectKey, ProjectView, Snapshot, UsageView};

/// How long to wait before the daemon is asked again about a project that it refused.
const ASK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 3000 });

/// Everything that is known of a daemon. It stays while there is no connection.
pub(super) struct Known {
    pub(super) id: MachineId,
    pub(super) name: String,
    link: Link,
    projects: Vec<Project>,
    groups: Vec<ProjectGroup>,
    home: Option<PathBuf>,
    usage: Option<UsageView>,
    following: Option<Following>,
    /// Whether the app has not heard of the last change.
    pub(super) is_new: bool,
    /// Until the next change.
    snapshot: Option<Arc<Snapshot>>,
}

struct Project {
    view: ProjectView,
    /// The last event that came. `None` before the snapshot.
    after: Option<u64>,
    /// `None` once the daemon was asked to follow it.
    ask_at: Option<Instant>,
}

impl Known {
    pub(super) fn new(id: MachineId, name: String) -> Self {
        Self {
            id,
            name,
            link: Link::Connecting,
            projects: Vec::new(),
            groups: Vec::new(),
            home: None,
            usage: None,
            following: None,
            is_new: false,
            snapshot: None,
        }
    }

    pub(super) fn snapshot(&mut self) -> Arc<Snapshot> {
        let taken = self.snapshot.take().unwrap_or_else(|| {
            Arc::new(Snapshot {
                machine: self.id.clone(),
                name: self.name.clone(),
                link: self.link.clone(),
                projects: self.projects.iter().map(|it| it.view.clone()).collect(),
                groups: self.groups.clone(),
                home: self.home.clone(),
                usage: self.usage.clone(),
            })
        });
        self.snapshot.insert(taken).clone()
    }

    fn changed(&mut self) {
        self.is_new = true;
        self.snapshot = None;
    }

    pub(super) fn set_link(&mut self, link: Link) {
        if self.link != link {
            self.link = link;
            self.changed();
        }
    }

    pub(super) fn rename(&mut self, name: String) {
        self.name = name;
        self.changed();
    }

    /// Each project goes on after the last event that came.
    pub(super) fn begin(&mut self, following: Following) {
        self.following = Some(following);
        for project in &mut self.projects {
            project.ask_at = Some(Instant::now());
        }
    }

    pub(super) fn end(&mut self) {
        self.following = None;
    }

    pub(super) fn asks_at(&self) -> Option<Instant> {
        self.projects.iter().filter_map(|it| it.ask_at).min()
    }

    pub(super) fn ask(&mut self, now: Instant) {
        let Some(following) = &mut self.following else {
            return;
        };
        for project in &mut self.projects {
            if project.ask_at.take_if(|at| *at <= now).is_some() {
                let name = project.view.key.project.clone();
                // If the connection has ended, the thread that reads it finds that out.
                let _ = following.subscribe(name, project.after);
            }
        }
    }

    pub(super) fn take_projects(&mut self, message: Response) -> Result<(), String> {
        let list = match message {
            Response::Projects(list) => list,
            other => return Err(said(other)),
        };
        let ProjectList {
            projects,
            groups,
            home,
            ..
        } = list;
        let mut before = std::mem::take(&mut self.projects);
        for listed in projects {
            let name = listed.project.name;
            let known = before.iter().position(|it| it.view.key.project == name);
            let mut project = match known {
                Some(at) => before.swap_remove(at),
                None => Project::new(&self.id, name),
            };
            let name = &project.view.key.project;
            let group = groups.iter().find(|group| group.projects.contains(name));
            project.view.group = group.map(|group| group.id.clone());
            project.view.label = one_line(&listed.label);
            self.projects.push(project);
        }
        for gone in before {
            if let Some(following) = &mut self.following {
                let _ = following.unsubscribe(gone.view.key.project);
            }
        }
        self.groups = groups;
        self.home = home;
        // Only now it is known what there is.
        self.link = Link::Online;
        self.changed();
        Ok(())
    }

    pub(super) fn take_news(&mut self, message: Response) -> Result<(), String> {
        let (name, news) = match message {
            Response::Followed { project, news } => (project, *news),
            other => return Err(said(other)),
        };
        let mut projects = self.projects.iter_mut();
        let Some(project) = projects.find(|it| it.view.key.project == name) else {
            return Ok(());
        };
        if project.take(news) {
            self.changed();
        }
        Ok(())
    }

    /// Without the usage, everything else still works, so a refusal of it changes nothing.
    pub(super) fn take_usage(&mut self, message: Response) {
        if let Response::Usage { usages, accounts } = message {
            self.usage = Some(UsageView {
                usages: Arc::new(usages),
                accounts: Arc::new(accounts),
            });
            self.changed();
        }
    }
}

impl Project {
    fn new(machine: &MachineId, name: ProjectName) -> Self {
        Self {
            view: ProjectView {
                label: name.to_string(),
                key: ProjectKey {
                    machine: machine.clone(),
                    project: name,
                },
                group: None,
                live: None,
                knows_terminals: false,
                refused: None,
            },
            after: None,
            ask_at: Some(Instant::now()),
        }
    }

    /// Returns whether that changed something.
    fn take(&mut self, news: Response) -> bool {
        match &news {
            Response::Snapshot(snapshot) => self.after = Some(snapshot.seq),
            Response::Error { message, .. } => {
                // It can be that the daemon does not know the last event.
                self.after = None;
                self.ask_at = Some(Instant::now() + ASK_AGAIN);
                let why = one_line(message);
                let is_new = self.view.refused.as_ref() != Some(&why);
                self.view.refused = Some(why);
                return is_new;
            }
            // Its snapshot has not come, so this is from before.
            _ if self.after.is_none() => return false,
            Response::Event(recorded) => self.after = Some(recorded.seq),
            // It comes with the first news of each project, also if none is open.
            Response::OpenTerminals(_) => self.view.knows_terminals = true,
            _ => {}
        }
        self.view.refused = None;
        // Copied only if an app still has the last snapshot.
        let live = self.view.live.get_or_insert_default();
        Arc::<LiveTasks>::make_mut(live).apply(news);
        true
    }
}

fn said(other: Response) -> String {
    one_line(&unexpected(other).to_string())
}
