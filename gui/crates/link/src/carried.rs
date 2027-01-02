//! Whether the computer has what an app wrote. The app writes into a pair of sockets on the device,
//! which says nothing about the network behind it.

use std::io;
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, TryLockError};

use nook_app_model::open::Carrier;
use rustix::io::ioctl_fionread;

pub(crate) struct Carried {
    /// The one of the app, and the one to the computer.
    pub(crate) ends: Arc<(UnixStream, TcpStream)>,
    /// Held by the thread that sends, from before it takes something from the app until the network
    /// has it.
    pub(crate) in_hand: Arc<Mutex<()>>,
}

impl Carrier for Carried {
    fn has_all(&self) -> bool {
        let _free = match self.in_hand.try_lock() {
            Ok(free) => free,
            Err(TryLockError::Poisoned(_) | TryLockError::WouldBlock) => return false,
        };
        let (ours, computer) = &*self.ends;
        let is_empty = ioctl_fionread(ours).is_ok_and(|left| left == 0)
            && not_confirmed(computer).is_ok_and(|left| left == 0);
        // A connection that broke has thrown away what was left, so this comes last.
        is_empty && computer.peer_addr().is_ok()
    }
}

/// How many bytes the other side has not confirmed yet.
#[cfg(target_vendor = "apple")]
#[expect(unsafe_code, reason = "no crate has this option")]
fn not_confirmed(stream: &TcpStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd as _;
    let mut left: libc::c_int = 0;
    let mut size = libc::socklen_t::try_from(size_of_val(&left)).map_err(io::Error::other)?;
    // SAFETY: both point to values that live longer than the call, and `size` is that of `left`.
    let failed = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NWRITE,
            (&raw mut left).cast(),
            &raw mut size,
        )
    };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    u32::try_from(left).map_err(io::Error::other)
}

/// The app runs on the devices of Apple. Elsewhere, what was given to the network counts.
#[cfg(not(target_vendor = "apple"))]
#[expect(clippy::unnecessary_wraps, reason = "there, it can fail")]
fn not_confirmed(_: &TcpStream) -> io::Result<u32> {
    Ok(0)
}
