use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use nook_protocol::init::{Draft, NookToml, Preset};
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{
    AddedProject, ArrangedProject, ChangedGroup, ErrorCode, HowAdded, ListedProject, Place,
    ProjectGroup, ProjectList, ProposedFile, Request, Response, ToGroup,
};
use nook_protocol::stop::{Stop, StoppedBy};
use nook_test_support::TempHome;

use super::{Ask, File, Got, Then, Want, Work, open, serve};
use crate::Message;
use crate::daemon::{Access, Accesses};
use crate::fixtures::{FakeDaemon, name, now, project};
use crate::machine::MachineId;

fn draft() -> Draft {
    Draft {
        text: "# A file\n".to_owned(),
        has_gate: false,
        copied: Vec::new(),
    }
}

fn all() -> ProjectGroup {
    ProjectGroup {
        id: "group-1".parse().unwrap(),
        name: "All".parse().unwrap(),
        projects: vec![name("shop").name],
    }
}

fn agree(request: &Request) -> Response {
    let listed = || ListedProject {
        project: project("shop"),
        label: "Shop".to_owned(),
    };
    match request {
        Request::ListAgents { .. } => Response::Agents {
            agents: vec!["claude".to_owned()],
        },
        Request::FindRepositories { first } => Response::Repositories {
            folders: first.iter().cloned().collect(),
        },
        Request::ProposeProject { presets, .. } => Response::ProjectProposed {
            file: Some(ProposedFile {
                path: "/code/shop/nook.toml".into(),
                presets: presets.clone().unwrap_or(vec!["go".to_owned()]),
                draft: draft(),
            }),
        },
        Request::AddProject { .. } => Response::ProjectAdded(AddedProject {
            project: name("shop").name,
            how: HowAdded::New,
            nook_toml: Ok(NookToml::NotNeeded),
            kind_hints: Vec::new(),
        }),
        Request::ArrangeProject { .. } => Response::ProjectArranged(ArrangedProject {
            listed: listed(),
            group: None,
            removed_group: Some("Old".parse().unwrap()),
        }),
        Request::RenameGroup { .. } | Request::RemoveGroup { .. } => {
            Response::GroupChanged(ChangedGroup {
                group: all(),
                old_name: None,
                removed_groups: Vec::new(),
            })
        }
        Request::RemoveProject { .. } => Response::ProjectRemoved {
            removed_group: Some("Old".parse().unwrap()),
        },
        Request::StopProject { reason, .. } => Response::ProjectStop {
            stop: Some(Stop {
                by: StoppedBy::User,
                reason: reason.clone(),
                at: now(),
            }),
        },
        Request::StartProject { .. } => Response::ProjectStop { stop: None },
        Request::ListProjects { dir: None } => Response::Projects(ProjectList {
            projects: vec![listed()],
            groups: vec![all()],
            place: Place::Elsewhere,
            home: None,
        }),
        other => panic!("{other:?} is not for the asker"),
    }
}

fn get(
    want: Want,
    answer: impl Fn(&Request) -> Response + Send + 'static,
) -> (Result<Got, String>, Vec<Request>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&asked);
    let daemon = FakeDaemon::start(move |request| {
        let response = answer(&request);
        requests.lock().unwrap().push(request);
        Some(response)
    });
    let got = want.get(&daemon.accesses());
    let asked = asked.lock().unwrap().clone();
    (got, asked)
}

fn adding(file: File) -> Want {
    Want::Projects(Work::Add(MachineId::FIRST, "/code/shop".into(), file))
}

#[test]
fn a_request_counts_as_waiting_until_its_answer_is_there() {
    let (came, comes) = mpsc::channel();
    let (go, goes) = mpsc::channel::<()>();
    let daemon = FakeDaemon::start(move |_| {
        came.send(()).unwrap();
        goes.recv().unwrap();
        Some(Response::Pong)
    });
    let accesses = daemon.accesses();
    let waits = daemon.access.waits.clone();
    let (ask, asks) = mpsc::channel();
    let (sender, told) = mpsc::channel();
    thread::spawn(move || serve(&accesses, &asks, &sender));
    ask.send(Ask::daemon(MachineId::FIRST, Request::Ping, Then::Tried))
        .unwrap();
    comes.recv().unwrap();
    let later = || Instant::now() + Duration::from_secs(60);
    assert!(waits.notable(later()).is_some());

    go.send(()).unwrap();
    assert!(matches!(told.recv().unwrap(), Message::Answer(_)));
    assert!(waits.notable(later()).is_none());
}

#[test]
fn what_a_dialog_offers_comes_from_the_daemon() {
    let (agents, _) = get(Want::Agents(name("shop")), agree);
    assert!(matches!(agents, Ok(Got::Agents(agents)) if agents == ["claude"]));

    let first = Some("/code/blog".into());
    let (found, _) = get(
        Want::Repositories {
            machine: MachineId::FIRST,
            first,
        },
        agree,
    );
    let Ok(Got::Repositories(found)) = found else {
        panic!("{found:?}");
    };
    assert_eq!(found, [std::path::Path::new("/code/blog")]);
}

