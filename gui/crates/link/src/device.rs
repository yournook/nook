//! The side of the device: it pairs once, and then opens streams to the daemon of the computer.

use std::fmt;
use std::io::{self, Write as _};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use nook_app_model::open::Carrier;
use nook_app_model::{NoWay, Open};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::carried::Carried;
use crate::code::{Invitation, MOST_HOSTS, is_host};
use crate::key::KEY;
use crate::noise::{HANDSHAKE_LIMIT, Kind, Opener, SILENCE, Sealer, greet};
use crate::pump::send_all;
use crate::words::{FromComputer, FromDevice, Why, clean_name};
use crate::{Chosen, Error, PrivateKey, PublicKey, Result};

/// For all addresses together.
const REACH_LIMIT: Duration = Duration::from_secs(8);
/// For the address that worked last, before the others are tried too.
const KNOWN_LIMIT: Duration = Duration::from_secs(3);
/// So long the first address is tried alone, so that the computer rarely gets several connections.
const HEAD_START: Duration = Duration::from_millis(250);

/// Handshakes at the same time. The computer allows four from one address, and looking for the right
/// address takes more than one.
const AT_ONCE: usize = 2;

/// A paired computer. It has no secret, so an app can keep it in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerRecord {
    pub key: PublicKey,
    pub name: String,
    /// Names and addresses. The one that worked last comes first.
    pub hosts: Vec<String>,
    pub port: u16,
}

/// Uses a code. `device_name` is how the person knows this device, such as the name of the phone.
///
/// An app asks the person first whether to connect to [`Invitation::computer_name`], because
/// anybody can make them open a link.
pub fn pair(
    invitation: &Invitation,
    key: &PrivateKey,
    device_name: &str,
) -> Result<ComputerRecord> {
    let target = Target {
        key: key.clone(),
        computer: invitation.computer,
        token: Some(invitation.token.clone()),
        port: invitation.port,
    };
    let computer = || invitation.name.clone();
    let reached = target.race(&invitation.hosts);
    let mut reached = reached.map_err(|missed| match missed {
        Missed::Refused => Error::CodeNotAccepted,
        Missed::Silent => Error::Unreachable {
            computer: computer(),
        },
    })?;
    let name = device_name.to_owned();
    let answer = reached.say(&FromDevice::Pair { name });
    match answer.and_then(|()| reached.hear()) {
        Ok(FromComputer::Paired { name }) => Ok(ComputerRecord {
            key: invitation.computer,
            name: clean_name(&name, "Computer"),
            hosts: first_of(&invitation.hosts, &reached.host),
            port: invitation.port,
        }),
        Ok(FromComputer::Refused(why)) => Err(refusal(&why, computer())),
        Ok(FromComputer::Opened { .. }) | Err(_) => Err(Error::CodeNotAccepted),
    }
}

/// Opens streams to the daemon of a paired computer. Several threads can use it at once.
pub struct RemoteComputer {
    key: PrivateKey,
    route: Mutex<Route>,
    /// Only one thread at a time looks for the address that works.
    looking: Mutex<()>,
    /// How many threads are in a handshake.
    greeting: Mutex<usize>,
    greeted: Condvar,
    on_change: Box<dyn Fn(&ComputerRecord) + Send + Sync>,
}

struct Route {
    record: ComputerRecord,
    chosen: Option<Chosen>,
    /// Whether the first host worked since this app runs.
    is_known: bool,
}

impl RemoteComputer {
    /// `on_change` gets the record to keep whenever the computer has another name or other
    /// addresses for this device. It is called in the thread that opens a stream.
    pub fn new(
        key: PrivateKey,
        record: ComputerRecord,
        on_change: impl Fn(&ComputerRecord) + Send + Sync + 'static,
    ) -> Self {
        Self {
            key,
            route: Mutex::new(Route {
                record,
                chosen: None,
                is_known: false,
            }),
            looking: Mutex::default(),
            greeting: Mutex::default(),
            greeted: Condvar::new(),
            on_change: Box::new(on_change),
        }
    }

