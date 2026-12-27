use super::{overridden, put_in};
use crate::Arg;

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|&arg| arg.to_owned()).collect()
}

#[test]
fn an_override_names_its_key_in_every_form() {
    let args = owned(&["-c", "a=1", "-cb=2", "--config=c", "-c", " x.y = 1"]);
    assert_eq!(overridden(&args).unwrap(), ["a", "b", "c", "x.y"]);
}

#[test]
fn what_nook_adds_comes_after_exec_or_first_in_a_conversation() {
    let put = |user: &[&str]| {
        let args = put_in(owned(user), owned(&["+"])).into_iter();
        let args = args.map(|arg| match arg {
            Arg::Nook(arg) => format!("nook:{arg}"),
            Arg::User(arg) => arg,
        });
        args.collect::<Vec<_>>()
    };
    assert_eq!(
        put(&["-m", "x", "exec", "--", "{prompt}"]),
        ["-m", "x", "exec", "nook:+", "--", "{prompt}"]
    );
    assert_eq!(
        put(&["--", "exec"]),
        ["nook:+", "nook:--no-daemon", "--", "exec"]
    );
    assert_eq!(put(&["--no-daemon"]), ["nook:+", "--no-daemon"]);
}
