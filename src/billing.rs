//! Billing stops of GitHub Actions runs: a job that ran no step and whose
//! annotation names the billing message.

use crate::gh;
use crate::text;
use regex::Regex;
use std::sync::LazyLock;

static BILLING_MESSAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("account payments have failed|spending limit").unwrap());

/// True when the job ran no step and its annotation names the billing stop.
fn job_is_stop(api: &str, job: &str) -> Result<bool, String> {
    let steps = gh::read(&[
        "api",
        &format!("{api}/actions/jobs/{job}"),
        "--jq",
        r#"[.steps[]? | select(.conclusion == "success" or .conclusion == "failure")] | length"#,
    ])?;
    if steps.trim_end_matches('\n') != "0" {
        return Ok(false);
    }
    let messages = gh::read(&[
        "api",
        &format!("{api}/check-runs/{job}/annotations"),
        "--jq",
        ".[].message",
    ])?;
    Ok(BILLING_MESSAGE.is_match(&messages))
}

/// pr-state.sh reads a failed check's id as a job id. A read error counts as billed, so the task stops (fail closed).
pub fn check_billed(api: &str, check_id: &str) -> bool {
    job_is_stop(api, check_id).unwrap_or_else(|e| {
        eprintln!("{e}");
        true
    })
}

/// True when every pull request run of the head stopped for billing, and at least one did.
pub fn ci_billing(api: &str, head: &str) -> Result<bool, String> {
    let runs = gh::read(&[
        "api",
        &format!("{api}/actions/runs?head_sha={head}&per_page=100"),
        "--jq",
        r#".workflow_runs[] | select((.conclusion == "startup_failure" or .conclusion == "failure") and (.event == "pull_request" or .event == "pull_request_target")) | .id"#,
    ])?;
    let mut billed = false;
    let mut unbilled = false;
    for run in runs.lines().filter(|l| !l.is_empty()) {
        let mut run_billed = false;
        for job in gh::pages(&format!("{api}/actions/runs/{run}/jobs"), Some("jobs"))? {
            if job_is_stop(api, &text::raw(job.get("id")))? {
                run_billed = true;
            }
        }
        if run_billed {
            billed = true;
        } else {
            unbilled = true;
        }
    }
    Ok(billed && !unbilled)
}
