//! `nook task pr`, `nook task merge`, and `nook task close-pr`: the pull request of a task.

use anyhow::bail;
use clap::builder::NonEmptyStringValueParser;
use clap::{Args, ValueEnum};
use nook_client::text::one_line;
use nook_client::{self as client, Address};
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{MergeMethod, MergePlan, Plan, reviews_said};
use nook_core::task::{TaskId, TaskState};

use crate::{Here, host, status, terminal};

/// Push a passed task and open its pull request on GitHub.
///
/// Nook does this on its own when a task passes. Use this command if that is
/// turned off with `auto = false` under `[pull_request]`, if it failed, or if
/// the pull request was closed and you want another one.
///
/// Prints the repository, the branch, the number of commits, the title, and the
/// text, which has your prompt in a closed block, and then pushes without asking. The last line is the address of the pull
/// request. If the branch already has an open one, the commits go to that one, and
/// its title and text stay.
///
/// Only the commit that the checks ran on is pushed. It is refused, and nothing is
/// pushed, if the task is not Passed, if its branch has moved since the checks ran,
/// or if the pull request already has every commit. Nothing is forced, and nothing
/// is merged.
///
/// A task that started from the changes of others waits until those are merged, and is
/// refused before, because its pull request would show their changes too. It is also
/// refused if one of them has changed since. `--early` opens it all the same.
///
/// It needs a remote `origin` on github.com and the GitHub CLI, `gh`, with a login.
#[derive(Debug, Args)]
pub struct PrArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// The title of a new pull request [default: the title of `nook run --title`,
    /// or else the first line of what you wrote for the task].
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    title: Option<String>,
    /// Open a new pull request as a draft.
    #[arg(long)]
    draft: bool,
    /// Open it although the tasks that this one needs are not merged or have changed.
    #[arg(long)]
    early: bool,
    /// Print only JSON, in the shape that docs/status-json.md describes.
    #[arg(long)]
    json: bool,
}

/// Merge the open pull request of a task on GitHub.
///
/// Nook never does this on its own. The command does not ask, so it has to name the
/// pull request with `--pr`, and is refused without it. Prints the pull request, the
/// base branch, the commit, its checks, its review, and the way of merging, and then
/// merges. A merge cannot be undone.
///
/// It is refused, and nothing is merged, if the pull request is not that of the
/// task, if a check failed or still runs, if a request for changes has no answer, if
/// there is a conflict, or if GitHub refuses. There is no way around that. Only the
/// commit that the checks of Nook ran on is merged, so a push in between stops it.
///
/// Nook then closes the task and removes its worktree. The branch on GitHub is left
/// to the settings of the repository.
///
/// It needs the GitHub CLI, `gh`, with a login.
#[derive(Debug, Args)]
pub struct MergeArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// The number of the pull request that you want to merge.
    #[arg(long, value_name = "NUMBER")]
    pr: Option<u64>,
    /// How to merge it, if the repository allows that [default: the default of the
    /// repository, or else a merge commit].
    #[arg(long, value_enum)]
    method: Option<Method>,
}

/// How a pull request is merged, as GitHub calls it.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Method {
    /// With a merge commit.
    Merge,
    /// As one new commit.
    Squash,
    /// With every commit made again on top of the base branch.
    Rebase,
}

impl From<Method> for MergeMethod {
    fn from(method: Method) -> Self {
        match method {
            Method::Merge => Self::Merge,
            Method::Squash => Self::Squash,
            Method::Rebase => Self::Rebase,
        }
    }
}

/// Close the open pull request of a task on GitHub without a merge.
///
/// Does not ask, because a closed pull request can be opened again on GitHub. The
/// task, its worktree, and its branches stay, and the task needs you: let its agent do
/// it again, or drop it.
///
/// It needs the GitHub CLI, `gh`, with a login.
#[derive(Debug, Args)]
pub struct ClosePrArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// Why you close it. It becomes a comment on the pull request.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    reason: Option<String>,
}

/// Pushes the task and opens its pull request, with `title` if there is one. Says what
/// goes where before it is pushed, and the address afterwards, or with `json` only the
/// result.
pub fn open_pull_request(here: &mut Here, args: PrArgs) -> anyhow::Result<()> {
    let PrArgs {
        task_id: id,
        title,
        draft,
        early,
        json,
    } = args;
    let request = Request::PlanPullRequest {
        project: here.name(),
        task: id,
    };
    let mut plan = match here.connection.request(&request)? {
        Response::PullRequestPlan(plan) => *plan,
        other => return Err(client::unexpected(other)),
    };
    if let Some(reason) = too_early(&here.daemon, &plan).filter(|_| !early) {
        bail!(
            "it is too early for a pull request of task {id}, so nothing was pushed: {}; open it \
             all the same with --early",
            one_line(&reason)
        );
    }
    if let Some(title) = title
        && plan.target.pull_request.is_none()
    {
        plan.title = title;
    }
    if !json {
        terminal::print(&plan_summary(&here.daemon, &plan, draft))?;
    }
    let request = Request::OpenPullRequest {
        project: here.name(),
        task: id,
        target: plan.target,
        title: plan.title,
        draft,
    };
    let (task, pull_request) = match here.connection.request(&request)? {
        Response::PullRequest { task, pull_request } => (*task, *pull_request),
        other => return Err(client::unexpected(other)),
    };
    if json {
        let pushed = status::Pushed { task, pull_request };
        return terminal::print(&status::to_json(&here.project, pushed)?);
    }
    terminal::print(&format!("\n{}\n", one_line(&pull_request.url)))
}

