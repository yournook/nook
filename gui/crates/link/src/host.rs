//! The side of the computer: it listens, knows the devices, and makes the codes.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use nook_words::say;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use zeroize::Zeroizing;

use crate::code::{Invitation, PairingCode};
use crate::key::{KEY, random};
use crate::store::{Kept, KeptDevice, Store, seconds, time};
use crate::words::clean_name;
use crate::{Chosen, Error, PrivateKey, PublicKey, Result, here};

pub(crate) mod serve;

const FIRST_PORT: u16 = 47600;
/// How many ports are tried.
const PORTS: u16 = 100;
const CODE_IS_VALID: Duration = Duration::from_mins(5);
/// Connections of which nobody knows yet whose they are.
pub(crate) const MOST_UNKNOWN: usize = 16;
/// Of these from one address, so that one machine cannot keep all devices out.
pub(crate) const MOST_UNKNOWN_OF_ONE: usize = 4;
/// Each needs several open files, and an app of the Mac has only 256.
const MOST_OF_A_DEVICE: usize = 16;
/// A device that connects often does not write the file each time.
const SEEN_EVERY: u64 = 60;

#[derive(Debug, Clone)]
pub struct HostSettings {
    /// For the key of the computer and the list of devices, and for nothing else. Who can write
    /// there can add a device.
    pub dir: PathBuf,
    /// The Unix socket of the daemon.
    pub daemon: PathBuf,
    /// What devices call this computer, see [`computer_name`](crate::computer_name).
    pub name: String,
    /// For a trial: nothing outside can connect.
    pub only_this_computer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Off,
    On {
        port: u16,
    },
    /// The person turned it on, but it does not work. [`Host::start`] tries again.
    Failed {
        why: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: PublicKey,
    pub name: String,
    pub paired_at: SystemTime,
    pub last_seen: Option<SystemTime>,
    pub is_connected: bool,
}

/// Dropping it closes every connection, but the next one that is opened listens again if this one
/// did.
pub struct Host {
    pub(crate) shared: Arc<Shared>,
}

pub(crate) struct Shared {
    settings: HostSettings,
    key: PrivateKey,
    store: Store,
    /// For the devices, see [`Host::tell`].
    chosen: Mutex<Option<Chosen>>,
    pub(crate) inner: Mutex<Inner>,
    on_change: Box<dyn Fn() + Send + Sync>,
}

pub(crate) struct Inner {
    kept: Kept,
    /// Why what is in `kept` is not in the file.
    unsaved: Option<String>,
    newly_paired: Vec<KeptDevice>,
    listening: Option<Listening>,
    failed: Option<String>,
    pub(crate) code: Option<Code>,
    pub(crate) connections: HashMap<u64, Entry>,
    /// Names connections, and each time that it listens.
    next: u64,
}

struct Listening {
    id: u64,
    port: u16,
    /// Closing it ends the thread.
    wake: UnixStream,
    thread: JoinHandle<()>,
}

pub(crate) struct Code {
    token: Zeroizing<[u8; KEY]>,
    made: Instant,
    pub(crate) valid_until: SystemTime,
}

impl Code {
    /// One clock stands still while the computer sleeps, and a person can change the other.
    fn is_valid(&self) -> bool {
        self.made.elapsed() < CODE_IS_VALID && SystemTime::now() < self.valid_until
    }
}

pub(crate) struct Entry {
    source: IpAddr,
    /// Who the device says it is.
    device: Option<PublicKey>,
    /// Whether that is proved.
    is_proved: bool,
    connection: Arc<Connection>,
}

/// Both ends of one connection, to close them from any thread.
struct Connection {
    device: TcpStream,
    daemon: Mutex<ToDaemon>,
    is_in_conversation: AtomicBool,
}

enum ToDaemon {
    NotYet,
    Open(Arc<UnixStream>),
    Closed,
}

impl Connection {
    /// Nothing that the device has sent reaches the daemon after this, also if it was read already.
    fn close(&self) {
        let mut daemon = lock(&self.daemon);
        if let ToDaemon::Open(daemon) = &*daemon {
            let _ = daemon.shutdown(Shutdown::Both);
        }
        *daemon = ToDaemon::Closed;
        // It can be closed already, as the one above.
        let _ = self.device.shutdown(Shutdown::Both);
    }

