use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use nook_core::init::{Draft, NookToml, Preset};
use nook_core::paths::NookDir;
use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{
    AddedProject, ArrangedProject, ChangedGroup, ErrorCode, HowAdded, LeadKey, ListedProject,
    Place, ProjectGroup, ProjectList, ProposedFile, Request, Response, ToGroup,
};
use nook_core::stop::{Stop, StoppedBy};
use nook_core::task_text::TextPiece;
use nook_test_support::TempHome;

use super::{Ask, File, Got, Then, Want, Work, open, serve};
use crate::Message;
use crate::daemon::Access;
use crate::fixtures::{FakeDaemon, name, now, project, retry_stop};
use crate::may_form::MayChange;

fn draft() -> Draft {
    Draft {
        text: "# A file\n".to_owned(),
        has_gate: false,
        copied: Vec::new(),
    }
}

/// The group that the project `shop` is in.
fn all() -> ProjectGroup {
    ProjectGroup {
        id: "group-1".parse().unwrap(),
        name: "All".parse().unwrap(),
        projects: vec![name("shop")],
    }
}

/// What a daemon says that has the project `shop` and does everything that it is asked.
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
            project: name("shop"),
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
        Request::AllowRetries { .. } => Response::RetryStop { stop: None },
        Request::ListProjects { dir: None } => Response::Projects(ProjectList {
            projects: vec![listed()],
            groups: vec![all()],
            leads: Vec::new(),
            place: Place::Elsewhere,
            home: None,
        }),
        other => panic!("{other:?} is not for the asker"),
    }
}

/// What comes of `want` with a daemon that says what `answer` gives, and what it was
/// asked.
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
    let got = want.get(&daemon.access);
    let asked = asked.lock().unwrap().clone();
    (got, asked)
}

fn adding(file: File) -> Want {
    Want::Projects(Work::Add("/code/shop".into(), file))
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
    let access = daemon.access.clone();
    let waits = access.waits.clone();
    let (ask, asks) = mpsc::channel();
    let (sender, told) = mpsc::channel();
    thread::spawn(move || serve(&access, &asks, &sender));
    ask.send(Ask::daemon(Request::Ping, Then::Tried)).unwrap();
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
    let (found, _) = get(Want::Repositories { first }, agree);
    let Ok(Got::Repositories(found)) = found else {
        panic!("{found:?}");
    };
    assert_eq!(found, [std::path::Path::new("/code/blog")]);
}

#[test]
fn the_list_is_read_again_after_each_change() {
    let shop = || name("shop");
    for work in [
        Work::Add("/code/shop".into(), File::LeaveOut),
        Work::Add("/code/shop".into(), File::Write(draft())),
        Work::Arrange(shop(), Some("Shop".parse().unwrap()), None),
        Work::Arrange(shop(), None, Some(ToGroup::None)),
        Work::RenameGroup(all().id, "All".parse().unwrap()),
        Work::RemoveGroup(all().id),
        Work::Remove(shop()),
        Work::Stop(shop(), "why".to_owned()),
        Work::Start(shop()),
        Work::AllowRetries(shop()),
    ] {
        let adds = matches!(work, Work::Add(..));
        let renames = matches!(work, Work::Arrange(_, Some(_), _) | Work::RenameGroup(..));
        let regroups = matches!(work, Work::Arrange(_, _, Some(_)));
        let leaves = matches!(work, Work::Arrange(..) | Work::Remove(_));
        let writes = matches!(work, Work::Add(_, File::Write(_)));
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

        // A daemon that says anything else has not done it.
        let (got, _) = get(Want::Projects(work.clone()), |_| Response::Pong);
        assert!(got.is_err(), "{work:?}");
    }
    // The answer to a start is not that to a stop.
    let work = Work::Stop(shop(), "why".to_owned());
    let (got, _) = get(Want::Projects(work), |_| Response::ProjectStop {
        stop: None,
    });
    assert!(got.is_err());
    // Retries that are stopped are not allowed.
    let (got, _) = get(Want::Projects(Work::AllowRetries(shop())), |_| {
        Response::RetryStop {
            stop: Some(retry_stop(7)),
        }
    });
    assert!(got.is_err());
}