/// Why it is too early for what `plan` does, if it is.
fn too_early(daemon: &Address, plan: &Plan) -> Option<String> {
    let early = plan.target.early.as_deref();
    early.map(|early| host::commands_in(daemon, early))
}

/// What is pushed where, and what Nook writes into a new pull request.
fn plan_summary(daemon: &Address, plan: &Plan, draft: bool) -> String {
    let target = &plan.target;
    let commits = match plan.from_base {
        0 => plan.commits.to_string(),
        count => format!(
            "{}, with {count} from your {} that GitHub does not have",
            plan.commits, target.base
        ),
    };
    let into = match target.pull_request {
        Some(number) => format!("pull request #{number}, whose title and text stay"),
        None if draft => format!("{}, as a draft", target.base),
        None => target.base.clone(),
    };
    let mut facts = vec![
        ["repository", &target.repository],
        ["branch", &plan.branch],
        ["commits", &commits],
        ["into", &into],
        ["title", &plan.title],
    ];
    let early = too_early(daemon, plan);
    facts.extend(early.as_deref().map(|early| ["too early", early]));
    let facts: Vec<_> = { facts.into_iter() }
        .map(|fact| fact.map(one_line))
        .collect();
    let facts = status::table("", &facts);
    if target.pull_request.is_some() {
        return facts;
    }
    format!("{facts}\ntext\n{}", status::indented(&plan.body))
}

/// Merges the pull request of the task if its number is `number`, with `method` or else
/// the default of the repository. Says what is merged how before it is done, and what
/// became of the task afterwards.
pub fn merge(
    here: &mut Here,
    MergeArgs {
        task_id: id,
        pr: number,
        method,
    }: MergeArgs,
) -> anyhow::Result<()> {
    let method = method.map(MergeMethod::from);
    let request = Request::PlanMerge {
        project: here.name(),
        task: id,
    };
    let plan = match here.connection.request(&request)? {
        Response::MergePlan(plan) => *plan,
        other => return Err(client::unexpected(other)),
    };
    let open = plan.target.number;
    match number {
        Some(number) if number == open => {}
        Some(number) => {
            bail!("nothing was merged: the pull request of task {id} is #{open} and not #{number}")
        }
        None => bail!(
            "nothing was merged: name the pull request with `--pr {open}` to merge #{open} \"{}\" into {}",
            one_line(&plan.title),
            one_line(&plan.target.base)
        ),
    }
    let Some(method) = method.or(plan.methods.first().copied()) else {
        bail!("nothing was merged: the repository allows no way of merging");
    };
    if !plan.methods.contains(&method) {
        let allowed: Vec<&str> = plan.methods.iter().map(|known| known.as_str()).collect();
        bail!(
            "nothing was merged: the repository does not allow {method}, but {}",
            allowed.join(", ")
        );
    }
    terminal::print(&merge_summary(&plan, method))?;
    let task = here.connection.request_task(&Request::MergePullRequest {
        project: here.name(),
        task: id,
        target: plan.target,
        method,
    })?;
    terminal::print(&if task.state == TaskState::Merged {
        format!("\nmerged pull request #{open} and closed task {id}\n")
    } else {
        format!("\nmerged pull request #{open}, and task {id} is still open\n")
    })
}

/// What is merged where and how, and what GitHub says about it.
fn merge_summary(plan: &MergePlan, method: MergeMethod) -> String {
    let target = &plan.target;
    let facts = [
        ["repository", &target.repository],
        [
            "pull request",
            &format!("#{} {}", target.number, plan.title),
        ],
        ["into", &target.base],
        ["commit", &target.commit],
        ["checks", &plan.checks_said()],
        ["review", &reviews_said(&plan.reviews)],
        ["method", method.as_str()],
    ];
    status::table("", &facts.map(|fact| fact.map(one_line)))
}

/// Closes the pull request of the task without a merge, with `reason` as a comment
/// there, and says so.
pub fn close_pull_request(here: &mut Here, args: ClosePrArgs) -> anyhow::Result<()> {
    let ClosePrArgs {
        task_id: id,
        reason,
    } = args;
    let Some(open) = here.details(id)?.pull_request else {
        bail!("task {id} has no open pull request");
    };
    here.connection.request_task(&Request::ClosePullRequest {
        project: here.name(),
        task: id,
        number: open.number,
        reason,
    })?;
    println!("closed pull request #{} of task {id}", open.number);
    Ok(())
}

#[cfg(test)]
mod tests {
    use nook_client::ssh::Host;
    use nook_core::paths::NookDir;
    use nook_core::pull_request::{Plan, Target};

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
}
