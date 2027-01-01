//! The code that pairs a device: a link, which the QR code contains as well.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use qrcode::{Color, EcLevel, QrCode};
use zeroize::Zeroizing;

use crate::key::{KEY, PublicKey};
use crate::words::clean_name;
use crate::{Error, Result, Rights};

const PREFIX: &str = "nook://pair?c=";
const VERSION: u8 = 1;
pub(crate) const MOST_HOSTS: usize = 12;
const LONGEST_HOST: usize = 253;

const NAME: u8 = 0;
const IPV4: u8 = 4;
const IPV6: u8 = 6;

/// What a code contains. Whoever has it can pair a device while it is valid.
#[derive(Clone)]
pub struct Invitation {
    pub(crate) computer: PublicKey,
    pub(crate) token: Zeroizing<[u8; KEY]>,
    pub(crate) name: String,
    pub(crate) rights: Rights,
    pub(crate) hosts: Vec<String>,
    pub(crate) port: u16,
}

impl Invitation {
    /// The name that the code gives the computer. Any app and any page can open such a link, so an
    /// app shows this and asks before it pairs.
    #[must_use]
    pub fn computer_name(&self) -> &str {
        &self.name
    }

    /// The computer decides in the end, see [`ComputerRecord`](crate::ComputerRecord).
    #[must_use]
    pub fn rights(&self) -> Rights {
        self.rights
    }

    pub(crate) fn link(&self) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new(vec![VERSION, self.rights as u8]);
        bytes.extend(self.port.to_be_bytes());
        bytes.extend(self.computer.0);
        bytes.extend(*self.token);
        push_text(&mut bytes, &self.name);
        for host in &self.hosts {
            match host.parse() {
                Ok(IpAddr::V4(ip)) => {
                    bytes.push(IPV4);
                    bytes.extend(ip.octets());
                }
                Ok(IpAddr::V6(ip)) => {
                    bytes.push(IPV6);
                    bytes.extend(ip.octets());
                }
                Err(_) => {
                    bytes.push(NAME);
                    push_text(&mut bytes, host);
                }
            }
        }
        // Encoded into one buffer, so that no copy of the token is left behind.
        let mut link = Zeroizing::new(String::with_capacity(PREFIX.len() + bytes.len() * 2));
        link.push_str(PREFIX);
        URL_SAFE_NO_PAD.encode_string(&*bytes, &mut link);
        link
    }
}

fn push_text(bytes: &mut Vec<u8>, text: &str) {
    let len = u8::try_from(text.len()).expect("a name in a code was shortened before");
    bytes.push(len);
    bytes.extend(text.as_bytes());
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitation")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl FromStr for Invitation {
    type Err = Error;

    fn from_str(link: &str) -> Result<Self> {
        let code = link.trim().strip_prefix(PREFIX).ok_or(Error::NotACode)?;
        let bytes = URL_SAFE_NO_PAD.decode(code).map_err(|_| Error::NotACode)?;
        let bytes = Zeroizing::new(bytes);
        match bytes.first() {
            Some(&VERSION) => {}
            Some(&newer) if newer > VERSION => return Err(Error::NewerCode),
            _ => return Err(Error::NotACode),
        }
        parse(&bytes[1..]).ok_or(Error::NotACode)
    }
}

fn parse(mut rest: &[u8]) -> Option<Invitation> {
    let [rights] = take(&mut rest)?;
    let rights = Rights::ALL.into_iter().find(|it| *it as u8 == rights)?;
    let port = u16::from_be_bytes(take(&mut rest)?);
    let computer = PublicKey(take(&mut rest)?);
    let token = Zeroizing::new(take(&mut rest)?);
    let name = clean_name(&take_text(&mut rest)?, "Computer");
    let mut hosts = Vec::new();
    while !rest.is_empty() {
        let [kind] = take(&mut rest)?;
        hosts.push(match kind {
            IPV4 => Ipv4Addr::from(take::<4>(&mut rest)?).to_string(),
            IPV6 => Ipv6Addr::from(take::<16>(&mut rest)?).to_string(),
            NAME => take_text(&mut rest).filter(|host| is_host(host))?,
            _ => return None,
        });
    }
    let is_whole = port != 0 && (1..=MOST_HOSTS).contains(&hosts.len());
    is_whole.then_some(Invitation {
        computer,
        token,
        name,
        rights,
        hosts,
        port,
    })
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (taken, after) = rest.split_first_chunk()?;
    *rest = after;
    Some(*taken)
}

fn take_text(rest: &mut &[u8]) -> Option<String> {
    let [len] = take(rest)?;
    let (text, after) = rest.split_at_checked(len.into())?;
    *rest = after;
    String::from_utf8(text.to_vec()).ok()
}

/// An address, or a name as in a network.
pub(crate) fn is_host(host: &str) -> bool {
    let is_name = |host: &str| {
        let mut bytes = host.bytes();
        (1..=LONGEST_HOST).contains(&host.len())
            && bytes.all(|it| it.is_ascii_alphanumeric() || matches!(it, b'.' | b'-'))
    };
    host.parse::<IpAddr>().is_ok() || is_name(host)
}

/// A code that is on the screen of the computer. It works once, until [`PairingCode::valid_until`].
pub struct PairingCode {
    pub(crate) link: Zeroizing<String>,
    pub(crate) valid_until: SystemTime,
}

impl PairingCode {
    /// To copy to a device without a camera. Whoever gets it can pair, so it never goes into a log.
    #[must_use]
    pub fn link(&self) -> &str {
        &self.link
    }

    #[must_use]
    pub fn valid_until(&self) -> SystemTime {
        self.valid_until
    }

    #[must_use]
    pub fn qr(&self) -> Qr {
        let code = QrCode::with_error_correction_level(self.link.as_bytes(), EcLevel::M)
            .expect("a code with few hosts fits");
        Qr {
            size: code.width(),
            dark: { code.into_colors().into_iter() }
                .map(|it| it == Color::Dark)
                .collect(),
        }
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingCode(..)")
    }
}

/// A square without the white border that it needs, which is four modules wide on each side.
#[derive(Clone)]
pub struct Qr {
    /// How many modules each side has.
    pub size: usize,
    /// Row by row.
    pub dark: Vec<bool>,
}

impl fmt::Debug for Qr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Qr(..)")
    }
}
