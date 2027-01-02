use std::path::Path;

use super::Codex;
use crate::{Adapter as _, Arg, Conversation, LeadContext, Sandbox};

#[test]
fn the_template_names_the_permissions_that_the_sandbox_needs() {
    let template = Codex.template(&["cargo test"], &Sandbox::default());
    let root: toml::Table = template.parse().unwrap();
    let agent = &root["agent"][0];
    assert_eq!(agent["kind"].as_str(), Some(Codex.name()));
    assert_eq!(agent["command"].as_str(), Some(Codex.program()));
    assert_eq!(agent["sandbox"].as_bool(), Some(true));
    for (key, first) in [("args", &["exec"][..]), ("interactive_args", &[])] {
        let args = agent[key].as_array().unwrap().iter();
        let args: Vec<_> = args.map(|arg| arg.as_str().unwrap()).collect();
        let rest = ["--sandbox", "workspace-write", "--", "{prompt}"];
        assert_eq!(args, [first, &rest].concat(), "{key}");
    }
}

#[test]
fn the_template_opens_what_it_is_given_except_this_machine() {
    let sandbox = Sandbox {
        hosts: vec!["a.io".to_owned()],
        write: vec!["~/a".to_owned()],
        localhost: true,
    };
    let root: toml::Table = Codex.template(&[], &sandbox).parse().unwrap();
    let agent = &root["agent"][0];
    assert_eq!(agent["sandbox_hosts"], vec!["a.io"].into());
    assert_eq!(agent["sandbox_write"], vec!["~/a"].into());
    assert!(agent.get("sandbox_localhost").is_none());
}

#[test]
fn a_lead_may_write_in_each_directory_that_it_works_in() {
    let args = ["--sandbox", "workspace-write"].map(str::to_owned);
    let start = Codex.lead(&LeadContext {
        args: &args,
        dir: Path::new("/group"),
        files: Path::new("/files"),
        nook: Path::new("/nook"),
        conversation: Conversation::New("1"),
        also: &["/app".to_owned(), "/api".to_owned()],
        about: None,
        asks_before: &[],
    });

    let start = start.unwrap();
    let nook = ["--add-dir", "/app", "--add-dir", "/api"].map(|arg| Arg::Nook(arg.to_owned()));
    assert_eq!(start.args[..4], nook);
    assert_eq!(start.args[4..], args.map(Arg::User));
    assert!(!start.asks);
}
