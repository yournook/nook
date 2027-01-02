//! One connection of a device, from its first byte to its end.

use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{IpAddr, Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use nook_protocol::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_protocol::start_time::START_TIMEOUT;
use nook_protocol::text::one_line;
use nook_words::say;
use rustix::io::ioctl_fionread;

use super::{Connection, Entry, KeptDevice, MOST_OF_A_DEVICE, SEEN_EVERY, Shared, ToDaemon, lock};
use crate::gate::{Gate, Step};
use crate::key::KEY;
use crate::noise::{Greeting, HANDSHAKE_LIMIT, Kind, Opener, PING_EVERY, Purpose, SILENCE, Sealer};
use crate::pump::{Aside, send_all};
use crate::store::seconds;
use crate::words::{FromComputer, FromDevice, Why, clean_name};
use crate::{PublicKey, here};

/// How long a device may take to read the last answers after the daemon has closed.
const LAST_ANSWERS: Duration = Duration::from_secs(10);

/// `listening` is the time of listening in which it came in.
pub(super) fn begin(shared: &Arc<Shared>, listening: u64, stream: TcpStream, source: IpAddr) {
    // On macOS, it is nonblocking like the listener. A connection that fails here has ended.
    let is_ready = stream.set_nonblocking(false).is_ok() && stream.set_nodelay(true).is_ok();
    if !is_ready {
        return;
    }
    let connection = Arc::new(Connection {
        device: stream,
        daemon: ToDaemon::NotYet.into(),
        is_in_conversation: AtomicBool::new(false),
    });
    let id = {
        let mut inner = lock(&shared.inner);
        let is_on = { inner.listening.as_ref() }.is_some_and(|it| it.id == listening);
        if !is_on || !inner.has_place_for(source) {
            return;
        }
        inner.next += 1;
        let id = inner.next;
        let entry = Entry {
            source,
            device: None,
            is_proved: false,
            connection: Arc::clone(&connection),
        };
        inner.connections.insert(id, entry);
        id
    };
    let registered = Registered {
        shared: Arc::clone(shared),
        id,
        connection,
    };
    // Without a thread, `registered` is dropped here, which closes the connection.
    let _ = thread::Builder::new()
        .name("device".to_owned())
        // The reason is about the device or the network, and the device finds out its own.
        .spawn(move || drop(registered.serve()));
}

/// Takes the connection out of the list and closes it in the end, also after a panic.
struct Registered {
    shared: Arc<Shared>,
    id: u64,
    connection: Arc<Connection>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.connection.close();
        let was_proved = {
            let mut inner = lock(&self.shared.inner);
            // If it is gone, somebody else closed it, and has written down what matters.
            let entry = inner.connections.remove(&self.id);
            let device = entry.filter(|it| it.is_proved).and_then(|it| it.device);
            device.inspect(|device| inner.saw(*device)).is_some()
        };
        if was_proved {
            (self.shared.on_change)();
        }
    }
}

impl Registered {
    fn serve(&self) -> io::Result<()> {
        let deadline = Instant::now() + HANDSHAKE_LIMIT;
        let stream = &self.connection.device;
        stream.set_write_timeout(Some(HANDSHAKE_LIMIT))?;
        let greeting = Greeting::read(stream, deadline)?;
        match greeting.purpose {
            Purpose::Pair => self.pair(&greeting, deadline),
            Purpose::Connect => self.connect(&greeting, deadline),
        }
    }

    fn pair(&self, greeting: &Greeting, deadline: Instant) -> io::Result<()> {
        let stream = &self.connection.device;
        let token = {
            let inner = lock(&self.shared.inner);
            let code = inner.code.as_ref().filter(|code| code.is_valid());
            code.ok_or_else(closed)?.token.clone()
        };
        let (claim, device) = greeting.open(&self.shared.key, Some(&token))?;
        let (mut sealer, mut opener) = claim.answer(stream)?;
        let FromDevice::Pair { name } = opener.hear(stream, deadline)? else {
            return Err(closed());
        };
        // It has proved both its key and the token.
        let paired = self.add(device, &name, &token)?;
        let said = sealer.say(stream, &paired);
        (self.shared.on_change)();
        said
    }

