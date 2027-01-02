use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use nook_protocol::paths::NookDir;
use nook_test_support::{TempHome, write_executable};

use super::{AtLogin, Manager, State};

fn nook_in(home: &Path) -> NookDir {
    NookDir::new(home.join(".nook"))
}

fn launchd(home: &Path, program: &str) -> AtLogin {
    AtLogin {
        manager: Manager::Launchd,
        program: program.into(),
        home: home.into(),
        nook: nook_in(home),
        is_for_developers: false,
    }
}

/// With a `systemctl` that makes and removes the link, as the real one does, and notes each call.
fn systemd(home: &Path, program: &str) -> AtLogin {
    let (config, systemctl) = (home.join("config"), home.join("systemctl"));
    let units = config.join("systemd/user");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >>'{calls}'\n\
         test -e '{fails}' && {{ echo 'Failed to connect to bus' >&2; exit 1; }}\n\
         cd '{units}' && test -f \"$3\" || exit 5\n\
         case \"$2\" in\n\
         enable) mkdir -p default.target.wants && ln -sf \"../$3\" \"default.target.wants/$3\" ;;\n\
         disable) rm \"default.target.wants/$3\" ;;\n\
         esac\n",
        calls = home.join("calls").display(),
        fails = home.join("fails").display(),
        units = units.display(),
    );
    write_executable(&systemctl, &script);
    AtLogin {
        manager: Manager::Systemd { config, systemctl },
        ..launchd(home, program)
    }
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn launchd_starts_the_program_once_at_each_login() {
    let home = TempHome::new();
    let at_login = launchd(home.path(), "/opt/my nook/nook");
    assert_eq!(at_login.look(), Ok(State::Off));
    assert_eq!(at_login.turn(true), Ok(State::On));
    let agents = home.path().join("Library/LaunchAgents");
    let file = agents.join("dev.yournook.nook.daemon.plist");
    assert_eq!(at_login.file(), file);
    let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>dev.yournook.nook.daemon</string>
	<key>ProgramArguments</key>
	<array>
		<string>/opt/my nook/nook</string>
		<string>daemon</string>
		<string>start</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#;
    assert_eq!(read(file.clone()), expected);
    // launchd takes no file that others can write.
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    assert_eq!(fs::read_dir(&agents).unwrap().count(), 1);

    assert_eq!(at_login.turn(true), Ok(State::On));
    assert_eq!(at_login.turn(false), Ok(State::Off));
    assert!(!file.exists());
    assert_eq!(at_login.turn(false), Ok(State::Off));
}

#[test]
fn systemd_starts_it_and_keeps_what_the_unit_has_started() {
    let home = TempHome::new();
    let at_login = systemd(home.path(), "/opt/my nook/nook");
    // Nothing is there to turn off.
    assert_eq!(at_login.turn(false), Ok(State::Off));
    assert!(!home.path().join("calls").exists());
    assert_eq!(at_login.turn(true), Ok(State::On));
    let file = home.path().join("config/systemd/user/nook.service");
    let expected = "\
[Unit]
Description=The nook daemon

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=\"/opt/my nook/nook\" daemon start
ExecStop=\"/opt/my nook/nook\" daemon stop
TimeoutStopSec=90

[Install]
WantedBy=default.target
";
    assert_eq!(read(file.clone()), expected);
    assert_eq!(at_login.look(), Ok(State::On));
    assert_eq!(at_login.turn(false), Ok(State::Off));
    assert!(!file.exists());
    // Without `--now`, which would stop a daemon with its tasks.
    let calls = "--user enable nook.service\n--user disable nook.service\n";
    assert_eq!(read(home.path().join("calls")), calls);
}

#[test]
fn a_unit_that_systemd_does_not_take_is_not_on() {
    let home = TempHome::new();
    let at_login = systemd(home.path(), "/opt/nook");
    let fails = home.path().join("fails");
    fs::write(&fails, "").unwrap();
    let why = |what| {
        format!(
            "nook needs systemd for this, and `systemctl --user {what}` failed: Failed to connect \
             to bus"
        )
    };
    assert_eq!(at_login.turn(true), Err(why("enable")));
    assert_eq!(at_login.look(), Ok(State::Off));
    fs::remove_file(&fails).unwrap();
    assert_eq!(at_login.turn(true), Ok(State::On));

    // The file stays, or systemd would know a service that is not there.
    fs::write(&fails, "").unwrap();
    assert_eq!(at_login.turn(false), Err(why("disable")));
    assert_eq!(at_login.look(), Ok(State::On));

    let missing = AtLogin {
        manager: Manager::Systemd {
            config: home.path().join("config"),
            systemctl: home.path().join("none"),
        },
        ..at_login
    };
    let error = missing.turn(true).unwrap_err();
    assert!(error.contains("No such file"), "{error}");
}

