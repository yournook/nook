//! From a Unix socket into the encrypted connection. The other direction is not the same on both
//! sides, because the computer looks at every line.

use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

use crate::noise::{Kind, MOST_DATA, PING_EVERY, Sealer};

/// Lines that the computer answers itself. They go between two lines of the daemon. Whoever adds
/// one never waits for the network, so that it goes on to notice when the device is gone.
pub(crate) struct Aside {
    lines: Mutex<Vec<u8>>,
    wake: UnixStream,
    woken: UnixStream,
}

impl Aside {
    /// In bytes. A device that does not read its answers gets no more of them.
    const MOST: usize = 64 * 1024;

    pub(crate) fn new() -> io::Result<Self> {
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        Ok(Self {
            lines: Mutex::default(),
            wake,
            woken,
        })
    }

    pub(crate) fn add(&self, line: &[u8]) -> io::Result<()> {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() + line.len() > Self::MOST {
            return Err(io::ErrorKind::QuotaExceeded.into());
        }
        lines.extend_from_slice(line);
        // If it is full, the other side is awake already.
        let _ = (&self.wake).write(&[0]);
        Ok(())
    }

    fn take(&self) -> Vec<u8> {
        while matches!((&self.woken).read(&mut [0; 64]), Ok(1..)) {}
        std::mem::take(&mut *self.lines.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Until `from` ends, which it tells the other side. This is the only one that writes to the
/// connection. It holds `in_hand` as long as it has something of `from` that it has not sent.
pub(crate) fn send_all(
    from: &UnixStream,
    to: &TcpStream,
    sealer: &mut Sealer,
    aside: Option<&Aside>,
    in_hand: &Mutex<()>,
) -> io::Result<()> {
    let mut chunk = vec![0; MOST_DATA];
    let mut in_a_line = false;
    let mut waiting = Vec::new();
    loop {
        let Some(readable) = wait(from, aside)? else {
            sealer.send(to, Kind::Ping, &[])?;
            continue;
        };
        if let Some(aside) = aside {
            waiting.extend(aside.take());
        }
        if !in_a_line {
            send_data(&mut waiting, to, sealer)?;
        }
        if !readable {
            continue;
        }
        let _in_hand = in_hand.lock().unwrap_or_else(PoisonError::into_inner);
        let read = match (&*from).read(&mut chunk) {
            Ok(0) => return sealer.send(to, Kind::End, &[]),
            Ok(read) => &chunk[..read],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let end_of_line = read.iter().position(|it| *it == b'\n').map(|at| at + 1);
        match end_of_line.filter(|_| !waiting.is_empty()) {
            Some(end) => {
                sealer.send(to, Kind::Data, &read[..end])?;
                send_data(&mut waiting, to, sealer)?;
                if end < read.len() {
                    sealer.send(to, Kind::Data, &read[end..])?;
                }
            }
            None => sealer.send(to, Kind::Data, read)?,
        }
        in_a_line = !read.ends_with(b"\n");
    }
}

fn send_data(bytes: &mut Vec<u8>, to: &TcpStream, sealer: &mut Sealer) -> io::Result<()> {
    for part in bytes.chunks(MOST_DATA) {
        sealer.send(to, Kind::Data, part)?;
    }
    bytes.clear();
    Ok(())
}

/// Whether `from` has something, or that it ended. `None` if nothing came in time.
fn wait(from: &UnixStream, aside: Option<&Aside>) -> io::Result<Option<bool>> {
    let limit = Timespec::try_from(PING_EVERY).map_err(io::Error::other)?;
    let mut fds = vec![PollFd::new(from, PollFlags::IN)];
    fds.extend(aside.map(|aside| PollFd::new(&aside.woken, PollFlags::IN)));
    match poll(&mut fds, Some(&limit)) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(!fds[0].revents().is_empty())),
        Err(Errno::INTR) => Ok(Some(false)),
        Err(error) => Err(error.into()),
    }
}
