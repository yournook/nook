use nook_core::account::{AccountKey, AccountList, AccountReport, Override, Script};
use nook_core::config::Kind;

use super::{kind, listed, removal, used};

fn claude() -> Kind {
    kind("claude-code").unwrap()
}

/// The accounts `default` and `work` of Claude Code, with which so many agents work. The
/// second one is chosen.
fn list(running: [usize; 2]) -> AccountList {
    let id = Some("0000000a".to_owned().try_into().unwrap());
    let work = AccountKey { kind: claude(), id };
    let account = |key, name: &str, is_chosen, running| AccountReport {
        key,
        name: name.to_owned(),
        is_chosen,
        running,
        is_left_over: false,
    };
    AccountList {
        accounts: vec![
            account(claude().into(), "default", false, running[0]),
            account(work, "work", true, running[1]),
        ],
        ..AccountList::default()
    }
}

#[test]
fn a_kind_with_several_logins_has_its_name_and_that_of_its_program() {
    for (name, expected) in [
        ("claude", "claude-code"),
        ("claude-code", "claude-code"),
        ("codex", "codex"),
        ("opencode", "opencode"),
    ] {
        assert_eq!(kind(name).unwrap().name(), expected);
    }
    for name in ["Claude", ""] {
        let expected = "expected claude-code, codex, or opencode";
        assert_eq!(kind(name).unwrap_err(), expected);
    }
}

#[test]
fn who_removes_an_account_reads_whether_its_login_ends() {
    let [default, mut work] = <[_; 2]>::try_from(list([0, 0]).accounts).unwrap();
    let deletes = "Nook deletes its logins and conversations, but cannot sign out";
    for (name, is_left_over, without_sign_out, says) in [
        ("codex", false, false, "Nook signs out of it."),
        ("codex", true, false, "Its login may stay valid if Nook"),
        ("codex", false, true, "Its login may stay valid, because"),
        ("opencode", false, false, deletes),
        ("opencode", true, true, deletes),
    ] {
        (work.key.kind, work.is_left_over) = (kind(name).unwrap(), is_left_over);
        let text = removal(&work, without_sign_out);
        assert!(text.starts_with(says), "{text}");
        assert!(text.contains("New agents use \"default\" then."), "{text}");
        let names_the_rest = text.contains("What you did in OpenCode meanwhile can be in this");
        assert_eq!(names_the_rest, name == "opencode", "{text}");
    }
    assert!(!removal(&default, false).contains("New agents"));
}

#[test]
fn a_choice_says_which_agents_keep_another_account_and_what_decides_in_its_place() {
    let with = |running| {
        let mut list = list(running);
        let overrides = [claude(), kind("codex").unwrap()].map(|kind| Override {
            kind,
            variable: "A_KEY".to_owned(),
            projects: Some(vec!["app".to_owned()]),
            is_from_shell: false,
        });
        list.overrides = overrides.to_vec();
        let scripts = [claude(), kind("codex").unwrap()].map(|kind| Script {
            kind,
            command: "/own/agent-2".to_owned(),
            projects: vec!["shop".to_owned(), "web".to_owned()],
        });
        list.scripts = scripts.to_vec();
        used(&list, list.chosen(claude()))
    };
    let uses = "new agents of Claude Code use \"work\"\n";
    let no_effect = "The choice has no effect in app: A_KEY in its [env] decides about the \
                     login of Claude Code.\n\
                     The choice may have no effect in shop, web: Claude Code runs there \
                     through agent-2, which may choose the login itself.\n";
    assert_eq!(with([0, 3]), format!("{uses}{no_effect}"));
    let stay = "2 agents that run keep \"default\"\n";
    assert_eq!(with([2, 0]), format!("{uses}{stay}{no_effect}"));
}

#[test]
fn a_text_of_the_settings_cannot_change_the_terminal() {
    let mut list = list([0, 0]);
    list.overrides.push(Override {
        kind: claude(),
        variable: "A\u{1b}KEY".to_owned(),
        projects: Some(vec!["a\u{202e}pp".to_owned()]),
        is_from_shell: true,
    });
    list.scripts.push(Script {
        kind: claude(),
        command: "/own/\u{1b}[2J\nagent".to_owned(),
        projects: vec!["we\u{9b}b".to_owned()],
    });
    let says = r"The choice has no effect in a\u{202e}pp: A\u{1b}KEY in your login shell decides about the login of Claude Code.
The choice may have no effect in we\u{9b}b: Claude Code runs there through \u{1b}[2J agent, which may choose the login itself.
";
    for text in [listed(&list), used(&list, list.chosen(claude()))] {
        assert!(text.ends_with(says), "{text}");
    }
}

#[test]
fn the_list_says_how_many_agents_work_with_each_account() {
    let text = "Claude Code\n     default  1 agent runs\n  *  work     2 agents run\n";
    assert_eq!(listed(&list([1, 2])), text);
    let mut list = list([0, 0]);
    (list.accounts[1].is_chosen, list.accounts[1].is_left_over) = (false, true);
    let text = "Claude Code\n     default\n     work     left over, can only be removed\n";
    assert_eq!(listed(&list), text);
}