    /// Says no if it was closed in the meantime.
    fn join(&self, stream: &Arc<UnixStream>) -> bool {
        let mut daemon = lock(&self.daemon);
        let is_open = matches!(*daemon, ToDaemon::NotYet);
        if is_open {
            *daemon = ToDaemon::Open(Arc::clone(stream));
        }
        is_open
    }
}

/// A thread that panicked has left nothing half done that a later one could not go on with.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    /// Listens at once if it was on. If that fails, [`Host::state`] says why.
    ///
    /// `on_change` is called from any thread whenever the state, a device, or the code changed. It
    /// must not wait for a thread that calls a method of this.
    pub fn open(
        mut settings: HostSettings,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        settings.name = clean_name(&settings.name, "Computer");
        let (store, key, kept) = Store::open(&settings.dir)?;
        let is_on = kept.is_on;
        let inner = Inner {
            kept,
            unsaved: None,
            newly_paired: Vec::new(),
            listening: None,
            failed: None,
            code: None,
            connections: HashMap::new(),
            next: 0,
        };
        let shared = Shared {
            settings,
            key,
            store,
            chosen: Mutex::default(),
            inner: Mutex::new(inner),
            on_change: Box::new(on_change),
        };
        let host = Self {
            shared: Arc::new(shared),
        };
        if is_on {
            // The state says it.
            let _ = host.listen();
        }
        Ok(host)
    }

    /// What the person has chosen in this app. Each device hears it the next time that it connects.
    pub fn tell(&self, chosen: Chosen) {
        *lock(&self.shared.chosen) = Some(chosen);
    }

    /// Turns devices on, and remembers it.
    pub fn start(&self) -> Result<()> {
        let started = self.listen();
        (self.shared.on_change)();
        started
    }

    fn listen(&self) -> Result<()> {
        let mut inner = lock(&self.shared.inner);
        if inner.listening.is_some() {
            return Ok(());
        }
        inner.kept.is_on = true;
        match self.begin_to_listen(&mut inner) {
            Ok(listening) => {
                inner.listening = Some(listening);
                inner.failed = None;
                Ok(())
            }
            Err(error) => {
                inner.failed = Some(error.to_string());
                Err(error)
            }
        }
    }

    fn begin_to_listen(&self, inner: &mut Inner) -> Result<Listening> {
        let failed = || Error::io(say!("could not listen for devices"));
        let listener = self.bind(&inner.kept)?;
        let port = listener.local_addr().map_err(failed())?.port();
        listener.set_nonblocking(true).map_err(failed())?;
        inner.kept.port = Some(port);
        self.shared.save(inner)?;
        let (wake, woken) = UnixStream::pair().map_err(failed())?;
        inner.next += 1;
        let id = inner.next;
        let shared = Arc::clone(&self.shared);
        let thread = thread::Builder::new()
            .name("devices".to_owned())
            .spawn(move || accept_all(&shared, &listener, id, &woken))
            .map_err(failed())?;
        Ok(Listening {
            id,
            port,
            wake,
            thread,
        })
    }

    fn bind(&self, kept: &Kept) -> Result<TcpListener> {
        let first = kept.port.unwrap_or(FIRST_PORT);
        for port in (0..PORTS).filter_map(|more| first.checked_add(more)) {
            match listen_on(port, self.shared.settings.only_this_computer) {
                Ok(listener) => return Ok(listener),
                Err(error) if error.kind() != io::ErrorKind::AddrInUse => {
                    return Err(Error::io(say!("could not listen for devices"))(error));
                }
                // The devices would look for it in vain on another one.
                Err(_) if !kept.devices.is_empty() => break,
                Err(_) => {}
            }
        }
        Err(Error::PortTaken { port: first })
    }

    /// Turns devices off, and remembers it. Every connection and every terminal that a device opened
    /// is closed when this returns.
    pub fn stop(&self) -> Result<()> {
        let (listening, saved) = {
            let mut inner = lock(&self.shared.inner);
            inner.kept.is_on = false;
            inner.failed = None;
            let listening = inner.close_all();
            (listening, self.shared.save_change(&mut inner))
        };
        end(listening);
        (self.shared.on_change)();
        self.close_terminals(None, saved)
    }

    /// Also if the change that made it necessary could not be saved.
    fn close_terminals(&self, only: Option<PublicKey>, saved: Result<()>) -> Result<()> {
        let closed = serve::close_terminals(&self.shared.settings.daemon, only);
        saved.and(closed.map_err(|source| Error::TerminalsStay { source }))
    }

