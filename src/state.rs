//! One pull request: its review state, failed checks and next task.

use crate::billing;
use crate::gh;
use crate::has_ci;
use crate::pr_ref::Pr;
use crate::rules::{self, Ctx, Review, Signals};
use crate::scripts;
use crate::text;
use regex::Regex;
use serde_json::Value;
use std::env;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

const THREADS_QUERY: &str =
    "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes { isResolved }
      }
    }
  }
}";

const THREADS_FILTER: &str = r#".data.repository.pullRequest.reviewThreads | [([.nodes[] | select(.isResolved | not)] | length), .pageInfo.hasNextPage, (.pageInfo.endCursor // "")] | @tsv"#;

static MOVED_BODY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^🤖 Review ([0-9]+): ([^\n]*)").unwrap());

/// An env var that is set and not empty.
fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

fn str_at(v: &Value, pointer: &str) -> String {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Review ids that pr-comments moved: the authenticated user's comments that carry the old-code answer.
fn moved_ids(comments: &[Value], me: &str, old: &str) -> Vec<i64> {
    if old.is_empty() {
        return Vec::new();
    }
    comments
        .iter()
        .filter(|c| str_at(c, "/user/login").to_lowercase() == me)
        .filter_map(|c| {
            let caps = MOVED_BODY.captures(c.get("body").and_then(Value::as_str).unwrap_or(""))?;
            if caps[2].starts_with(old) {
                caps[1].parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn run_code() -> String {
    var("RUN_CODE")
        .or_else(|| var("CLAUDE_CODE_SESSION_ID"))
        .unwrap_or_else(|| {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            format!("{secs}-{}", std::process::id())
        })
}

/// Every file name of the PR, with the old name of a renamed file.
fn changed_files(pr: &Pr) -> Result<Vec<String>, String> {
    let files = gh::pages(&format!("{}/pulls/{}/files", pr.api(), pr.number), None).map_err(|e| {
        format!(
            "{e}\npr-state.sh: could not list the files of {}#{}, so the docs/security/ review rule cannot be checked and no task is given. Fix the gh error above, then run this again. Run code: {}",
            pr.full(),
            pr.number,
            run_code()
        )
    })?;
    let mut names = Vec::new();
    for f in &files {
        names.push(text::raw(f.get("filename")));
        if let Some(prev) = f.get("previous_filename").and_then(Value::as_str) {
            names.push(prev.to_string());
        }
    }
    Ok(names)
}

/// Unresolved review threads, summed over every page.
fn open_threads(pr: &Pr) -> Result<u64, String> {
    let mut total = 0;
    let mut after = "null".to_string();
    loop {
        let page = gh::read(&[
            "api",
            "graphql",
            "-f",
            &format!("owner={}", pr.owner),
            "-f",
            &format!("name={}", pr.repo),
            "-F",
            &format!("number={}", pr.number),
            "-F",
            &format!("after={after}"),
            "-f",
            &format!("query={THREADS_QUERY}"),
            "--jq",
            THREADS_FILTER,
        ])?;
        let mut parts = page.trim_end_matches('\n').split('\t');
        let open: u64 = parts
            .next()
            .unwrap_or("")
            .parse()
            .map_err(|_| format!("bad thread count: {page}"))?;
        let more = parts.next() == Some("true");
        let next = parts.next().unwrap_or("").to_string();
        total += open;
        if !more {
            return Ok(total);
        }
        after = next;
    }
}

/// The task and the review state, as one JSON line.
pub fn run(pr: &Pr, arg: &str) -> Result<String, String> {
    let api = pr.api();
    let n = pr.number.as_str();

    let pull = gh::json(&format!("{api}/pulls/{n}"))?;
    let head = str_at(&pull, "/head/sha");
    let author = str_at(&pull, "/user/login");
    let file_count = pull
        .get("changed_files")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let me = str_at(&gh::json("user")?, "/login").to_lowercase();

    let reviews: Vec<Review> = gh::pages(&format!("{api}/pulls/{n}/reviews"), None)?
        .iter()
        .map(Review::from_json)
        .collect();

    let root = scripts::comments_root();
    let old = scripts::old_code_answer(&root);
    if old.is_empty() {
        eprintln!(
            "pr-state.sh: no old-code answer in {root}/judge/route/old_code.rein (pr-comments below 0.7.0?): a moved review still blocks"
        );
    }
    let comments = gh::pages(&format!("{api}/issues/{n}/comments"), None)?;
    let moved = moved_ids(&comments, &me, &old);

    let events = gh::pages(&format!("{api}/issues/{n}/events"), None)?;
    let retargeted = events
        .iter()
        .filter(|e| e.get("event").and_then(Value::as_str) == Some("base_ref_changed"))
        .map(|e| text::raw(e.get("created_at")))
        .max()
        .unwrap_or_default();

    let ctx = Ctx {
        head: &head,
        author: &author,
        me: &me,
        moved: &moved,
    };
    let mut review = rules::head_verdict(&reviews, &ctx).to_string();
    let mut stale = false;
    if !rules::fresh_review(&reviews, &head, &retargeted)
        && matches!(review.as_str(), "approved" | "agent approved")
    {
        review = "no review".into();
        stale = true;
    }
    if !retargeted.is_empty()
        && review == "no review"
        && rules::pre_retarget_approval(&reviews, &author, &retargeted)
    {
        stale = true;
    }

    let mut policy = false;
    let mut changed = Vec::new();
    if review == "no review" || review == "changes requested" {
        changed = changed_files(pr)?;
        policy = rules::policy_needed(file_count, &changed);
    }

    if review == "no review"
        && !policy
        && author.to_lowercase() == me
        && scripts::docs_only(arg)?
        && rules::only_docs(&changed)
    {
        review = "docs only".into();
    }

    if (review == "no review" || review == "changes requested") && !policy {
        let release = scripts::release_path(arg).unwrap_or_else(|_| "full".to_string());
        if rules::release_proven(&release) {
            review = "release proven".into();
        }
    }

    if review == "no review" && !stale && !policy {
        if scripts::review_need(arg, None)? == "false" {
            review = "agent approved".into();
        } else if let Some((prev_sha, prev_label)) = rules::prev_review(&reviews, &ctx) {
            let mut need =
                scripts::review_need(arg, Some(&prev_sha)).unwrap_or_else(|_| "true".into());
            if need != "false" && scripts::minor_fix(arg, &prev_sha).unwrap_or(false) {
                let compare = gh::json(&format!("{api}/compare/{prev_sha}...{head}"))?;
                let first = text::at(&compare, "/commits/0/sha");
                need = scripts::review_need(arg, Some(&first)).unwrap_or_else(|_| "true".into());
            }
            if need == "false" {
                review = prev_label.to_string();
            }
        }
    }

    let open = open_threads(pr)?;

    let check_runs = gh::pages(
        &format!("{api}/commits/{head}/check-runs"),
        Some("check_runs"),
    )?;
    let mut checks = Vec::new();
    let mut failed = Vec::new();
    for c in &check_runs {
        let slug = str_at(c, "/app/slug");
        let name = str_at(c, "/name");
        if rules::is_validation_check(&slug, &name) {
            continue;
        }
        let conclusion = text::raw(c.get("conclusion"));
        if rules::is_failed_conclusion(&conclusion) {
            failed.push((text::raw(c.get("id")), slug));
        }
        checks.push(conclusion);
    }

    let status = gh::json(&format!("{api}/commits/{head}/status"))?;
    let statuses: Vec<String> = status
        .get("statuses")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no statuses for {head}"))?
        .iter()
        .map(|s| text::raw(s.get("state")))
        .collect();

    let mut billed_checks = false;
    let mut real_checks = false;
    for (id, slug) in &failed {
        if slug == "github-actions" && billing::check_billed(&api, id)? {
            billed_checks = true;
        } else {
            real_checks = true;
        }
    }

    let run_list = gh::json(&format!("{api}/actions/runs?head_sha={head}&per_page=100"))?;
    let runs: Vec<String> = run_list
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no workflow_runs for {head}"))?
        .iter()
        .filter(|r| {
            let event = r.get("event").and_then(Value::as_str);
            let conclusion = r.get("conclusion").and_then(Value::as_str);
            r.get("head_sha").and_then(Value::as_str) == Some(head.as_str())
                && (conclusion != Some("startup_failure")
                    || event == Some("pull_request")
                    || event == Some("pull_request_target"))
        })
        .map(|r| text::raw(r.get("conclusion")))
        .collect();

    let failed_ci = checks
        .iter()
        .chain(&statuses)
        .any(|s| rules::is_failed_conclusion(s))
        || runs.iter().any(|r| rules::is_failed_run(r));

    let billing = if runs
        .iter()
        .any(|r| r == "startup_failure" || r == "failure")
    {
        match var("PR_STATE_BILLING") {
            Some(value) => value == "yes",
            None => billing::ci_billing(&api, &head)?,
        }
    } else {
        false
    };

    let real_failed = real_checks
        || statuses.iter().any(|s| rules::is_failed_conclusion(s))
        || (!billing && runs.iter().any(|r| r == "failure"));
    let billed_failure = billing || billed_checks;

    let has_ci = if checks.is_empty() && statuses.is_empty() && runs.is_empty() {
        match var("PR_STATE_HAS_CI") {
            Some(script) => scripts::has_ci_script(&script, arg)?,
            None => has_ci::has_ci(pr)?,
        }
    } else {
        false
    };

    let task = rules::next_task(&Signals {
        review: &review,
        open_threads: open,
        billed_failure,
        real_failed,
        failed_ci,
        has_ci,
    });
    Ok(format!(r#"{{"task":"{task}","review":"{review}"}}"#))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_ids_need_the_old_code_answer_and_the_user() {
        let comments: Vec<Value> = vec![
            serde_json::json!({"user": {"login": "Agent"}, "body": "🤖 Review 42: old code, moved to #9"}),
            serde_json::json!({"user": {"login": "someone"}, "body": "🤖 Review 43: old code, moved to #9"}),
            serde_json::json!({"user": {"login": "agent"}, "body": "🤖 Review 44: other"}),
        ];
        assert_eq!(
            moved_ids(&comments, "agent", "old code, moved to"),
            vec![42]
        );
        assert!(moved_ids(&comments, "agent", "").is_empty());
    }
}
