use nook_client::ssh::Host;
use nook_core::system::paths::NookDir;

use nook_core::records::issue::Issue;
use nook_core::records::issue::agreement::{Agreement, AgreementPlan};

use super::{agreed_to, shown};

#[test]
fn the_question_names_the_machine_on_which_the_agent_works() {
    let nook = NookDir::new("/home/me/.nook");
    let build = Host::new("build", &nook).expect("the name is valid");
    let mut plan = AgreementPlan {
        issue: Issue {
            number: 53,
            url: "https://github.com/octo/app/issues/53".to_owned(),
            title: "Fix it".to_owned(),
            body: String::new(),
        },
        author: "mallory".to_owned(),
        agreement: Agreement::Missing,
        agreed_before: None,
    };
    let here = shown(&(&nook).into(), &plan);
    assert!(here.contains(" says, on your computer.\n"), "{here}");
    let build = build.into();
    let there = shown(&build, &plan);
    assert!(there.contains(" says, on build.\n"), "{there}");
    assert!(!there.contains("You agreed"), "{there}");

    plan.agreement = Agreement::Outdated;
    let again = shown(&build, &plan);
    let expected = "You agreed to another text before.\nmallory is no member";
    assert!(again.contains(expected), "{again}");
    assert!(again.contains(" says, on build.\n"), "{again}");
}

#[test]
fn the_command_that_reads_the_issues_now_is_for_the_same_machine() {
    let nook = NookDir::new("/home/me/.nook");
    let here = agreed_to(&(&nook).into(), 53);
    assert!(here.ends_with("or now with `nook issue sync`.\n"), "{here}");
    let build = Host::new("build", &nook).expect("the name is valid");
    let there = agreed_to(&build.into(), 53);
    let expected = "or now with `nook --host build issue sync`.\n";
    assert!(there.ends_with(expected), "{there}");
}
