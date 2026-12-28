//! The examples of the messages about the accounts.

use std::num::NonZeroU16;

use nook_agent::Kind;

use crate::account::event::samples;
use crate::account::{AccountKey, AccountList, AccountReport, Override, Script};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::terminal::TerminalSize;

fn sample_key() -> AccountKey {
    AccountKey {
        kind: Kind::of_template(),
        id: Some(samples::sample_account().id),
    }
}

fn sample_report() -> AccountReport {
    AccountReport {
        key: sample_key(),
        name: "work".to_owned(),
        is_chosen: true,
        running: 2,
        is_left_over: true,
    }
}

pub(super) fn sample_accounts() -> AccountList {
    let kind = Kind::of_template();
    let default = AccountReport {
        key: kind.into(),
        name: "default".to_owned(),
        is_chosen: false,
        running: 0,
        is_left_over: false,
    };
    let projects = || vec!["app".to_owned(), "web".to_owned()];
    let of = |projects: Option<Vec<String>>| Override {
        kind,
        variable: "SOME_KEY".to_owned(),
        is_from_shell: projects.is_none(),
        projects,
    };
    let script = Script {
        kind,
        command: "/bin/my-agent".to_owned(),
        projects: projects(),
    };
    AccountList {
        accounts: vec![default, sample_report()],
        overrides: vec![of(None), of(Some(projects()))],
        scripts: vec![script],
        without_usage: vec![kind],
        problem: Some("the file is not there".to_owned()),
    }
}

pub(super) fn all() -> Samples {
    let mut responses = samples::all();
    responses.extend([
        Response::Accounts(sample_accounts()),
        Response::AccountAdded(sample_report()),
    ]);
    Samples {
        requests: vec![
            Request::ListAccounts,
            Request::AddAccount {
                kind: Kind::of_template(),
                name: "work".parse().unwrap(),
                size: TerminalSize {
                    rows: NonZeroU16::new(24).unwrap(),
                    cols: NonZeroU16::new(80).unwrap(),
                },
            },
            Request::UseAccount(sample_key()),
            Request::UseAccount(Kind::of_template().into()),
            Request::RenameAccount {
                account: sample_key(),
                name: "private".parse().unwrap(),
            },
            Request::RemoveAccount {
                account: sample_key(),
                without_sign_out: false,
            },
        ],
        responses,
        ..Samples::default()
    }
}
