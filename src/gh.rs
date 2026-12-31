//! GitHub reads through the gh CLI, retried as the shell's gh_retry does.

use regex::Regex;
use serde_json::Value;
use std::{env, process::Command, thread, time::Duration};

/// Errors that gh_retry retries once: TLS or handshake timeouts, HTTP 401, 404,
/// 429 and 5xx, and rate limits (HTTP 403 with "rate limit").
const RETRY: &str = r"(?i)tls.*timeout|handshake timeout|HTTP (401|404|429|5[0-9][0-9])|API rate limit exceeded|secondary rate limit|HTTP 403.*rate limit|rate limit.*HTTP 403";
/// The same list without 404, for a call where 404 is an answer.
const RETRY_NO_404: &str = r"(?i)tls.*timeout|handshake timeout|HTTP (401|429|5[0-9][0-9])|API rate limit exceeded|secondary rate limit|HTTP 403.*rate limit|rate limit.*HTTP 403";
/// A rate limit waits longer before its retry.
const RATE: &str = r"(?i)HTTP 429|rate limit";

fn once(args: &[&str]) -> Result<(bool, String, String), String> {
    let out = Command::new("gh")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run gh: {e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn sleep_secs(var: &str, default: u64) -> u64 {
    env::var(var)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Run `gh <args>` and return its stdout. One retry follows a transient error.
pub fn read(args: &[&str]) -> Result<String, String> {
    retry(args, RETRY)
}

/// Like `read`, but an HTTP 404 is an error at once, not a retry.
pub fn read_no_404(args: &[&str]) -> Result<String, String> {
    retry(args, RETRY_NO_404)
}

fn retry(args: &[&str], codes: &str) -> Result<String, String> {
    let (ok, out, err) = once(args)?;
    if ok {
        eprint!("{err}");
        return Ok(out);
    }
    if !Regex::new(codes).unwrap().is_match(&err) {
        return Err(format!("gh failed: {}", err.trim()));
    }
    eprint!("{err}");
    let wait = if Regex::new(RATE).unwrap().is_match(&err) {
        sleep_secs("GH_RETRY_RATE_SLEEP", 60)
    } else {
        sleep_secs("GH_RETRY_SLEEP", 15)
    };
    thread::sleep(Duration::from_secs(wait));
    let (ok, out, err) = once(args)?;
    eprint!("{err}");
    if ok {
        Ok(out)
    } else {
        Err(format!("gh failed: {}", err.trim()))
    }
}

/// One REST GET, parsed as JSON.
pub fn json(endpoint: &str) -> Result<Value, String> {
    let text = read(&["api", endpoint])?;
    serde_json::from_str(&text).map_err(|e| format!("bad JSON from {endpoint}: {e}"))
}

/// Every page of a paginated GET. `key` names the array inside each page when the
/// page is an object (such as `check_runs`); `None` means each page is an array.
pub fn pages(endpoint: &str, key: Option<&str>) -> Result<Vec<Value>, String> {
    let text = read(&["api", "--paginate", endpoint])?;
    let mut items = Vec::new();
    for page in serde_json::Deserializer::from_str(&text).into_iter::<Value>() {
        let page = page.map_err(|e| format!("bad JSON from {endpoint}: {e}"))?;
        let list = match key {
            Some(k) => page.get(k).cloned().unwrap_or(Value::Null),
            None => page,
        };
        match list {
            Value::Array(a) => items.extend(a),
            _ => return Err(format!("unexpected page from {endpoint}")),
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_list_covers_transient_errors() {
        let re = Regex::new(RETRY).unwrap();
        assert!(re.is_match("HTTP 502: Bad Gateway"));
        assert!(re.is_match("HTTP 404: Not Found"));
        assert!(re.is_match("HTTP 403: API rate limit exceeded"));
        assert!(!re.is_match("HTTP 422: Validation Failed"));
    }

    #[test]
    fn no_404_list_skips_not_found() {
        let re = Regex::new(RETRY_NO_404).unwrap();
        assert!(!re.is_match("HTTP 404: Not Found"));
        assert!(re.is_match("HTTP 429: Too Many Requests"));
    }
}