#[test]
fn the_list_is_read_again_after_each_change() {
    let shop = || name("shop");
    for work in [
        Work::Add(MachineId::FIRST, "/code/shop".into(), File::LeaveOut),
        Work::Add(MachineId::FIRST, "/code/shop".into(), File::Write(draft())),
        Work::Arrange(shop(), Some("Shop".parse().unwrap()), None),
        Work::Arrange(shop(), None, Some(ToGroup::None)),
        Work::RenameGroup("all".parse().unwrap(), "All".parse().unwrap()),
        Work::RemoveGroup("all".parse().unwrap()),
        Work::Remove(shop()),
        Work::Stop(shop(), "why".to_owned()),
        Work::Start(shop()),
    ] {
        let adds = matches!(work, Work::Add(..));
        let renames = matches!(work, Work::Arrange(_, Some(_), _));
        let regroups = matches!(work, Work::Arrange(_, _, Some(_)));
        let leaves = renames || regroups || matches!(work, Work::Remove(_));
        let writes = matches!(work, Work::Add(_, _, File::Write(_)));
        let (got, asked) = get(Want::Projects(work.clone()), agree);
        let Ok(Got::Projects(changed)) = got else {
            panic!("{work:?}: {got:?}");
        };
        assert_eq!(changed.projects, [(project("shop"), "Shop".to_owned())]);
        assert_eq!(changed.groups, [all()]);
        assert_eq!(changed.added.is_some(), adds, "{work:?}");
        let what = (changed.is_renamed, changed.is_regrouped);
        assert_eq!(what, (renames, regroups), "{work:?}");
        assert_eq!(changed.removed_group.is_some(), leaves, "{work:?}");
        assert_eq!(asked.len(), 2, "{asked:?}");
        if let Request::AddProject { nook_toml, .. } = &asked[0] {
            assert_eq!(nook_toml.is_some(), writes, "{work:?}");
        }

        let (got, _) = get(Want::Projects(work.clone()), |_| Response::Pong);
        assert!(got.is_err(), "{work:?}");
    }
    // The answer to a start is not that to a stop.
    let work = Work::Stop(shop(), "why".to_owned());
    let (got, _) = get(Want::Projects(work), |_| Response::ProjectStop {
        stop: None,
    });
    assert!(got.is_err());
}

#[test]
fn a_file_is_shown_before_the_project_is_added() {
    let rust = vec![Preset::named("rust").unwrap()];
    for (presets, expected) in [(None, "go"), (Some(rust), "rust")] {
        let (got, asked) = get(adding(File::Show(presets)), agree);
        let Ok(Got::Offer(offer)) = got else {
            panic!("{got:?}");
        };
        let names: Vec<_> = offer.presets.iter().map(|it| it.name).collect();
        assert_eq!(names, [expected]);
        assert_eq!(asked.len(), 1, "nothing is added: {asked:?}");
    }

    let (got, _) = get(adding(File::Show(None)), |request| match request {
        Request::ProposeProject { .. } => Response::ProjectProposed { file: None },
        request => agree(request),
    });
    assert!(matches!(got, Ok(Got::Projects(it)) if it.added.is_some()));
}

#[test]
fn what_goes_wrong_is_said() {
    let refuse = |_: &Request| Response::error(ErrorCode::RequestFailed, "it is busy");
    for want in [
        Want::Agents(name("shop")),
        adding(File::Show(None)),
        Want::Projects(Work::Remove(name("shop"))),
    ] {
        let (got, _) = get(want.clone(), refuse);
        assert_eq!(got.unwrap_err(), "it is busy");

        let home = TempHome::new();
        let access = Access::new(MachineId::FIRST, NookDir::new(home.nook_dir()));
        let error = want
            .get(&Accesses::from([(MachineId::FIRST, access)]))
            .unwrap_err();
        assert_eq!(error, "the daemon does not run");
    }
    let (got, _) = get(adding(File::LeaveOut), |request| match request {
        Request::ListProjects { .. } => Response::error(ErrorCode::RequestFailed, "no list"),
        request => agree(request),
    });
    let error = got.unwrap_err();
    assert!(error.starts_with("It is done, but"), "{error}");
    assert!(error.ends_with("no list"), "{error}");
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn only_the_refusal_because_the_task_ran_again_is_told_from_the_others() {
    for (code, told) in [
        (ErrorCode::TaskRanAgain { last: 4 }, Some(4)),
        (ErrorCode::RequestFailed, None),
    ] {
        let request = Request::StopTask {
            project: name("shop").name,
            task: 1.try_into().unwrap(),
            run: Some(1),
        };
        let want = Want::Daemon(MachineId::FIRST, Box::new(request));
        let (got, _) = get(want, move |_| Response::error(code.clone(), "it ran again"));
        let (last, says) = match got {
            Ok(Got::RanAgain { says, last }) => (Some(last), says),
            Err(says) => (None, says),
            got => panic!("{got:?}"),
        };
        assert_eq!((last, &*says), (told, "it ran again"));
    }
}

/// Each further handshake could stop a daemon that somebody has started since.
#[test]
fn nothing_that_the_user_asks_for_connects_to_a_daemon_of_another_version_again() {
    let daemon = FakeDaemon::of_another_version();
    let shop = || name("shop");
    for want in [
        Want::Repositories {
            machine: MachineId::FIRST,
            first: None,
        },
        Want::Agents(shop()),
        adding(File::Show(None)),
        adding(File::LeaveOut),
        Want::Projects(Work::RemoveGroup("all".parse().unwrap())),
        Want::Projects(Work::Remove(shop())),
        Want::Daemon(
            MachineId::FIRST,
            Box::new(Request::ListProjects { dir: None }),
        ),
    ] {
        let error = want.clone().get(&daemon.accesses()).unwrap_err();
        let said = "nook was updated and the daemon runs another version; leave and open \
                    nook again";
        assert_eq!(error, said, "{want:?}");
        assert_eq!(daemon.connections(), 1, "{want:?}");
    }
}

#[test]
fn only_the_address_of_a_page_is_opened() {
    for url in ["/etc/passwd", "file:///etc/passwd", "-a", "ssh://host", ""] {
        let error = open(url).unwrap_err();
        assert_eq!(error, format!("This is not the address of a page: {url}"));
    }
}