    #[must_use]
    pub fn state(&self) -> State {
        let inner = lock(&self.shared.inner);
        match (&inner.listening, &inner.failed) {
            (Some(listening), _) => State::On {
                port: listening.port,
            },
            (None, Some(why)) => State::Failed { why: why.clone() },
            (None, None) => State::Off,
        }
    }

    /// A code for one device. An earlier code does not work anymore.
    pub fn make_code(&self) -> Result<PairingCode> {
        let hosts = if self.shared.settings.only_this_computer {
            vec![Ipv4Addr::LOCALHOST.to_string()]
        } else {
            here::hosts()
        };
        let token = random()?;
        let valid_until = SystemTime::now() + CODE_IS_VALID;
        let port = {
            let mut inner = lock(&self.shared.inner);
            let port = inner.listening.as_ref().ok_or(Error::Off)?.port;
            inner.code = Some(Code {
                token: token.clone(),
                made: Instant::now(),
                valid_until,
            });
            port
        };
        let invitation = Invitation {
            computer: self.shared.key.public(),
            token,
            name: self.shared.settings.name.clone(),
            hosts,
            port,
        };
        (self.shared.on_change)();
        Ok(PairingCode {
            link: invitation.link(),
            valid_until,
        })
    }

    /// For when the code is not on the screen anymore.
    pub fn cancel_code(&self) {
        let canceled = lock(&self.shared.inner).code.take();
        if canceled.is_some() {
            (self.shared.on_change)();
        }
    }

    /// Whether a device can still use the last code. `on_change` is called when one did, but not
    /// when the time of the code is over.
    #[must_use]
    pub fn has_valid_code(&self) -> bool {
        let inner = lock(&self.shared.inner);
        inner.code.as_ref().is_some_and(Code::is_valid)
    }

    /// In the order in which they were paired.
    #[must_use]
    pub fn devices(&self) -> Vec<Device> {
        let inner = lock(&self.shared.inner);
        inner.shown(&inner.kept.devices)
    }

    /// Whether somebody talks to an agent on one of them, and would be interrupted without this
    /// host. `on_change` is called when that begins and ends.
    #[must_use]
    pub fn is_in_conversation(&self) -> bool {
        let inner = lock(&self.shared.inner);
        let mut connections = inner.connections.values();
        connections.any(|it| it.connection.is_in_conversation.load(Ordering::Relaxed))
    }

    /// The devices that were paired since the last call, as they were then, also if one was in the
    /// list before. `on_change` is called for each, so an app can tell the person every time.
    #[must_use]
    pub fn take_newly_paired(&self) -> Vec<Device> {
        let mut inner = lock(&self.shared.inner);
        let paired = std::mem::take(&mut inner.newly_paired);
        inner.shown(&paired)
    }

    /// Why the last change holds only until the app is closed, if it does. An app shows it as long
    /// as it is there. [`Host::revoke`] and every other change try to save again.
    #[must_use]
    pub fn unsaved(&self) -> Option<String> {
        lock(&self.shared.inner).unsaved.clone()
    }

    pub fn rename(&self, device: PublicKey, name: &str) -> Result<()> {
        self.change(|inner| {
            let device = inner.device(device).ok_or(Error::UnknownDevice)?;
            device.name = clean_name(name, &device.name);
            Ok(())
        })
    }

    /// Every connection of the device and every terminal that it opened is closed when this returns.
    /// It can come back only with a new code. After [`Error::NotSaved`], the same call again saves
    /// it.
    pub fn revoke(&self, device: PublicKey) -> Result<()> {
        let removed = self.change(|inner| {
            if inner.device(device).is_none() && inner.unsaved.is_none() {
                return Err(Error::UnknownDevice);
            }
            inner.kept.devices.retain(|it| it.key != device);
            inner.close(device);
            Ok(())
        });
        if !matches!(removed, Ok(()) | Err(Error::NotSaved { .. })) {
            return removed;
        }
        self.close_terminals(Some(device), removed)
    }

    /// What was taken away stays so while this app runs, also if it could not be saved.
    fn change(&self, change: impl FnOnce(&mut Inner) -> Result<()>) -> Result<()> {
        let changed = {
            let mut inner = lock(&self.shared.inner);
            change(&mut inner).and_then(|()| self.shared.save_change(&mut inner))
        };
        (self.shared.on_change)();
        changed
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let listening = {
            let mut inner = lock(&self.shared.inner);
            let listening = inner.close_all();
            if inner.unsaved.is_some() {
                // Nobody is left to hear it.
                let _ = self.shared.save(&mut inner);
            }
            listening
        };
        end(listening);
        // The threads of connections can take a moment to end, but without an entry they save
        // nothing anymore.
        self.shared.store.unlock();
    }
}