    /// As it was when the last stream was opened.
    #[must_use]
    pub fn record(&self) -> ComputerRecord {
        self.route().record.clone()
    }

    /// What the person had chosen in the app there when the last stream was opened. `None` before the
    /// first one, and if that app does not tell it.
    #[must_use]
    pub fn chosen(&self) -> Option<Chosen> {
        self.route().chosen.clone()
    }

    /// A stream that behaves like a new connection to the socket of the daemon, for
    /// `nook_client::attempt_over`. It ends when the connection does, and closing it closes the
    /// connection. This takes up to half a minute if the computer is hard to reach.
    pub fn connect(&self) -> Result<UnixStream> {
        Ok(self.connect_carried()?.0)
    }

    fn connect_carried(&self) -> Result<(UnixStream, Carried)> {
        let lost = |_| Error::Lost {
            computer: self.record().name,
        };
        let mut reached = {
            let _turn = self.wait_for_a_turn();
            let mut reached = self.reach()?;
            reached.say(&FromDevice::Open).map_err(lost)?;
            reached
        };
        match reached.hear().map_err(lost)? {
            FromComputer::Opened {
                name,
                hosts,
                chosen,
            } => {
                self.route().chosen = chosen;
                self.heard(&reached.host, &name, &hosts);
            }
            FromComputer::Refused(why) => return Err(refusal(&why, self.record().name)),
            FromComputer::Paired { .. } => return Err(lost(io::ErrorKind::InvalidData.into())),
        }
        reached.into_stream().map_err(lost)
    }

    fn route(&self) -> MutexGuard<'_, Route> {
        self.route.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for_a_turn(&self) -> Turn<'_> {
        let greeting = self.greeting.lock().unwrap_or_else(PoisonError::into_inner);
        let greeting = self.greeted.wait_while(greeting, |now| *now >= AT_ONCE);
        *greeting.unwrap_or_else(PoisonError::into_inner) += 1;
        Turn(self)
    }

    fn reach(&self) -> Result<Reached> {
        if let Some(reached) = self.reach_known() {
            return Ok(reached);
        }
        let _one = self.looking.lock().unwrap_or_else(PoisonError::into_inner);
        // Another thread can have found it while this one waited.
        if let Some(reached) = self.reach_known() {
            return Ok(reached);
        }
        let record = self.record();
        let reached = self.target(&record).race(&record.hosts);
        let computer = record.name;
        let reached = reached.map_err(|missed| match missed {
            Missed::Refused => Error::NotAccepted { computer },
            Missed::Silent => Error::Unreachable { computer },
        })?;
        let mut route = self.route();
        let before = route.record.clone();
        route.record.hosts = first_of(&before.hosts, &reached.host);
        route.is_known = true;
        let now = route.record.clone();
        drop(route);
        if now != before {
            (self.on_change)(&now);
        }
        Ok(reached)
    }

    fn reach_known(&self) -> Option<Reached> {
        let record = {
            let route = self.route();
            route.is_known.then(|| route.record.clone())?
        };
        let host = record.hosts.first()?;
        let deadline = Instant::now() + KNOWN_LIMIT;
        let reached = self.target(&record).dial(host, deadline);
        if reached.is_err() {
            self.route().is_known = false;
        }
        reached.ok()
    }

    fn target(&self, record: &ComputerRecord) -> Target {
        Target {
            key: self.key.clone(),
            computer: record.key,
            token: None,
            port: record.port,
        }
    }

    fn heard(&self, host: &str, name: &str, hosts: &[String]) {
        let mut all = vec![host.to_owned()];
        let told = hosts.iter().filter(|it| is_host(it));
        let mut route = self.route();
        // The computer does not know an address that only works from here.
        for host in told.chain(&route.record.hosts) {
            if all.len() < MOST_HOSTS && !all.contains(host) {
                all.push(host.clone());
            }
        }
        let now = ComputerRecord {
            name: clean_name(name, &route.record.name),
            hosts: all,
            ..route.record.clone()
        };
        if now != route.record {
            route.record = now.clone();
            drop(route);
            (self.on_change)(&now);
        }
    }
}

