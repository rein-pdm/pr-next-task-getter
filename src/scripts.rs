//! Helper scripts that still run as bash subprocesses: review-need, docs-only,
//! minor-fix and release-facts. Each env var names a replacement script for tests.

use crate::text;
use regex::Regex;
use serde_json::Value;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

/// The OLD-CODE answer line in pr-comments, as its sed pattern reads it.
static OLD_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^.*"🤖 Review <numeric review id>: (old code[^<]*[^< ]) *<links>".*$"#).unwrap()
});

/// An env var that is set and not empty.
fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

/// A rein program path with symlinks resolved, as `readlink -f` prints it. Empty when missing.
fn installed(rel: &str) -> String {
    let home = env::var("HOME").unwrap_or_default();
    let path = PathBuf::from(home)
        .join(".config/rein/programs/npm/node_modules")
        .join(rel);
    fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The pr-handling scripts directory. PR_HANDLING_SCRIPTS overrides it.
fn scripts_dir() -> String {
    var("PR_HANDLING_SCRIPTS").unwrap_or_else(|| installed("pr-handling/scripts"))
}

/// Run a bash script. Its stderr passes through. A nonzero exit is an error.
fn run_bash(script: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new("bash")
        .arg(script)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot run bash {script}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{script} exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn json_field(out: &str, field: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(out).map_err(|e| format!("bad JSON: {e}"))?;
    Ok(text::raw(v.get(field)))
}

/// review-need: "true" or "false" for the PR, or for the change since a reviewed sha.
pub fn review_need(pr: &str, sha: Option<&str>) -> Result<String, String> {
    let script = var("PR_STATE_REVIEW_NEED")
        .unwrap_or_else(|| format!("{}/scripts/review-need.sh", installed("review-need")));
    let args: Vec<&str> = std::iter::once(pr).chain(sha).collect();
    json_field(&run_bash(&script, &args)?, "need")
}

/// docs-only: true when the first output line is "true".
pub fn docs_only(pr: &str) -> Result<bool, String> {
    let script =
        var("PR_STATE_DOCS_ONLY").unwrap_or_else(|| format!("{}/docs-only.sh", scripts_dir()));
    Ok(run_bash(&script, &[pr])?.lines().next() == Some("true"))
}

/// release-facts: the release tree path, such as short, migrations, blocked or full.
pub fn release_path(pr: &str) -> Result<String, String> {
    let script =
        var("PR_STATE_RELEASE").unwrap_or_else(|| format!("{}/release-facts.sh", scripts_dir()));
    json_field(&run_bash(&script, &[pr])?, "path")
}

/// minor-fix: true when the commit after the reviewed sha is a small fix.
pub fn minor_fix(pr: &str, sha: &str) -> Result<bool, String> {
    let script =
        var("PR_STATE_MINOR_FIX").unwrap_or_else(|| format!("{}/minor-fix.sh", scripts_dir()));
    Ok(run_bash(&script, &[pr, sha])?.trim_end_matches('\n') == "true")
}

/// has-ci.sh replaced by an env var script: true when its output is "true".
pub fn has_ci_script(script: &str, pr: &str) -> Result<bool, String> {
    Ok(run_bash(script, &[pr])?.trim_end_matches('\n') == "true")
}

/// The pr-comments root. PR_COMMENTS_ROOT overrides it.
pub fn comments_root() -> String {
    var("PR_COMMENTS_ROOT").unwrap_or_else(|| installed("pr-comments"))
}

/// The old-code answer text from pr-comments. Empty when the file or the line is missing.
pub fn old_code_answer(root: &str) -> String {
    let path = format!("{root}/judge/route/old_code.rein");
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    text.lines()
        .find_map(|line| OLD_CODE.captures(line).map(|c| c[1].to_string()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_code_answer_reads_the_quoted_line() {
        let dir = env::temp_dir().join(format!("pr-next-old-{}", std::process::id()));
        fs::create_dir_all(dir.join("judge/route")).unwrap();
        fs::write(
            dir.join("judge/route/old_code.rein"),
            "answer=`\"🤖 Review <numeric review id>: old code, moved to <links>\"`);\n",
        )
        .unwrap();
        let got = old_code_answer(dir.to_str().unwrap());
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, "old code, moved to");
    }

    #[test]
    fn missing_old_code_file_gives_empty_answer() {
        assert_eq!(old_code_answer("/nonexistent/pr-comments-root"), "");
    }
}
