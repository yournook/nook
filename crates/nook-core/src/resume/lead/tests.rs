use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::*;
use crate::config::event::samples::sample_config;
use crate::environment::Environment;
use crate::event::AccountUsed;
use crate::paths::NookDir;

#[test]
fn a_lead_goes_on_unless_its_account_or_the_record_of_its_agent_is_in_the_way() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir_all(nook.root()).unwrap();
    let accounts = Accounts::new(nook.clone(), Environment::default());
    let agent = Agent {
        kind: Some("claude-code".parse().unwrap()),
        ..sample_config().agents.remove(0)
    };
    let record = home.path().join("record.jsonl");
    let mut talk = Talk {
        agent: agent.name.clone(),
        kind: agent.kind,
        session: Some("0a218508-f669-482b-ad25-ea58910aeb76".to_owned()),
        transcript: Some(record.clone()),
        ..Talk::new(1)
    };
    let mut env = BTreeMap::new();
    let goes_on = |talk: &Talk, env: &BTreeMap<_, _>| goes_on(talk, &agent, &accounts, env);
    let never = |goes_on, why: &str| match goes_on {
        GoesOn::Never(says) => assert!(says.starts_with(why), "{says}"),
        other => panic!("{other:?}"),
    };

    // Whatever is in the way of the old one does not matter then.
    let of_codex = Talk {
        kind: Some("codex".parse().unwrap()),
        ..talk.clone()
    };
    let another = "the last one was with Codex, and its agent \"plain\" is Claude Code";
    never(goes_on(&of_codex, &env), another);

    never(
        goes_on(&talk, &env),
        "the record of its last conversation is gone: ",
    );
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    assert_eq!(goes_on(&talk, &env), GoesOn::Yes);
    // A link to itself is an error for everyone, also for root.
    fs::remove_file(&record).unwrap();
    symlink(&record, &record).unwrap();
    let GoesOn::NotNow(why) = goes_on(&talk, &env) else {
        panic!("it is not gone");
    };
    let unread = "the record of its last conversation cannot be read: ";
    assert!(why.starts_with(unread), "{why}");
    fs::remove_file(&record).unwrap();
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();

    talk.account = Some(AccountUsed {
        id: "0000000a".to_owned().try_into().unwrap(),
        name: "work".parse().unwrap(),
    });
    let removed = "its last conversation began in the account \"work\", which was removed";
    never(goes_on(&talk, &env), removed);
    fs::write(nook.accounts_file(), "account = 7").unwrap();
    assert!(matches!(goes_on(&talk, &env), GoesOn::NotNow(_)));
    let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
    fs::write(nook.accounts_file(), there).unwrap();
    assert_eq!(goes_on(&talk, &env), GoesOn::Yes);
    env.insert("ANTHROPIC_API_KEY".to_owned(), "key".to_owned());
    let decided = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment";
    never(goes_on(&talk, &env), decided);

    talk.session = None;
    env.clear();
    never(
        goes_on(&talk, &env),
        "the ID of its last conversation is not known",
    );
}
