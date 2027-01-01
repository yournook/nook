use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::*;

#[test]
fn the_computer_remembers_its_key_its_port_and_its_devices() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host, Rights::Decide);
    host.rename(host.devices()[0].id, "Pad").unwrap();
    let state = host.state();
    assert!(matches!(fake.open(), Err(Error::InUse { .. })));
    drop(host);

    // It was on, so it listens at once.
    let host = fake.open().unwrap();
    assert_eq!(host.state(), state);
    assert_eq!(host.devices()[0].name, "Pad");
    assert_eq!(host.devices()[0].rights, Rights::Decide);
    Raw::new(&computer);

    host.stop().unwrap();
    drop(host);
    assert_eq!(fake.open().unwrap().state(), State::Off);
}

#[test]
fn only_the_person_can_read_the_files() {
    let fake = Fake::new();
    let files = fake.files();
    fs::set_permissions(&files, fs::Permissions::from_mode(0o755)).unwrap();
    let host = fake.host();
    paired(&host, Rights::Look);
    let mode = |path: &PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&files), 0o700);
    for file in fs::read_dir(&files).unwrap() {
        let path = file.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{}", path.display());
    }
}

/// Nothing can be written there until it is dropped.
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn new(fake: &Fake) -> Self {
        let it = Self(fake.files());
        it.set(0o500);
        it
    }

    fn set(&self, mode: u32) {
        fs::set_permissions(&self.0, fs::Permissions::from_mode(mode)).unwrap();
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        self.set(0o700);
    }
}

#[test]
fn a_device_that_could_not_be_removed_from_the_file_can_be_revoked_again() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host, Rights::Everything);
    let id = host.devices()[0].id;
    let read_only = ReadOnly::new(&fake);
    for _ in 0..2 {
        let error = host.revoke(id).unwrap_err();
        assert!(matches!(error, Error::NotSaved { .. }), "{error}");
        assert_eq!(host.devices(), []);
        assert!(host.unsaved().is_some());
        assert!(computer.connect().is_err());
    }
    drop(read_only);

    host.revoke(id).unwrap();

    assert_eq!(host.unsaved(), None);
    assert!(matches!(host.revoke(id), Err(Error::UnknownDevice)));
    drop(host);
    assert_eq!(fake.open().unwrap().devices(), []);
}

#[test]
fn what_could_not_be_saved_is_saved_when_devices_are_turned_off_or_the_app_closes() {
    for is_stopped in [true, false] {
        let fake = Fake::new();
        let host = fake.host();
        paired(&host, Rights::Everything);
        let read_only = ReadOnly::new(&fake);
        assert!(host.revoke(host.devices()[0].id).is_err());
        assert!(host.stop().is_err());
        assert!(host.unsaved().is_some());
        drop(read_only);
        if is_stopped {
            host.stop().unwrap();
            assert_eq!(host.unsaved(), None);
        }
        drop(host);
        let host = fake.open().unwrap();
        assert_eq!((host.state(), host.devices()), (State::Off, vec![]));
    }
}

/// The threads of its connections can still be there.
#[test]
fn the_next_app_can_open_it_at_once() {
    let fake = Fake::new();
    let mut host = fake.host();
    let computer = remote(&host, Rights::Look);
    for _ in 0..20 {
        let _open = Raw::new(&computer);
        drop(host);
        host = fake.open().unwrap();
    }
}

#[test]
fn a_port_that_devices_know_is_not_changed() {
    let fake = Fake::new();
    let host = fake.host();
    paired(&host, Rights::Look);
    let state = host.state();
    let State::On { port } = state else {
        panic!("it listens");
    };
    host.stop().unwrap();
    let other = TcpListener::bind(("127.0.0.1", port)).unwrap();

    assert!(matches!(host.start(), Err(Error::PortTaken { .. })));
    assert!(matches!(host.state(), State::Failed { .. }));
    drop(other);
    host.start().unwrap();
    assert_eq!(host.state(), state);
}

