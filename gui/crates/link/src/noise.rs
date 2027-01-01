//! The encryption: Noise as the crate `snow` has it, and how its messages are put into a stream.
//!
//! A device begins with one byte in the clear, which says what it wants and the version of the
//! format, and with the first message of the handshake. Both messages of the handshake have an empty
//! payload and a fixed length. Each message after that has its length before it, in two bytes.
//!
//! Somebody else can send a first message again. So nothing may happen for a device until a message
//! after the handshake was read, which only the device can have made, and only now.

use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use snow::{Builder, HandshakeState, StatelessTransportState};

use crate::key::{KEY, PrivateKey, PublicKey};

const TAG: usize = 16;
const FIRST: usize = KEY + (KEY + TAG) + TAG;
const SECOND: usize = KEY + TAG;
/// Small enough that a slow network carries it before the other side counts as gone.
pub(crate) const MOST_DATA: usize = 16 * 1024;
const LONGEST: usize = 1 + MOST_DATA + TAG;

/// The handshake, together with the first message after it.
pub(crate) const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
/// A side that has nothing to send says so this often.
pub(crate) const PING_EVERY: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 5_000 });
/// A side from which nothing came for this long is gone.
pub(crate) const SILENCE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Purpose {
    Connect = 0x11,
    Pair = 0x12,
}

impl Purpose {
    fn builder(self) -> Builder<'static> {
        let (pattern, prologue): (_, &[u8]) = match self {
            Self::Connect => ("Noise_IK_25519_ChaChaPoly_BLAKE2s", b"nook link \x11"),
            Self::Pair => ("Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s", b"nook link \x12"),
        };
        let params = pattern.parse().expect("the name of the pattern is right");
        let builder = Builder::new(params).prologue(prologue);
        builder.expect("a builder takes one prologue")
    }
}