#[test]
fn what_a_lead_may_do_is_saved_before_the_rest_and_a_refusal_says_what_is_saved() {
    let may = MayChange {
        issues: Some(FromIssues::Add),
        small_things: None,
    };
    let work = |then: Option<Work>| {
        Want::Projects(Work::LetLead {
            lead: LeadKey::Project(name("shop")),
            may,
            then: then.map(Box::new),
        })
    };
    let now = LeadMay {
        issues: FromIssues::Add,
        small_things: true,
    };
    let agree = move |request: &Request| match request {
        Request::LetLead { .. } => Response::LeadMay(now),
        request => agree(request),
    };
    let renames = || Work::Arrange(name("shop"), Some("Shop".parse().unwrap()), None);
    for (then, is_renamed) in [(None, false), (Some(renames()), true)] {
        let (got, asked) = get(work(then), agree);
        let Ok(Got::Projects(changed)) = got else {
            panic!("{got:?}");
        };
        assert_eq!(changed.lead_may, Some(now));
        assert_eq!(changed.is_renamed, is_renamed);
        assert_eq!(changed.projects.len(), 1);
        let first = Request::LetLead {
            lead: LeadKey::Project(name("shop")),
            issues: Some(FromIssues::Add),
            small_things: None,
        };
        assert_eq!(asked[0], first);
        assert_eq!(asked.len(), if is_renamed { 3 } else { 2 });
    }

    let (got, _) = get(work(Some(renames())), move |request| match request {
        Request::ArrangeProject { .. } => Response::error(ErrorCode::RequestFailed, "it is taken"),
        request => agree(request),
    });
    let error = got.unwrap_err();
    let says = "What the lead may do is saved. After that: it is taken";
    assert_eq!(error, says);
    // Nothing else is done if the first is refused, or answered with something else.
    for refusal in [
        Response::error(ErrorCode::RequestFailed, "it is taken"),
        Response::Pong,
    ] {
        let (got, asked) = get(work(Some(renames())), move |_| refusal.clone());
        assert!(!got.unwrap_err().contains("is saved"));
        assert_eq!(asked.len(), 1);
    }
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

    // A repository that needs no file is added at once.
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
        let access = Access::new(NookDir::new(home.nook_dir()));
        let error = want.get(&access).unwrap_err();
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

/// Each further handshake could stop a daemon that somebody has started since.
#[test]
fn nothing_that_the_user_asks_for_connects_to_a_daemon_of_another_version_again() {
    let daemon = FakeDaemon::of_another_version();
    let shop = || name("shop");
    for want in [
        Want::Repositories { first: None },
        Want::Agents(shop()),
        adding(File::Show(None)),
        adding(File::LeaveOut),
        Want::Projects(Work::RemoveGroup(all().id)),
        Want::Projects(Work::Remove(shop())),
        Want::Daemon(Box::new(Request::ListProjects { dir: None })),
    ] {
        let error = want.clone().get(&daemon.access.clone()).unwrap_err();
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

#[test]
fn a_conversation_is_read_to_its_end() {
    let lead = || LeadKey::Project(name("shop"));
    let piece = TextPiece {
        restarts: false,
        bytes: b"What was said".to_vec(),
        is_last: true,
    };
    let want = || Want::LeadLog(lead(), 3);
    let first = piece.clone();
    let (got, asked) = get(want(), move |_| Response::TaskText(first.clone()));
    assert!(
        matches!(&got, Ok(Got::Recorded(log)) if log == b"What was said"),
        "{got:?}"
    );
    let [
        Request::ReadLeadLog {
            lead: of,
            conversation,
        },
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert_eq!((of, conversation), (&lead(), &Some(3)));

    // The thread that asks makes the text of it.
    let answers = piece.clone();
    let daemon = FakeDaemon::start(move |_| Some(Response::TaskText(answers.clone())));
    let (ask, asks) = mpsc::channel();
    let (sender, told) = mpsc::channel();
    let access = daemon.access.clone();
    thread::spawn(move || serve(&access, &asks, &sender));
    let then = Then::Kept { number: 1 };
    ask.send(Ask { want: want(), then }).unwrap();
    let Message::Answer(answer) = told.recv().unwrap() else {
        panic!("another message");
    };
    assert!(matches!(answer.got, Ok(Got::LeadLog(Ok(_)))));

    let why = "there is no log of the conversation 3";
    let (got, _) = get(want(), move |_| {
        Response::error(ErrorCode::RequestFailed, why)
    });
    assert!(got.unwrap_err().contains(why));
}
