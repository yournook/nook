use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::{Sandbox, check_programs};

#[test]
fn on_linux_the_missing_packages_are_named_with_how_to_install_them() {
    let programs = [("bwrap", "bubblewrap"), ("socat", "socat")];
    let root = std::env::temp_dir().join(format!("nook-programs-{}", std::process::id()));
    let (bwrap, socat) = (root.join("a"), root.join("b"));
    for (dir, program) in [(&bwrap, "bwrap"), (&socat, "socat")] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(program), "").unwrap();
    }
    // A directory of that name is no program.
    fs::create_dir_all(bwrap.join("socat")).unwrap();
    let with_path = |os, dirs: &[&PathBuf], is_lead| {
        let path = std::env::join_paths(dirs).unwrap();
        let environment = BTreeMap::from([("PATH".into(), path)]);
        check_programs(os, &environment, &programs, is_lead)
    };
    let check = |os, dirs: &[&PathBuf]| with_path(os, dirs, false);
    let missing = |named: &str, packages: &str, without: &str| {
        Err(format!(
            "its sandbox needs packages that are missing: {named}. Run `sudo apt-get install \
             {packages}` on Debian and Ubuntu, or `sudo dnf install {packages}` on Fedora{without}"
        ))
    };
    let without = ", or set sandbox = false in its [[agent]]";
    let error = |named: &str, packages: &str| missing(named, packages, without);
    let both = error("bubblewrap, socat", "bubblewrap socat");
    let none = BTreeMap::new();

    assert_eq!(check("linux", &[&bwrap, &socat]), Ok(()));
    assert_eq!(check("linux", &[&bwrap]), error("socat", "socat"));
    assert_eq!(check("linux", &[&socat]), error("bubblewrap", "bubblewrap"));
    assert_eq!(check("linux", &[&root]), both);
    assert_eq!(check_programs("linux", &none, &programs, false), both);
    assert_eq!(check("macos", &[&root]), Ok(()));
    // The sandbox of a lead is on whatever its `[[agent]]` says.
    let of_lead = with_path("linux", &[&bwrap], true);
    assert_eq!(of_lead, missing("socat", "socat", ""));
    fs::remove_dir_all(&root).unwrap();
}