struct Turn<'a>(&'a RemoteComputer);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let greeting = self.0.greeting.lock();
        *greeting.unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.greeted.notify_one();
    }
}

impl Open for RemoteComputer {
    fn open(&self) -> std::result::Result<UnixStream, NoWay> {
        self.connect().map_err(|error| no_way(&error))
    }

    fn open_carried(&self) -> std::result::Result<(UnixStream, Option<Arc<dyn Carrier>>), NoWay> {
        let (stream, carried) = self.connect_carried().map_err(|error| no_way(&error))?;
        Ok((stream, Some(Arc::new(carried))))
    }
}

fn no_way(error: &Error) -> NoWay {
    match error {
        Error::NoDaemon { .. } => NoWay::NotRunning,
        Error::OtherVersion { .. } => NoWay::Refused(error.to_string()),
        // One that was not accepted is here too: that also comes when something in the network
        // closes the connection. So the app goes on trying, and the reason says what a person can
        // do.
        _ => NoWay::Failed(error.to_string()),
    }
}

impl fmt::Debug for RemoteComputer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteComputer")
            .field("record", &self.record())
            .finish_non_exhaustive()
    }
}

fn refusal(why: &Why, computer: String) -> Error {
    match why {
        Why::NoDaemon => Error::NoDaemon { computer },
        Why::OtherVersion => Error::OtherVersion { computer },
        Why::TooMany => Error::TooMany { computer },
        Why::NotKept => Error::NotKept { computer },
    }
}

fn first_of(hosts: &[String], first: &str) -> Vec<String> {
    let others = hosts.iter().filter(|it| *it != first).cloned();
    std::iter::once(first.to_owned()).chain(others).collect()
}

/// Which computer to look for, and as whom.
#[derive(Clone)]
struct Target {
    key: PrivateKey,
    computer: PublicKey,
    token: Option<Zeroizing<[u8; KEY]>>,
    port: u16,
}

/// The computer has proved who it is. It does nothing for the device before the first word.
struct Reached {
    host: String,
    stream: TcpStream,
    sealer: Sealer,
    opener: Opener,
}

#[derive(Clone, Copy)]
enum Missed {
    Silent,
    /// Something answered, but it was not the computer, or it did not want this device.
    Refused,
}

impl Target {
    /// The first host that answers as the computer.
    fn race(&self, hosts: &[String]) -> std::result::Result<Reached, Missed> {
        let deadline = Instant::now() + REACH_LIMIT;
        let (found, results) = mpsc::channel();
        let mut missed = Missed::Silent;
        let mut open = 0;
        let note = |missed: &mut Missed, why| {
            if let Missed::Refused = why {
                *missed = why;
            }
        };
        for (index, host) in hosts.iter().enumerate() {
            let (target, host, found) = (self.clone(), host.clone(), found.clone());
            let started = thread::Builder::new()
                .name("reach".to_owned())
                // Maybe nobody waits for it anymore. The connection is closed then.
                .spawn(move || drop(found.send(target.dial(&host, deadline))));
            open += usize::from(started.is_ok());
            if index == 0
                && let Ok(first) = results.recv_timeout(HEAD_START)
            {
                open -= 1;
                match first {
                    Ok(reached) => return Ok(reached),
                    Err(why) => note(&mut missed, why),
                }
            }
        }
        while open > 0 {
            // To look up a name can take longer than the deadline.
            let left = deadline.saturating_duration_since(Instant::now());
            match results.recv_timeout(left) {
                Ok(Ok(reached)) => return Ok(reached),
                Ok(Err(why)) => note(&mut missed, why),
                Err(_) => break,
            }
            open -= 1;
        }
        Err(missed)
    }

