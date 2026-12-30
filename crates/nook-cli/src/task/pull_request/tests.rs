use nook_client::ssh::Host;
use nook_core::records::pull_request::{Plan, Target};
use nook_core::system::paths::NookDir;

use super::plan_summary;

#[test]
fn a_plan_that_is_too_early_names_the_command_for_the_same_machine() {
    let plan = Plan {
        target: Target {
            repository: "octo/app".to_owned(),
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            pull_request: Some(5),
            early: Some("`nook task update 3` brings the branch up to date".to_owned()),
        },
        branch: "nook/3".to_owned(),
        commits: 1,
        from_base: 0,
        title: "Name `nook status`".to_owned(),
        body: String::new(),
    };
    let nook = NookDir::new("/home/me/.nook");
    let build = Host::new("build", &nook).expect("the name is valid");

    let here = plan_summary(&(&nook).into(), &plan, false);
    let there = plan_summary(&build.into(), &plan, false);

    assert!(here.contains("`nook task update 3`"), "{here}");
    assert!(
        there.contains("`nook --host build task update 3`"),
        "{there}"
    );
    // What the user wrote stays.
    assert!(there.contains("Name `nook status`"), "{there}");
}
