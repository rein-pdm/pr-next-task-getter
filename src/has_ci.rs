//! Native port of has-ci.sh: whether a pull request gets CI at all.

use crate::gh;
use crate::pr_ref::Pr;
use crate::rules::{NON_CI_APPS, is_non_ci_app};
use crate::text;
use regex::Regex;
use serde_json::Value;
use std::env;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

static COMMENT_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[[:space:]]+#.*$").unwrap());
static COMMENT_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#.*$").unwrap());
static ON_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^("on"|'on'|on)[[:space:]]*:"#).unwrap());
static TOP_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^[:space:]-]").unwrap());

/// The head and base shas, the head branch and the head repo of the PR.
struct Refs {
    head: String,
    base: String,
    head_ref: String,
    head_repo: String,
}

/// Whether the PR gets CI: check suites, statuses or a workflow that runs on it.
pub fn has_ci(pr: &Pr) -> Result<bool, String> {
    let api = pr.api();
    let pull = gh::json(&format!("{api}/pulls/{}", pr.number))?;
    let refs = Refs {
        head: text::at(&pull, "/head/sha"),
        base: text::at(&pull, "/base/sha"),
        head_ref: text::at(&pull, "/head/ref"),
        head_repo: pull
            .pointer("/head/repo/full_name")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string(),
    };

    let (external, statuses) = ci_counts(&api, &refs.head)?;
    if external > 0 || statuses > 0 {
        return Ok(true);
    }
    if has_trigger(&api, &refs.head, "pull_request")?
        || has_trigger(&api, &refs.base, "pull_request_target")?
    {
        let runs = gh::json(&format!(
            "{api}/actions/runs?head_sha={}&per_page=100",
            refs.head
        ))?;
        let pr_runs = runs
            .get("workflow_runs")
            .and_then(Value::as_array)
            .map_or(0, |list| {
                list.iter()
                    .filter(|r| {
                        matches!(
                            r.get("event").and_then(Value::as_str),
                            Some("pull_request" | "pull_request_target")
                        )
                    })
                    .count()
            });
        return Ok(pr_runs > 0 || fresh(pr, &refs)?);
    }
    if has_trigger(&api, &refs.base, "pull_request")? {
        return Ok(true);
    }
    let (base_external, base_statuses) = ci_counts(&api, &refs.base)?;
    Ok((base_external > 0 || base_statuses > 0) && fresh(pr, &refs)?)
}

/// Non-Actions check suites with runs, and statuses whose context names no non-CI app.
fn ci_counts(api: &str, sha: &str) -> Result<(u64, u64), String> {
    let suites = gh::json(&format!("{api}/commits/{sha}/check-suites"))?;
    let suites = suites
        .get("check_suites")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("no check_suites for {sha}"))?;
    let external = suites
        .iter()
        .filter(|s| {
            let slug = s.pointer("/app/slug").and_then(Value::as_str);
            s.get("latest_check_runs_count")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                > 0
                && !is_non_ci_app(slug.unwrap_or(""))
                && slug != Some("github-actions")
        })
        .count() as u64;

    let statuses = gh::json(&format!("{api}/commits/{sha}/statuses"))?;
    let statuses = statuses
        .as_array()
        .ok_or_else(|| format!("no statuses for {sha}"))?;
    let counted = statuses
        .iter()
        .filter(|s| {
            let context = s
                .get("context")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            !NON_CI_APPS.iter().any(|app| context.contains(app))
        })
        .count() as u64;
    Ok((external, counted))
}

/// Whether the head was pushed within the grace window, from its push time or its commit date.
fn fresh(pr: &Pr, refs: &Refs) -> Result<bool, String> {
    let api = pr.api();
    let mut pushed: Option<String> = None;
    if refs.head_repo == pr.full() {
        let git_ref = text::uri_encode(&format!("refs/heads/{}", refs.head_ref));
        let activity = gh::json(&format!(
            "{api}/activity?ref={git_ref}&activity_type=push&per_page=10"
        ))?;
        pushed = activity
            .as_array()
            .and_then(|list| {
                list.iter()
                    .find(|a| a.get("after").and_then(Value::as_str) == Some(refs.head.as_str()))
            })
            .and_then(|a| a.get("timestamp"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    let at = match pushed {
        Some(at) => at,
        None => {
            let commit = gh::json(&format!("{api}/commits/{}", refs.head))?;
            text::at(&commit, "/commit/committer/date")
        }
    };
    let then = text::epoch_seconds(&at).ok_or_else(|| format!("cannot read time {at}"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    Ok(now - then <= grace_seconds())
}

fn grace_seconds() -> i64 {
    env::var("HAS_CI_GRACE_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600)
}

/// The uri-encoded workflow file names at a ref. A missing directory has none.
fn workflow_names(api: &str, git_ref: &str) -> Result<Vec<String>, String> {
    let out = match gh::read_no_404(&[
        "api",
        "-X",
        "GET",
        &format!("{api}/contents/.github/workflows"),
        "-f",
        &format!("ref={git_ref}"),
        "--jq",
        r#".[] | select(.type == "file") | .name | @uri"#,
    ]) {
        Ok(out) => out,
        Err(e) if e.contains("HTTP 404") => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(out
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// Whether a workflow at the ref runs on the trigger.
fn has_trigger(api: &str, git_ref: &str, trigger: &str) -> Result<bool, String> {
    for name in workflow_names(api, git_ref)? {
        if !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let body = gh::read(&[
            "api",
            "-X",
            "GET",
            &format!("{api}/contents/.github/workflows/{name}"),
            "-f",
            &format!("ref={git_ref}"),
            "-H",
            "Accept: application/vnd.github.raw",
        ])?;
        if on_trigger(&body, trigger) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reads the `on:` block as text, as the awk program of has-ci.sh does.
/// shortcut: reads the on: block as text, not YAML; upgrade to a YAML parser when that misjudges.
fn on_trigger(body: &str, trigger: &str) -> bool {
    let pattern = Regex::new(&format!(r"(^|[^A-Za-z_]){trigger}([^A-Za-z_]|$)")).unwrap();
    let mut in_on = false;
    let mut line = String::new();
    let mut found = false;
    for raw in body.lines() {
        let no_tail = COMMENT_TAIL.replace(raw, "").into_owned();
        let stripped = COMMENT_LINE.replace(&no_tail, "").into_owned();
        if ON_LINE.is_match(&stripped) {
            let rest = stripped.split_once(':').map_or("", |(_, r)| r).to_string();
            in_on = rest.chars().all(char::is_whitespace);
            line = rest;
        } else if TOP_KEY.is_match(&stripped) {
            in_on = false;
        }
        if (in_on || !line.is_empty()) && pattern.is_match(&stripped) {
            found = true;
        }
        line.clear();
    }
    found
}
