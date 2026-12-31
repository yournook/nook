//! The accounts of Claude Code and of Codex.

use std::time::Duration;

use nook_protocol::account::{AccountId, AccountKey, AccountList, AccountReport, Override, Script};
use nook_protocol::config::Kind;
use nook_protocol::protocol::SessionOutput;
use nook_protocol::usage::{LimitKind, Usage};

use super::*;
use crate::session::{Command, Update as SessionUpdate, What};

/// The account `work` of Claude Code.
pub(crate) fn work() -> AccountKey {
    AccountKey {
        kind: Kind::of_template(),
        id: Some(AccountId::try_from("00c0ffee".to_owned()).unwrap()),
    }
}

/// The account that everybody has.
fn default_of(kind: Kind) -> AccountReport {
    AccountReport {
        key: kind.into(),
        name: "default".to_owned(),
        is_chosen: true,
        running: 0,
        is_left_over: false,
    }
}

/// What a user has who added no account.
pub(crate) fn no_added_account() -> AccountList {
    AccountList {
        accounts: [Kind::of_template(), codex()].map(default_of).to_vec(),
        ..AccountList::default()
    }
}

/// The same with the account [`work`]. New agents use the account `chosen`.
pub(crate) fn with_work(chosen: AccountKey) -> AccountList {
    let mut list = no_added_account();
    let report = AccountReport {
        key: work(),
        name: "work".to_owned(),
        ..default_of(Kind::of_template())
    };
    list.accounts.insert(1, report);
    for account in &mut list.accounts[..2] {
        account.is_chosen = account.key == chosen;
    }
    list
}

/// The same after a removal of [`work`] that did not come to its end.
pub(crate) fn left_over() -> AccountList {
    let mut list = with_work(Kind::of_template().into());
    list.accounts[1].is_left_over = true;
    list
}

pub(crate) fn opencode() -> Kind {
    "opencode".parse().unwrap()
}

/// What a user has whose projects also use `OpenCode`, with the account `private` of it.
pub(crate) fn with_opencode() -> AccountList {
    let mut list = no_added_account();
    let default = default_of(opencode());
    let private = AccountReport {
        key: AccountKey {
            kind: opencode(),
            ..work()
        },
        name: "private".to_owned(),
        is_chosen: false,
        ..default.clone()
    };
    list.accounts.extend([default, private]);
    list.without_usage.push(opencode());
    list
}

/// The usage of the accounts of [`with_work`]: `default` of Claude Code is at its limit.
pub(crate) fn usage_with_work() -> Vec<Usage> {
    let mut all = usage([100, 61]);
    all.push(usage_of_work([5, 49]));
    all.push(usage_of_codex([30, 12]));
    all
}

pub(crate) fn usage_of_work(shares: [u32; 2]) -> Usage {
    Usage {
        account: work().id,
        ..usage(shares).remove(0)
    }
}

/// Lets the sign-in that is open begin, and the agent print `output`. Returns its number.
pub(crate) fn sign_in_says(app: &mut App, size: (u16, u16), output: &str) -> u64 {
    render(app, size.0, size.1);
    app.settle_sign_in();
    let begun = app.to_sign_in.iter().find_map(|command| match command {
        Command::SignIn { number, size, .. } => Some((*number, *size)),
        _ => None,
    });
    let (number, terminal) = begun.unwrap();
    let bytes = output.as_bytes().to_vec();
    for message in [
        Response::SessionResized(terminal),
        Response::SessionOutput(SessionOutput { bytes }),
    ] {
        let what = What::Message(message);
        assert!(app.sign_in_said(SessionUpdate { number, what }).is_none());
    }
    number
}

/// The screens with several accounts: the dialog, its questions, the sign-in, and the places
/// that name an account.
pub(crate) fn accounts_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let default = AccountKey::from(Kind::of_template());
    let with = |accounts: AccountList, keys: &str| {
        let (tasks, results) = like_the_design();
        let mut app = app(scheme, tasks);
        app.spaces.shown_mut().select(results.details.task.id);
        app.settle_details();
        render(&mut app, size.0, size.1);
        give_results(&mut app, results);
        (app.here().usage, app.here().accounts) = (Some(usage_with_work()), accounts);
        press_keys(&mut app, keys);
        app
    };
    let mut two = with_work(default);
    two.accounts[0].running = 2;
    let mut overridden = with_work(work());
    overridden.overrides.push(Override {
        kind: Kind::of_template(),
        variable: "ANTHROPIC_API_KEY".to_owned(),
        projects: Some(vec!["api".to_owned()]),
        is_from_shell: false,
    });
    overridden.scripts.push(Script {
        kind: Kind::of_template(),
        command: "/home/user/bin/claude-of-work".to_owned(),
        projects: vec!["shop".to_owned(), "web".to_owned()],
    });
    let stopped = || {
        let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
        let mut app = app(scheme, vec![stopped]);
        (app.here().usage, app.here().accounts) = (Some(usage_with_work()), with_work(work()));
        render(&mut app, size.0, size.1);
        type_keys(&mut app, "t");
        give_resume(&mut app, None);
        app
    };
    let mut signs_in = with(two.clone(), "ujj\nprivate\n");
    sign_in_says(
        &mut signs_in,
        size,
        "Opening browser to sign in\r\nIf it did not open, visit \
         https://example.com/login?code=true\r\n\r\nPaste code here if prompted > ",
    );
    let mut failed = with(two.clone(), "ujj\nprivate\n");
    let number = sign_in_says(&mut failed, size, "The code is not valid.\r\n");
    let why = "claude auth login ended with exit status 1, so there is no new account.";
    let what = What::Lost(why.to_owned());
    failed.sign_in_said(SessionUpdate { number, what });
    vec![
        ("accounts", with(two.clone(), "uj")),
        ("accounts-add", with(two.clone(), "ujj\nprivate")),
        ("accounts-remove", with(two, "ujD")),
        ("accounts-sign-in", signs_in),
        ("accounts-sign-in-failed", failed),
        ("accounts-override", with(overridden, "u")),
        ("accounts-left-over", with(left_over(), "uj")),
        ("accounts-opencode", with(with_opencode(), "ujjjjj")),
        ("accounts-opencode-remove", with(with_opencode(), "ujjjjjD")),
        ("accounts-board", with(with_work(work()), "")),
        ("accounts-limit-resume", stopped()),
    ]
}

#[test]
fn the_accounts_are_in_the_dialog_of_the_usage_and_named_where_there_are_several() {
    crate::golden::golden_screens(accounts_screens);
}