    fn dial(&self, host: &str, deadline: Instant) -> std::result::Result<Reached, Missed> {
        let connect = |address: SocketAddr| {
            let left = deadline.saturating_duration_since(Instant::now());
            let limit = Some(left).filter(|left| !left.is_zero())?;
            TcpStream::connect_timeout(&address, limit).ok()
        };
        let stream = match host.parse::<IpAddr>() {
            Ok(ip) => connect((ip, self.port).into()),
            Err(_) => { (host, self.port).to_socket_addrs() }
                .ok()
                .and_then(|mut all| all.find_map(connect)),
        };
        let stream = stream.ok_or(Missed::Silent)?;
        let greeted = (|| {
            stream.set_nodelay(true)?;
            stream.set_write_timeout(Some(HANDSHAKE_LIMIT))?;
            let token = self.token.as_deref();
            greet(&stream, &self.key, &self.computer, token, deadline)
        })();
        let (sealer, opener) = greeted.map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Missed::Silent,
            _ => Missed::Refused,
        })?;
        Ok(Reached {
            host: host.to_owned(),
            stream,
            sealer,
            opener,
        })
    }
}

impl Reached {
    fn say(&mut self, word: &FromDevice) -> io::Result<()> {
        self.sealer.say(&self.stream, word)
    }

    fn hear(&mut self) -> io::Result<FromComputer> {
        self.opener.hear(&self.stream, Instant::now() + SILENCE)
    }

    /// Two threads carry the bytes. Both end when either side closes.
    fn into_stream(self) -> io::Result<(UnixStream, Carried)> {
        let Self {
            stream,
            mut sealer,
            mut opener,
            ..
        } = self;
        stream.set_write_timeout(None)?;
        let (ours, theirs) = UnixStream::pair()?;
        // An app in Swift does not ignore the signal that a closed socket sends, which would end it.
        #[cfg(target_vendor = "apple")]
        for end in [&ours, &theirs] {
            rustix::net::sockopt::set_socket_nosigpipe(end, true)?;
        }
        let ends = Arc::new((ours, stream));
        let in_hand = Arc::<Mutex<()>>::default();
        let (asking, sending) = (Arc::clone(&ends), Arc::clone(&in_hand));
        thread::Builder::new()
            .name("to computer".to_owned())
            .spawn(move || {
                if send_all(&asking.0, &asking.1, &mut sealer, None, &sending).is_err() {
                    close(&asking);
                }
            })?;
        let answering = Arc::clone(&ends);
        let started = thread::Builder::new()
            .name("from computer".to_owned())
            .spawn(move || {
                // It ends with an error, or when the computer says so.
                let _ = receive_all(&answering.1, &answering.0, &mut opener);
                close(&answering);
            });
        if let Err(error) = started {
            close(&ends);
            return Err(error);
        }
        Ok((theirs, Carried { ends, in_hand }))
    }
}

fn close((ours, computer): &(UnixStream, TcpStream)) {
    // Either can be closed already. What the app has not read yet stays readable.
    let _ = ours.shutdown(Shutdown::Both);
    let _ = computer.shutdown(Shutdown::Both);
}

/// Until the computer says that it ends. Once the app has closed, the rest is thrown away, because
/// what the app wrote last can still be on its way, and closing would lose that.
pub(crate) fn receive_all(
    computer: &TcpStream,
    mut ours: &UnixStream,
    opener: &mut Opener,
) -> io::Result<()> {
    let mut app_closed: Option<Instant> = None;
    loop {
        let since = app_closed.unwrap_or_else(Instant::now);
        match opener.receive(computer, since + SILENCE)? {
            (Kind::Data, bytes) => {
                if app_closed.is_none() && ours.write_all(bytes).is_err() {
                    app_closed = Some(Instant::now());
                }
            }
            (Kind::Ping, _) => {}
            (Kind::End, _) => return Ok(()),
            (Kind::Word, _) => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}