    /// Uses the code up.
    fn add(&self, device: PublicKey, name: &str, token: &[u8; KEY]) -> io::Result<FromComputer> {
        let mut inner = lock(&self.shared.inner);
        let is_open = inner.connections.contains_key(&self.id);
        // Another device can have used the code since, or the person has made a new one. Who gets
        // here knows its token, so the comparison tells nobody anything about that.
        let code = { inner.code.as_ref() }.filter(|code| code.is_valid() && *code.token == *token);
        code.filter(|_| is_open).ok_or_else(closed)?;
        inner.code = None;
        let before = inner.kept.devices.clone();
        // One that is paired again is not twice in the list.
        inner.close(device);
        inner.kept.devices.retain(|it| it.key != device);
        inner.kept.devices.push(KeptDevice {
            key: device,
            name: clean_name(name, "Device"),
            paired_at: seconds(SystemTime::now()),
            last_seen: None,
        });
        if self.shared.save(&mut inner).is_err() {
            inner.kept.devices = before;
            return Ok(FromComputer::Refused(Why::NotKept));
        }
        let paired = inner.kept.devices.last().cloned();
        inner.newly_paired.extend(paired);
        let name = self.shared.settings.name.clone();
        Ok(FromComputer::Paired { name })
    }

    fn connect(&self, greeting: &Greeting, deadline: Instant) -> io::Result<()> {
        let stream = &self.connection.device;
        let (claim, device) = greeting.open(&self.shared.key, None)?;
        let has_room = self.identify(device).ok_or_else(closed)?;
        let (mut sealer, mut opener) = claim.answer(stream)?;
        let FromDevice::Open = opener.hear(stream, deadline)? else {
            return Err(closed());
        };
        if !self.prove(device) {
            return Err(closed());
        }
        (self.shared.on_change)();
        let refuse = |sealer: &mut Sealer, why| sealer.say(stream, &FromComputer::Refused(why));
        if !has_room {
            return refuse(&mut sealer, Why::TooMany);
        }
        let Ok(daemon) = UnixStream::connect(&self.shared.settings.daemon) else {
            return refuse(&mut sealer, Why::NoDaemon);
        };
        let daemon = Arc::new(daemon);
        if !self.connection.join(&daemon) {
            return Err(closed());
        }
        let active_tasks = match ask_version(&daemon) {
            Ok((PROTOCOL_VERSION, active_tasks)) => active_tasks,
            Ok(_) => return refuse(&mut sealer, Why::OtherVersion),
            // It stops, or it has just started and does not answer yet.
            Err(_) => return refuse(&mut sealer, Why::NoDaemon),
        };
        let hosts = if self.shared.settings.only_this_computer {
            Vec::new()
        } else {
            here::hosts_lately()
        };
        let welcome = FromComputer::Opened {
            name: self.shared.settings.name.clone(),
            hosts,
            chosen: lock(&self.shared.chosen).clone(),
        };
        sealer.say(stream, &welcome)?;
        // From here on, a device that reads slowly is waited for. That it is gone is noticed by
        // what does not come from it.
        stream.set_write_timeout(None)?;
        // So often it looks whether the device is still there while the daemon takes nothing.
        daemon.set_write_timeout(Some(PING_EVERY))?;
        self.join(&daemon, sealer, opener, Gate::new(device, active_tasks))
    }

    /// In one step, so that revoking a device finds every connection that was let in before.
    fn identify(&self, device: PublicKey) -> Option<bool> {
        let mut inner = lock(&self.shared.inner);
        inner.device(device)?;
        let has_room = inner.of_device(device).count() < MOST_OF_A_DEVICE;
        inner.connections.get_mut(&self.id)?.device = Some(device);
        Some(has_room)
    }

    fn prove(&self, device: PublicKey) -> bool {
        let mut inner = lock(&self.shared.inner);
        let Some(entry) = inner.connections.get_mut(&self.id) else {
            return false;
        };
        entry.is_proved = true;
        let before = inner.device(device).and_then(|it| it.last_seen);
        inner.saw(device);
        let now = seconds(SystemTime::now());
        if before.is_none_or(|before| now.saturating_sub(before) >= SEEN_EVERY) {
            // Only the time would be wrong.
            let _ = self.shared.save(&mut inner);
        }
        true
    }

    fn join(
        &self,
        daemon: &UnixStream,
        mut sealer: Sealer,
        mut opener: Opener,
        mut gate: Gate,
    ) -> io::Result<()> {
        let aside = Aside::new()?;
        let connection = &self.connection;
        thread::scope(|scope| {
            thread::Builder::new().spawn_scoped(scope, || {
                let device = &connection.device;
                let sent = send_all(daemon, device, &mut sealer, Some(&aside), &Mutex::default());
                match sent {
                    // The device reads what is on its way, and closes.
                    Ok(()) => drop(connection.device.shutdown(Shutdown::Write)),
                    Err(_) => connection.close(),
                }
            })?;
            let talks = || {
                if !connection.is_in_conversation.swap(true, Ordering::Relaxed) {
                    (self.shared.on_change)();
                }
            };
            let device = &connection.device;
            let asked = ask_all(device, daemon, &mut opener, &mut gate, &aside, talks);
            // The other thread ends now that both sides are closed, and the scope waits for it.
            connection.close();
            asked
        })
    }
}