#[test]
fn a_service_for_another_program_or_other_data_is_not_this_one() {
    let home = TempHome::new();
    for make in [launchd, systemd] {
        let here = make(home.path(), "/opt/nook");
        let moved = make(home.path(), "/opt/new/nook");
        assert_eq!(moved.turn(true), Ok(State::On));
        assert_eq!(here.look(), Ok(State::Other));
        assert_eq!(here.turn(true), Ok(State::On));
        assert_eq!(moved.look(), Ok(State::Other));

        let other = AtLogin {
            nook: NookDir::new(home.path().join("other data")),
            ..here.clone()
        };
        assert_eq!(other.look(), Ok(State::Other));
        assert_eq!(other.turn(true), Ok(State::On));
        let text = read(other.file());
        let dir = home.path().join("other data");
        let named = match other.manager {
            Manager::Launchd => format!(
                "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>NOOK_DATA_DIR</key>\n\
                 \t\t<string>{}</string>\n\t</dict>\n\t<key>RunAtLoad</key>\n",
                dir.display()
            ),
            Manager::Systemd { .. } => format!(
                "RemainAfterExit=yes\nEnvironment=\"NOOK_DATA_DIR={}\"\nExecStart=",
                dir.display()
            ),
        };
        assert!(text.contains(&named), "{text}");
        // A person turns off what is there, whatever it starts.
        assert_eq!(here.turn(false), Ok(State::Off));
    }
}

/// The same directory has the data, so the service is the same one.
#[test]
fn a_link_to_the_data_changes_nothing() {
    let home = TempHome::new();
    let linked = home.path().join("linked");
    fs::create_dir(home.nook_dir()).unwrap();
    symlink(home.nook_dir(), &linked).unwrap();
    let at_login = launchd(home.path(), "/opt/nook");
    assert_eq!(at_login.turn(true), Ok(State::On));
    let linked = AtLogin {
        nook: NookDir::new(linked),
        ..at_login
    };
    assert_eq!(linked.look(), Ok(State::On));
}

#[test]
fn a_path_that_means_something_else_to_the_system_is_refused() {
    let home = TempHome::new();
    for name in ["a&b", "a%h", "$HOME", "a\"b", "a\nb"] {
        for make in [launchd, systemd] {
            let at_login = make(home.path(), &format!("/opt/{name}/nook"));
            let error = at_login.turn(true).unwrap_err();
            assert!(
                error.ends_with("has a character that a service cannot have"),
                "{error}"
            );
            assert!(!at_login.file().exists());
        }
    }
}

#[test]
fn a_build_for_developers_changes_nothing() {
    let home = TempHome::new();
    let installed = launchd(home.path(), "/opt/nook");
    let build = AtLogin {
        is_for_developers: true,
        ..installed.clone()
    };
    build.turn(true).unwrap_err();
    assert_eq!(installed.look(), Ok(State::Off));
    installed.turn(true).unwrap();
    build.turn(false).unwrap_err();
    assert_eq!(installed.look(), Ok(State::On));
    // That of a test is one.
    AtLogin::own(&nook_in(home.path()))
        .unwrap()
        .turn(true)
        .unwrap_err();
}

#[test]
fn a_file_that_cannot_be_read_or_written_is_named() {
    let home = TempHome::new();
    let at_login = launchd(home.path(), "/opt/nook");
    let file = at_login.file();
    fs::create_dir_all(&file).unwrap();
    let error = at_login.look().unwrap_err();
    let says = format!("{} cannot be read: ", file.display());
    assert!(error.starts_with(&says), "{error}");
    let error = at_login.turn(true).unwrap_err();
    let says = format!("{} cannot be written: ", file.display());
    assert!(error.starts_with(&says), "{error}");
}

#[test]
fn the_system_decides_which_of_them_it_is() {
    let home = Path::new("/home/me");
    let at_login = AtLogin::of(Path::new("/opt/nook"), home, &nook_in(home));
    let is_launchd = at_login.manager == Manager::Launchd;
    assert_eq!(is_launchd, cfg!(target_os = "macos"));
    assert!(!at_login.is_for_developers);
}