fn broken(error: snow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// The side of the device. With a `token`, it pairs.
pub(crate) fn greet(
    mut stream: &TcpStream,
    own: &PrivateKey,
    computer: &PublicKey,
    token: Option<&[u8; KEY]>,
    deadline: Instant,
) -> io::Result<(Sealer, Opener)> {
    let purpose = match token {
        Some(_) => Purpose::Pair,
        None => Purpose::Connect,
    };
    let mut handshake = (|| {
        let builder = purpose.builder().local_private_key(own.as_bytes())?;
        let builder = builder.remote_public_key(&computer.0)?;
        match token {
            Some(token) => builder.psk(2, token)?,
            None => builder,
        }
        .build_initiator()
    })()
    .map_err(broken)?;
    let mut first = [0; 1 + FIRST];
    first[0] = purpose as u8;
    handshake
        .write_message(&[], &mut first[1..])
        .map_err(broken)?;
    stream.write_all(&first)?;
    let mut second = [0; SECOND];
    read_by(stream, &mut second, deadline)?;
    handshake.read_message(&second, &mut []).map_err(broken)?;
    halves(handshake)
}

/// What came in on the computer, before anything of it was looked at.
pub(crate) struct Greeting {
    pub(crate) purpose: Purpose,
    first: [u8; FIRST],
}

impl Greeting {
    pub(crate) fn read(stream: &TcpStream, deadline: Instant) -> io::Result<Self> {
        let mut purpose = [0];
        read_by(stream, &mut purpose, deadline)?;
        let known = [Purpose::Connect, Purpose::Pair];
        let purpose = known.into_iter().find(|it| *it as u8 == purpose[0]);
        let purpose = purpose.ok_or(io::ErrorKind::InvalidData)?;
        let mut first = [0; FIRST];
        read_by(stream, &mut first, deadline)?;
        Ok(Self { purpose, first })
    }

    /// Who it says it is. Somebody can have sent the message of a device again, so this is not
    /// proved yet.
    pub(crate) fn open(
        &self,
        own: &PrivateKey,
        token: Option<&[u8; KEY]>,
    ) -> io::Result<(Claim, PublicKey)> {
        let mut handshake = (|| {
            let builder = self.purpose.builder().local_private_key(own.as_bytes())?;
            match token {
                Some(token) => builder.psk(2, token)?,
                None => builder,
            }
            .build_responder()
        })()
        .map_err(broken)?;
        handshake
            .read_message(&self.first, &mut [])
            .map_err(broken)?;
        let device = { handshake.get_remote_static() }
            .and_then(|key| key.try_into().ok())
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok((Claim(handshake), PublicKey(device)))
    }
}

pub(crate) struct Claim(HandshakeState);

impl Claim {
    pub(crate) fn answer(self, mut stream: &TcpStream) -> io::Result<(Sealer, Opener)> {
        let Self(mut handshake) = self;
        let mut second = [0; SECOND];
        handshake.write_message(&[], &mut second).map_err(broken)?;
        stream.write_all(&second)?;
        halves(handshake)
    }
}

fn halves(handshake: HandshakeState) -> io::Result<(Sealer, Opener)> {
    let state = handshake.into_stateless_transport_mode().map_err(broken)?;
    let state = Arc::new(state);
    let sealer = Sealer {
        state: Arc::clone(&state),
        nonce: 0,
        plain: Vec::new(),
        sealed: vec![0; 2 + LONGEST],
    };
    let opener = Opener {
        state,
        nonce: 0,
        sealed: vec![0; LONGEST],
        plain: vec![0; LONGEST],
    };
    Ok((sealer, opener))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// Bytes of the protocol of the daemon.
    Data = 0,
    Ping = 1,
    /// The sender sends no more data. Without this, the connection was cut.
    End = 2,
    /// One of [`crate::words`].
    Word = 3,
}

/// Only one exists for each connection, because no nonce may be used twice.
pub(crate) struct Sealer {
    state: Arc<StatelessTransportState>,
    nonce: u64,
    plain: Vec<u8>,
    sealed: Vec<u8>,
}

impl Sealer {
    /// At most [`MOST_DATA`] bytes.
    pub(crate) fn send(
        &mut self,
        mut stream: &TcpStream,
        kind: Kind,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.plain.clear();
        self.plain.push(kind as u8);
        self.plain.extend_from_slice(bytes);
        let sealed = &mut self.sealed[2..];
        let len = self.state.write_message(self.nonce, &self.plain, sealed);
        let len = len.map_err(broken)?;
        self.nonce += 1;
        let prefix = u16::try_from(len).map_err(io::Error::other)?;
        self.sealed[..2].copy_from_slice(&prefix.to_be_bytes());
        stream.write_all(&self.sealed[..2 + len])
    }

    pub(crate) fn say(&mut self, stream: &TcpStream, word: &impl Serialize) -> io::Result<()> {
        let word = serde_json::to_vec(word).map_err(io::Error::other)?;
        self.send(stream, Kind::Word, &word)
    }
}

/// Its nonce goes up with each message, so one that is missing, twice, or in another order cannot
/// be read.
pub(crate) struct Opener {
    state: Arc<StatelessTransportState>,
    nonce: u64,
    sealed: Vec<u8>,
    plain: Vec<u8>,
}

impl Opener {
    pub(crate) fn receive(
        &mut self,
        stream: &TcpStream,
        deadline: Instant,
    ) -> io::Result<(Kind, &[u8])> {
        let mut len = [0; 2];
        read_by(stream, &mut len, deadline)?;
        let sealed = self.sealed.get_mut(..u16::from_be_bytes(len).into());
        let sealed = sealed.ok_or(io::ErrorKind::InvalidData)?;
        read_by(stream, sealed, deadline)?;
        let len = self.state.read_message(self.nonce, sealed, &mut self.plain);
        let len = len.map_err(broken)?;
        self.nonce += 1;
        let (&kind, bytes) =
            { self.plain[..len].split_first() }.ok_or(io::ErrorKind::InvalidData)?;
        let kinds = [Kind::Data, Kind::Ping, Kind::End, Kind::Word];
        let kind = kinds.into_iter().find(|it| *it as u8 == kind);
        Ok((kind.ok_or(io::ErrorKind::InvalidData)?, bytes))
    }

    pub(crate) fn hear<W: DeserializeOwned>(
        &mut self,
        stream: &TcpStream,
        deadline: Instant,
    ) -> io::Result<W> {
        match self.receive(stream, deadline)? {
            (Kind::Word, word) => Ok(serde_json::from_slice(word)?),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

/// The deadline is for all of `buf`, so sending it byte by byte gains no time.
fn read_by(mut stream: &TcpStream, mut buf: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Zero is no timeout for the system, and a shorter one could become that.
        stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match stream.read(buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => buf = &mut buf[read..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