/// The bytes as they are, and as text in the ways that this crate or a `Debug` could write them.
fn forms(secret: &[u8]) -> [Vec<u8>; 3] {
    let hex = secret.iter().fold(String::new(), |hex, byte| {
        let digits = [byte >> 4, byte & 15].map(|digit| char::from_digit(digit.into(), 16));
        digits
            .into_iter()
            .flatten()
            .fold(hex, |hex, digit| hex + digit.encode_utf8(&mut [0; 4]))
    });
    let numbers = format!("{secret:?}");
    [
        secret.to_vec(),
        hex.into_bytes(),
        numbers.trim_matches(['[', ']']).as_bytes().to_vec(),
    ]
}

fn assert_hides(said: &[u8], secrets: &[&[u8]], what: &str) {
    for secret in secrets {
        let base64 = [0, 1, 2].map(|skipped| {
            // In a longer text, the characters depend on how many bytes come before.
            let whole = &secret[skipped..skipped + (secret.len() - skipped) / 3 * 3];
            URL_SAFE_NO_PAD.encode(whole).into_bytes()
        });
        for form in forms(secret).into_iter().chain(base64) {
            let is_there = said.windows(form.len()).any(|part| part == form);
            assert!(!is_there, "{what}");
        }
    }
}

#[test]
fn no_secret_is_in_a_debug_an_error_or_another_file() {
    let fake = Fake::new();
    let host = fake.host();
    let code = host.make_code(Rights::Decide).unwrap();
    let invitation: Invitation = code.link().parse().unwrap();
    let of_device = PrivateKey::generate().unwrap();
    let key_file = fake.files().join("computer.key");
    let of_computer = fs::read(&key_file).unwrap();
    let secrets = [&invitation.token[..], of_device.as_bytes(), &of_computer];

    // The link itself is the one place for the token, so the check can find it.
    let found = std::panic::catch_unwind(|| assert_hides(code.link().as_bytes(), &secrets, ""));
    assert!(found.is_err());

    let record = pair(&invitation, &of_device, "x").unwrap();
    let used = pair(&invitation, &of_device, "x").unwrap_err();
    let kept = serde_json::to_string(&record).unwrap();
    let computer = RemoteComputer::new(of_device.clone(), record, |_| {});
    let qr = code.qr();
    assert_eq!(qr.dark.len(), qr.size * qr.size);
    for said in [
        format!("{code:?} {qr:?} {invitation:?} {of_device:?} {host:?}"),
        format!("{computer:?} {used:?} {used} {kept} {:?}", host.devices()),
    ] {
        assert_hides(said.as_bytes(), &secrets, &said);
    }
    for file in fs::read_dir(fake.files()).unwrap() {
        let path = file.unwrap().path();
        if path != key_file {
            let name = path.display().to_string();
            assert_hides(&fs::read(&path).unwrap(), &secrets, &name);
        }
    }
}

#[test]
fn a_code_has_every_kind_of_address() {
    let fake = Fake::new();
    let mut before = invitation(&fake.host(), Rights::Decide);
    let hosts = ["10.0.0.2", "fd7a:115c:a1e0::1", "My-Mac.local"];
    before.hosts = hosts.map(str::to_owned).into();
    let after: Invitation = before.link().parse().unwrap();
    assert_eq!(after.hosts, hosts);
    assert_eq!((after.port, after.computer), (before.port, before.computer));
    assert_eq!(*after.token, *before.token);
}

#[test]
fn a_link_that_is_no_code_is_refused() {
    let parse = |bytes: &[u8]| {
        let code = URL_SAFE_NO_PAD.encode(bytes);
        format!("nook://pair?c={code}").parse::<Invitation>()
    };
    let others = [
        "",
        "https://x/pair?c=AQ",
        "nook://pair?c=",
        "nook://pair?c=%%",
    ];
    for link in others {
        let parsed = link.parse::<Invitation>();
        assert!(matches!(parsed, Err(Error::NotACode)), "{link}");
    }
    assert!(matches!(parse(&[2, 0]), Err(Error::NewerCode)));
    let fake = Fake::new();
    let code = fake.host().make_code(Rights::Look).unwrap();
    let (_, code) = code.link().split_once("c=").unwrap();
    let whole = URL_SAFE_NO_PAD.decode(code).unwrap();
    assert!(parse(&whole).is_ok());
    for len in 0..whole.len() {
        assert!(
            matches!(parse(&whole[..len]), Err(Error::NotACode)),
            "{len}"
        );
    }
}
