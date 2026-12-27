use super::*;

#[test]
fn only_what_ssh_says_can_be_over_when_it_is_tried_again() {
    let host = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    for (failure, stays) in [
        (Failure::NotInstalled(host.clone()), true),
        (Failure::TooOld(host.clone()), true),
        (Failure::Versions("update nook".to_owned()), true),
        (Failure::Other(host, "no route".to_owned()), false),
    ] {
        let error = anyhow::Error::new(failure);
        assert_eq!(Failure::stays(&error), stays, "{error:#}");
    }
    assert!(!Failure::stays(&anyhow::anyhow!("the disk is full")));
}

#[test]
fn a_name_that_ssh_would_take_for_an_option_is_refused() {
    let nook = NookDir::new("/home/me/.nook");
    for name in ["", "-oProxyCommand=evil", "a b", "a\nb"] {
        assert!(Host::new(name, &nook).is_err(), "{name:?}");
    }
    for name in ["build-server", "me@10.0.0.1"] {
        assert_eq!(Host::new(name, &nook).unwrap().to_string(), name);
    }
}

#[test]
fn connections_share_a_login_only_where_ssh_can_have_its_socket() {
    let control = |root: &str| control_path(&NookDir::new(root));
    let shared = control("/home/me/.nook").unwrap();
    assert_eq!(shared, "/home/me/.nook/ssh-%C");

    for strange in ["/home/100%/.nook", "/home/a b/.nook", "/home/${X}/.nook"] {
        assert_eq!(control(strange), None);
    }
    // With "/ssh-", the hash, and the suffix, this has 103 bytes, and then there is a 0.
    let longest = format!("/{}", "a".repeat(40));
    assert!(control(&longest).is_some());
    assert_eq!(control(&(longest + "a")), None);
}