/// Until the device is gone. `talks` is called for what it sends in a conversation.
fn ask_all(
    device: &TcpStream,
    daemon: &UnixStream,
    opener: &mut Opener,
    gate: &mut Gate,
    aside: &Aside,
    talks: impl Fn(),
) -> io::Result<()> {
    let mut has_ended = false;
    let mut daemon_closed: Option<Instant> = None;
    loop {
        let (kind, bytes) = opener.receive(device, Instant::now() + SILENCE)?;
        if daemon_closed.is_some_and(|since| since.elapsed() > LAST_ANSWERS) {
            return Ok(());
        }
        match kind {
            Kind::Ping => {}
            Kind::Data if has_ended => return Err(closed()),
            Kind::Data => {
                gate.take(bytes, |step| match step {
                    Step::Answer(line) => aside.add(&line),
                    Step::Pass(line) => {
                        // The last answers can still be on their way to the device.
                        if daemon_closed.is_some() {
                            return Ok(());
                        }
                        match write_line(daemon, device, &line, SILENCE) {
                            Err(error) if error.kind() == io::ErrorKind::TimedOut => Err(error),
                            Err(_) => {
                                daemon_closed = Some(Instant::now());
                                Ok(())
                            }
                            Ok(()) => Ok(()),
                        }
                    }
                })?;
                if gate.is_in_conversation() {
                    talks();
                }
            }
            Kind::End => {
                has_ended = true;
                // The daemon finishes what it does, and closes. A device that waits for that says
                // nothing anymore, so it is waited for only as long as for one that is gone.
                let _ = daemon.shutdown(Shutdown::Write);
            }
            Kind::Word => return Err(closed()),
        }
    }
}

/// The daemon takes nothing while an agent does not read what was typed, which can last. Nothing
/// is read from the device in the meantime, so that it is there is seen from what piles up. Without
/// that for the time of `silence`, this fails with [`io::ErrorKind::TimedOut`].
///
/// The daemon's socket has a write timeout that is shorter than that.
pub(crate) fn write_line(
    mut daemon: &UnixStream,
    device: &TcpStream,
    mut line: &[u8],
    silence: Duration,
) -> io::Result<()> {
    let mut piled = ioctl_fionread(device)?;
    let mut heard = Instant::now();
    while !line.is_empty() {
        match daemon.write(line) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => line = &line[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if is_late(&error) => {
                let now = ioctl_fionread(device)?;
                if now != piled {
                    (piled, heard) = (now, Instant::now());
                } else if heard.elapsed() >= silence {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// It depends on the system which of the two it is.
fn is_late(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The protocol of the daemon and how many tasks are active. No daemon stops because of this
/// question, and the connection can be used after it.
fn ask_version(daemon: &UnixStream) -> io::Result<(u32, u32)> {
    daemon.set_read_timeout(Some(START_TIMEOUT))?;
    let answer = ask(daemon, &Request::Hello { protocol: 0 })?;
    daemon.set_read_timeout(None)?;
    match answer {
        Response::Error {
            code:
                ErrorCode::VersionMismatch {
                    daemon_protocol,
                    active_tasks,
                    ..
                },
            ..
        } => Ok((daemon_protocol, active_tasks)),
        _ => Err(closed()),
    }
}

/// For a request with a short answer. It waits as long as the read timeout of `daemon`.
fn ask(mut daemon: &UnixStream, request: &Request) -> io::Result<Response> {
    const LONGEST: u64 = 4096;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    daemon.write_all(&line)?;
    let mut line = Vec::new();
    BufReader::new(daemon.take(LONGEST)).read_until(b'\n', &mut line)?;
    Ok(serde_json::from_slice(&line)?)
}

/// What `only` this device has started in them would go on otherwise, or what any device has.
pub(super) fn close_terminals(daemon: &Path, only: Option<PublicKey>) -> io::Result<()> {
    let Ok(daemon) = UnixStream::connect(daemon) else {
        // No terminal is open without a daemon.
        return Ok(());
    };
    let (protocol, _) = ask_version(&daemon)?;
    if protocol != PROTOCOL_VERSION {
        return Err(io::Error::other(say!("the daemon is another version")));
    }
    daemon.set_read_timeout(Some(START_TIMEOUT))?;
    ask(&daemon, &Request::Hello { protocol })?;
    let only = only.map(|device| device.to_string());
    match ask(&daemon, &Request::CloseTerminalsOfDevices { only })? {
        // The second one is a daemon of an earlier version, which has no terminals.
        Response::TerminalClosed { .. }
        | Response::Error {
            code: ErrorCode::UnknownCommand,
            ..
        } => Ok(()),
        Response::Error { message, .. } => Err(io::Error::other(one_line(&message))),
        _ => Err(closed()),
    }
}

/// Nobody reads why: the other side only sees that the connection ends.
fn closed() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}
