//! A lead never ends a terminal, whatever it asks for.

use nook_protocol::protocol::PROTOCOL_VERSION;
use nook_protocol::protocol::samples::features;
use serde_json::Value;

use super::*;
use crate::system::launch::Launch;

/// A lead that asks a person before it does what needs that, so that nothing else refuses it.
struct Lead {
    terminals: Terminals,
    engine: Engine,
    agent: Spawned,
    _waits: Launch,
}

impl Lead {
    /// The terminals of the task and the clone are open, and wait for a command.
    async fn new() -> Self {
        let terminals = Terminals::new(DO_NOTHING).await;
        for of in [terminals.of_task(), terminals.of_clone()] {
            terminals.try_open(&of).await.unwrap();
        }
        let engine = Engine::new(terminals.app.scheduler.clone());
        let supervisor = terminals.app.scheduler.supervisor();
        let mut command = Command::new("sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        let output = Output::To([Stdio::null(), Stdio::null()]);
        let role = Some(Role::Lead { asks: true });
        let (agent, waits) = supervisor.launch(&command, output, role).unwrap();
        Self {
            terminals,
            engine,
            agent,
            _waits: waits,
        }
    }

    async fn asks(&self, request: Request) -> Reply {
        let asks = self.engine.handle(request, Peer::with_id(self.agent.pgid));
        timeout(DEADLINE, asks).await.expect("it answers")
    }

    fn ensure_goes_on(&self, asked: &str) {
        for of in [self.terminals.of_task(), self.terminals.of_clone()] {
            assert!(self.terminals.is_open(&of), "{asked} ended {of:?}");
            assert!(
                !self.terminals.shell(&of).is_ending(),
                "{asked} ends {of:?}"
            );
        }
    }

    /// `request` as one for the project and the task of this fixture.
    fn about_this(&self, request: &Request) -> Request {
        let mut value = serde_json::to_value(request).unwrap();
        let fields = value.as_object_mut().unwrap();
        let (project, task) = (&self.terminals.app.project, self.terminals.task);
        if let Some(name) = fields.get_mut("project").filter(|name| name.is_string()) {
            *name = Value::from(project.as_str());
        }
        if let Some(id) = fields.get_mut("task").filter(|id| id.is_number()) {
            *id = serde_json::to_value(task).unwrap();
        }
        serde_json::from_value(value).unwrap()
    }

    async fn stop(self) {
        let supervisor = self.terminals.app.scheduler.supervisor();
        supervisor.stop(self.agent.pgid).await.unwrap();
    }
}

async fn closes_to_restart(scheduler: &Scheduler) -> bool {
    pause();
    let closes = timeout(Duration::from_mins(1), scheduler.closed_to_restart()).await;
    resume();
    closes.is_ok()
}

/// Each new request is among the samples, so this fails if one forgets the terminals. Protects
/// `docs/security-model.md#the-terminal-of-a-person`.
#[tokio::test]
async fn no_request_of_a_lead_ends_a_terminal() {
    let mut lead = Lead::new().await;
    let mut asked = 0;
    let state = lead.terminals.task().state;
    for sample in features().into_iter().flat_map(|(_, all)| all.requests) {
        let request = lead.about_this(&sample);
        let what = format!("{request:?}");

        let reply = lead.asks(request).await;

        if let Reply::One(response) = &reply {
            assert!(!response.stops_the_daemon(), "{what} stops the daemon");
        }
        lead.ensure_goes_on(&what);
        let scheduler = &lead.terminals.app.scheduler;
        assert!(
            !closes_to_restart(scheduler).await,
            "{what} ends the daemon"
        );
        asked += 1;
        // In another state, the next ones could be refused for another reason.
        let is_planned = scheduler.0.restart.borrow().is_some();
        if is_planned || lead.terminals.task().state != state {
            lead.stop().await;
            lead = Lead::new().await;
        }
    }
    assert!(asked > 50, "{asked}");
    lead.stop().await;
}

#[tokio::test]
async fn a_lead_hears_that_an_open_terminal_is_in_the_way() {
    let lead = Lead::new().await;
    let (project, task) = (lead.terminals.app.project.clone(), lead.terminals.task);
    let clean = Request::CleanTask {
        project: project.clone(),
        task,
        run: None,
    };
    let remove = Request::RemoveProject { project };
    for request in [clean.clone(), remove.clone()] {
        let Reply::One(Response::Error { message, .. }) = lead.asks(request).await else {
            panic!("it was not refused");
        };
        let says = "its terminal is open, and a lead never ends one; `nook terminal";
        assert!(message.contains(says), "{message}");
    }
    let of = lead.terminals.of_task();
    lead.terminals.close(&of).await;
    let reply = lead.asks(clean).await;
    assert!(
        matches!(reply, Reply::One(Response::TaskCleaned { .. })),
        "{reply:?}"
    );
    lead.stop().await;
}

/// A newer client ends a daemon in which nothing is active.
#[tokio::test]
async fn a_newer_client_of_a_lead_ends_no_daemon_with_a_terminal() {
    let lead = Lead::new().await;
    let newer = || Request::Hello {
        protocol: PROTOCOL_VERSION + 1,
    };
    let Reply::One(of_lead) = lead.asks(newer()).await else {
        panic!("it is answered");
    };
    assert!(!of_lead.stops_the_daemon(), "{of_lead:?}");
    let Reply::One(of_person) = lead.engine.handle(newer(), Peer::own()).await else {
        panic!("it is answered");
    };
    assert!(of_person.stops_the_daemon(), "{of_person:?}");
    lead.stop().await;
}

#[tokio::test]
async fn a_restart_ends_an_idle_terminal_once_a_person_wants_it_too() {
    let lead = Lead::new().await;
    let scheduler = lead.terminals.app.scheduler.clone();
    let (active, waits_for) = scheduler.for_a_lead().plan_restart().await;
    let of: Vec<_> = waits_for.iter().map(|busy| &busy.of).collect();
    assert_eq!(of, [&lead.terminals.of_clone(), &lead.terminals.of_task()]);
    let shell = lead.terminals.shell(&lead.terminals.of_clone());
    let name = tokio::task::spawn_blocking(move || shell.busy(StartedBy::Lead));
    let name = name.await.unwrap().expect("it runs");
    assert_eq!((active, &waits_for[0].program), (2, &name));
    assert!(!closes_to_restart(&scheduler).await);
    assert!(
        !scheduler.close_if_idle(StartedBy::Lead),
        "one can open at the last moment"
    );

    assert_eq!(scheduler.plan_restart().await, (0, Vec::new()));
    scheduler.for_a_lead().plan_restart().await;
    timeout(DEADLINE, scheduler.closed_to_restart())
        .await
        .expect("what the person wants still counts");
    lead.stop().await;
}