/// A directory with a home folder in it, which is deleted at the end.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("nook-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("home")).unwrap();
        Self(root.canonicalize().unwrap())
    }

    /// The path of `below` in the home folder.
    fn path(&self, below: &str) -> String {
        let path = self.0.join("home").join(below);
        path.to_str().unwrap().to_owned()
    }

    /// What an agent with this home gets for the directory `write`.
    fn writable(&self, write: &str) -> Result<Vec<String>, String> {
        let sandbox = Sandbox {
            write: vec![write.to_owned()],
            ..Sandbox::default()
        };
        let home = self.0.join("home");
        sandbox.writable(&BTreeMap::from([("HOME".into(), home.into())]))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_directory_is_opened_by_its_real_path_also_before_it_exists() {
    let home = Home::new("opened");
    let cache = home.path("Library/Caches/tool");
    let expected = Ok(vec![cache.clone()]);

    assert_eq!(home.writable("~/Library/Caches/tool"), expected);
    fs::create_dir_all(&cache).unwrap();
    assert_eq!(home.writable("~/Library/Caches/tool/"), expected);
    assert_eq!(home.writable(&cache), expected);
    let similar = home.path(".nook-cache");
    assert_eq!(home.writable("~/.nook-cache"), Ok(vec![similar]));

    // Nothing in the sandbox can change a link above the directory.
    let link = home.0.join("link");
    symlink(home.path("Library"), &link).unwrap();
    for below in ["Caches/tool", "Caches/new"] {
        let through = link.join(below);
        let real = home.path("Library") + "/" + below;
        assert_eq!(
            home.writable(through.to_str().unwrap()),
            Ok(vec![real]),
            "{below}"
        );
    }
}

#[test]
fn a_directory_that_would_undo_the_sandbox_is_refused() {
    let home = Home::new("refused");
    for (write, kept) in [
        (&*home.path(""), ".nook"),
        (home.0.to_str().unwrap(), ".nook"),
        ("/", ".nook"),
        ("~/.nook", ".nook"),
        ("~/.nook/projects", ".nook"),
        ("~/.claude", ".claude"),
        ("~/.codex", ".codex"),
        ("~/.config", ".config/opencode"),
        ("~/.ssh/keys", ".ssh"),
        ("~/Library", "Library/LaunchAgents"),
    ] {
        let expected = format!(
            "`sandbox_write` of its [[agent]] has {write:?}, which would let commands change \
             {} and get around the sandbox: name only the directory that a tool needs",
            home.path(kept)
        );
        assert_eq!(home.writable(write), Err(expected));
    }

    // Someone can keep their settings elsewhere, behind a link.
    let settings = home.path("dotfiles/claude");
    fs::create_dir_all(&settings).unwrap();
    symlink(&settings, home.path(".claude")).unwrap();
    let error = home.writable("~/dotfiles").unwrap_err();
    assert!(error.contains(&settings), "{error}");
}

#[test]
fn a_link_or_a_file_in_place_of_a_directory_is_refused() {
    let home = Home::new("links");
    fs::create_dir(home.path("documents")).unwrap();
    symlink(home.path("documents"), home.path("cache")).unwrap();
    fs::write(home.path(".profile"), "").unwrap();
    for write in ["~/cache", "~/cache/", "~/.profile"] {
        let expected = format!(
            "`sandbox_write` of its [[agent]] has {write:?}, which is a link or a file: name \
             the directory itself, without the link"
        );
        assert_eq!(home.writable(write), Err(expected));
    }
}

#[test]
fn without_a_home_only_a_sandbox_that_opens_no_directory_is_clear() {
    let environment = BTreeMap::new();
    assert_eq!(Sandbox::default().writable(&environment), Ok(Vec::new()));
    let sandbox = Sandbox {
        write: vec!["/cache".to_owned()],
        ..Sandbox::default()
    };
    let error = sandbox.writable(&environment).unwrap_err();
    assert!(error.starts_with("there is no HOME"), "{error}");
}

#[test]
fn a_directory_is_one_path_from_the_top_or_from_the_home() {
    for dir in ["/cache", "/opt/a b/", "~/.cache/uv", "~/Library/Caches/x"] {
        assert!(Sandbox::is_directory(dir), "{dir}");
    }
    for other in [
        "",
        "/",
        "~",
        "~/",
        "cache",
        "./cache",
        "~me/cache",
        "$HOME/cache",
        "~/../me",
        "/a/../b",
        "//cache",
        "~/*",
        "/a?",
        "/[ab",
        "/ab]",
    ] {
        assert!(!Sandbox::is_directory(other), "{other:?}");
    }
}

#[test]
fn people_read_what_is_open() {
    let owned = |texts: &[&str]| texts.iter().map(|&text| text.to_owned()).collect();
    for (hosts, write, localhost, expected) in [
        (&[][..], &[][..], false, "no host"),
        (&[], &[], true, "only localhost"),
        (&["a.io", "b.io"], &[], false, "only a.io, b.io"),
        (&["a.io"], &[], true, "only a.io, localhost"),
        (
            &[],
            &["~/a", "/b"],
            false,
            "no host and can also write in ~/a, /b",
        ),
    ] {
        let sandbox = Sandbox {
            hosts: owned(hosts),
            write: owned(write),
            localhost,
        };
        let expected = format!("a sandbox for its commands, which reach {expected}");
        assert_eq!(sandbox.describe(), expected);
    }
}

#[test]
fn a_host_is_a_name_without_anything_around_it() {
    for host in [
        "crates.io",
        "localhost",
        "10.0.0.1",
        "a-b.c",
        "*.example.com",
    ] {
        assert!(Sandbox::is_host(host), "{host}");
    }
    for other in [
        "",
        "*",
        "*.com",
        "*.",
        "a.*.com",
        "crates..io",
        "https://crates.io",
        "crates.io/api",
        "crates.io:443",
        " crates.io",
    ] {
        assert!(!Sandbox::is_host(other), "{other:?}");
    }
}