impl Shared {
    fn save(&self, inner: &mut Inner) -> Result<()> {
        let saved = self.store.save(&inner.kept);
        inner.unsaved = saved.as_ref().err().map(ToString::to_string);
        saved
    }

    fn save_change(&self, inner: &mut Inner) -> Result<()> {
        self.save(inner).map_err(|error| Error::NotSaved {
            source: Box::new(error),
        })
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

fn end(listening: Option<Listening>) {
    if let Some(Listening { wake, thread, .. }) = listening {
        drop(wake);
        // It only fails if the thread panicked, and then it has ended too.
        let _ = thread.join();
    }
}

impl Inner {
    fn shown(&self, devices: &[KeptDevice]) -> Vec<Device> {
        let devices = devices.iter().map(|device| Device {
            id: device.key,
            name: device.name.clone(),
            paired_at: time(device.paired_at),
            last_seen: device.last_seen.map(time),
            is_connected: self.of_device(device.key).any(|entry| entry.is_proved),
        });
        devices.collect()
    }

    fn has_place_for(&self, source: IpAddr) -> bool {
        let unknown = { self.connections.values() }.filter(|entry| !entry.is_proved);
        has_place(unknown.map(|entry| entry.source), source)
    }

    fn device(&mut self, key: PublicKey) -> Option<&mut KeptDevice> {
        self.kept.devices.iter_mut().find(|it| it.key == key)
    }

    fn of_device(&self, key: PublicKey) -> impl Iterator<Item = &Entry> {
        { self.connections.values() }.filter(move |entry| entry.device == Some(key))
    }

    fn saw(&mut self, device: PublicKey) {
        if let Some(device) = self.device(device) {
            device.last_seen = Some(seconds(SystemTime::now()));
        }
    }

    /// Also those whose handshake is not over.
    fn close(&mut self, device: PublicKey) {
        self.connections.retain(|_, entry| {
            let stays = entry.device != Some(device);
            if !stays {
                entry.connection.close();
            }
            stays
        });
    }

    fn close_all(&mut self) -> Option<Listening> {
        for (_, entry) in std::mem::take(&mut self.connections) {
            entry.connection.close();
            if let Some(device) = entry.device.filter(|_| entry.is_proved) {
                self.saw(device);
            }
        }
        self.code = None;
        self.listening.take()
    }
}

/// `taken` are the sources of the connections that are not proved.
pub(crate) fn has_place(taken: impl Iterator<Item = IpAddr>, source: IpAddr) -> bool {
    let (mut all, mut of_one) = (0, 0);
    for other in taken {
        all += 1;
        of_one += usize::from(other == source);
    }
    all < MOST_UNKNOWN && of_one < MOST_UNKNOWN_OF_ONE
}

/// One machine can have every address of a /64, so they count as one.
pub(crate) fn source_of(address: IpAddr) -> IpAddr {
    // The listener is for IPv6 and sees those of IPv4 as a part of it.
    match address.to_canonical() {
        IpAddr::V6(address) => Ipv6Addr::from_bits(address.to_bits() >> 64 << 64).into(),
        address @ IpAddr::V4(_) => address,
    }
}

/// Every network that the computer is in, because nobody can know which one the device is in too.
fn listen_on(port: u16, only_this_computer: bool) -> io::Result<TcpListener> {
    if only_this_computer {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    }
    // A program that listens only with IPv4 would get the devices, and macOS would say nothing.
    let with_ipv4 = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
    drop(with_ipv4);
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)) {
        Err(error) if error.kind() != io::ErrorKind::AddrInUse => {
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        }
        both => both,
    }
}

fn accept_all(shared: &Arc<Shared>, listener: &TcpListener, id: u64, woken: &UnixStream) {
    loop {
        let mut fds = [
            PollFd::new(listener, PollFlags::IN),
            PollFd::new(woken, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => return,
        }
        if !fds[1].revents().is_empty() {
            return;
        }
        if fds[0].revents().is_empty() {
            continue;
        }
        match listener.accept() {
            Ok((stream, from)) => serve::begin(shared, id, stream, source_of(from.ip())),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            // Such as too many open files. The connection still waits, so this would spin.
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}
