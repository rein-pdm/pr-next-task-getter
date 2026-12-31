//! Parse the pull request argument: a GitHub pull request URL or `owner/repo#N`.

use regex::Regex;
use std::sync::LazyLock;

/// One pull request, as read from the argument.
pub struct Pr {
    pub owner: String,
    pub repo: String,
    pub number: String,
}

impl Pr {
    /// The REST prefix of the repository, such as `repos/owner/repo`.
    pub fn api(&self) -> String {
        format!("repos/{}/{}", self.owner, self.repo)
    }

    /// The repository as `owner/repo`.
    pub fn full(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^https://github\.com/([^/]+)/([^/]+)/pull/([0-9]+)/?$").unwrap());
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)#([0-9]+)$").unwrap());

/// Return the pull request, or `None` for any other input (a usage error).
pub fn parse(arg: &str) -> Option<Pr> {
    let caps = URL.captures(arg).or_else(|| SHORT.captures(arg))?;
    Some(Pr {
        owner: caps[1].to_string(),
        repo: caps[2].to_string(),
        number: caps[3].to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_with_and_without_slash() {
        let pr = parse("https://github.com/owner/repo/pull/992").unwrap();
        assert_eq!(
            (pr.owner.as_str(), pr.repo.as_str(), pr.number.as_str()),
            ("owner", "repo", "992")
        );
        assert!(parse("https://github.com/o/r/pull/7/").is_some());
    }

    #[test]
    fn parses_short_form() {
        assert_eq!(parse("owner/repo#3").unwrap().number, "3");
    }

    #[test]
    fn rejects_other_input() {
        assert!(parse("").is_none());
        assert!(parse("https://github.com/o/r/issues/1").is_none());
        assert!(parse("https://example.com/o/r/pull/1").is_none());
        assert!(parse("https://github.com/o/r/pull/x").is_none());
    }
}
