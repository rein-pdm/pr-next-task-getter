//! Pure rules: review verdicts, task priority and check classes. No I/O.

use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// Apps whose checks and statuses do not count as CI.
pub const NON_CI_APPS: [&str; 6] = [
    "fideslayer",
    "github-advanced-security",
    "dependabot",
    "renovate",
    "vercel",
    "netlify",
];

const SEPARATE_MARK: &str = "🤖 Agent review (separate reviewer session)";

static CRIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^Verdict:\s*critical problems|^Critical problems:\s*found").unwrap()
});
static CLEAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Verdict: no critical problems\s*$").unwrap());

/// One pull request review, with the fields the rules read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Review {
    pub id: Option<i64>,
    pub login: String,
    pub assoc: String,
    pub state: String,
    pub body: String,
    pub commit_id: String,
    pub submitted_at: String,
}

impl Review {
    pub fn from_json(v: &Value) -> Self {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Review {
            id: v.get("id").and_then(Value::as_i64),
            login: v
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            assoc: text("author_association"),
            state: text("state"),
            body: text("body"),
            commit_id: text("commit_id"),
            submitted_at: text("submitted_at"),
        }
    }

    /// Trimmed lines of the body.
    fn lines(&self) -> impl Iterator<Item = &str> {
        self.body.split('\n').map(str::trim)
    }

    fn first_line(&self) -> &str {
        self.lines().find(|l| !l.is_empty()).unwrap_or("")
    }

    fn separate(&self) -> bool {
        self.first_line() == SEPARATE_MARK
    }

    fn crit_verdict(&self) -> bool {
        self.lines().any(|l| CRIT.is_match(l))
    }

    fn clean(&self) -> bool {
        self.lines().any(|l| CLEAN.is_match(l)) && self.separate()
    }

    fn assoc_ok(&self) -> bool {
        matches!(self.assoc.as_str(), "OWNER" | "MEMBER" | "COLLABORATOR")
    }

    fn mine(&self, me: &str) -> bool {
        self.login.to_lowercase() == me
    }

    fn in_moved(&self, moved: &[i64]) -> bool {
        self.id.is_some_and(|i| moved.contains(&i))
    }

    /// A critical verdict that pr-comments has not moved to its own pull request.
    fn crit(&self, moved: &[i64]) -> bool {
        self.crit_verdict() && !self.in_moved(moved)
    }

    fn moved_crit(&self, me: &str, moved: &[i64]) -> bool {
        self.mine(me) && self.separate() && self.crit_verdict() && self.in_moved(moved)
    }
}

/// The pull request facts that the review rules compare against.
pub struct Ctx<'a> {
    pub head: &'a str,
    pub author: &'a str,
    pub me: &'a str,
    /// Review ids that pr-comments moved to their own pull request.
    pub moved: &'a [i64],
}

/// The latest review by submission time. On a tie the last one wins, as jq max_by does.
fn latest<'a>(items: &[&'a Review]) -> Option<&'a Review> {
    let mut best: Option<&Review> = None;
    for &r in items {
        if best.is_none_or(|b| r.submitted_at >= b.submitted_at) {
            best = Some(r);
        }
    }
    best
}

/// The review state at the head: changes requested, approved, agent approved,
/// no review, from the trusted verdicts at the head commit.
pub fn head_verdict(reviews: &[Review], ctx: &Ctx) -> &'static str {
    let moved = ctx.moved;
    let c: Vec<&Review> = reviews
        .iter()
        .filter(|r| r.state != "DISMISSED" && r.commit_id == ctx.head)
        .collect();
    let hc: Vec<&Review> = c
        .iter()
        .copied()
        .filter(|r| r.state == "CHANGES_REQUESTED" && r.assoc_ok())
        .collect();
    let ha: Vec<&Review> = c
        .iter()
        .copied()
        .filter(|r| r.state == "APPROVED" && r.assoc_ok() && r.login != ctx.author)
        .collect();
    let ag: Vec<&Review> = c
        .iter()
        .copied()
        .filter(|r| {
            r.state == "COMMENTED"
                && r.mine(ctx.me)
                && (r.crit(moved) || r.clean() || r.moved_crit(ctx.me, moved))
        })
        .collect();
    let ac_list: Vec<&Review> = ag.iter().copied().filter(|r| r.crit(moved)).collect();

    let ch = latest(&hc).map_or("", |r| r.submitted_at.as_str());
    let ap = latest(&ha).map_or("", |r| r.submitted_at.as_str());
    let ac = latest(&ac_list).map_or("", |r| r.submitted_at.as_str());

    if !ch.is_empty() && (ap.is_empty() || ap < ch) {
        "changes requested"
    } else if !ap.is_empty() {
        if !ac.is_empty() && ac > ap {
            "changes requested"
        } else {
            "approved"
        }
    } else {
        match latest(&ag) {
            None => "no review",
            Some(last) if last.crit(moved) => "changes requested",
            Some(_) => "agent approved",
        }
    }
}

/// False after a retarget with no review of the head posted after it.
pub fn fresh_review(reviews: &[Review], head: &str, retargeted: &str) -> bool {
    retargeted.is_empty()
        || reviews
            .iter()
            .any(|r| r.commit_id == head && r.submitted_at.as_str() > retargeted)
}

/// An approval before a retarget, from someone other than the author.
pub fn pre_retarget_approval(reviews: &[Review], author: &str, retargeted: &str) -> bool {
    let author = author.to_lowercase();
    reviews.iter().any(|r| {
        r.state == "APPROVED"
            && r.assoc_ok()
            && r.login.to_lowercase() != author
            && r.submitted_at.as_str() < retargeted
    })
}

/// The latest counted review at an earlier commit: (commit, label).
pub fn prev_review(reviews: &[Review], ctx: &Ctx) -> Option<(String, &'static str)> {
    let moved = ctx.moved;
    let all: Vec<&Review> = reviews.iter().filter(|r| r.state != "DISMISSED").collect();
    let cr: Vec<&Review> = all
        .iter()
        .copied()
        .filter(|r| r.state == "CHANGES_REQUESTED" && r.assoc_ok())
        .collect();
    let ap: Vec<&Review> = all
        .iter()
        .copied()
        .filter(|r| r.state == "APPROVED" && r.assoc_ok() && r.login != ctx.author)
        .collect();
    let cr = latest(&cr);
    let ap = latest(&ap);

    let mut ok: Vec<(&Review, &'static str)> = Vec::new();
    for &r in &all {
        if r.commit_id != ctx.head && r.state == "APPROVED" && r.assoc_ok() && r.login != ctx.author
        {
            ok.push((r, "approved"));
        }
    }
    for &r in &all {
        if r.commit_id != ctx.head
            && r.state == "COMMENTED"
            && r.mine(ctx.me)
            && (r.clean() || r.moved_crit(ctx.me, moved))
        {
            ok.push((r, "agent approved"));
        }
    }
    let (first, rest) = ok.split_first()?;
    if cr.is_some_and(|cr| ap.is_none_or(|a| a.submitted_at < cr.submitted_at)) {
        return None;
    }
    let mut p = first;
    for item in rest {
        if item.0.submitted_at >= p.0.submitted_at {
            p = item;
        }
    }
    let later_crit = all.iter().any(|r| {
        r.submitted_at > p.0.submitted_at
            && r.state == "COMMENTED"
            && r.mine(ctx.me)
            && r.crit(moved)
    });
    if later_crit {
        return None;
    }
    let approved = ok
        .iter()
        .any(|(r, label)| r.commit_id == p.0.commit_id && *label == "approved");
    let label = if approved {
        "approved"
    } else {
        "agent approved"
    };
    Some((p.0.commit_id.clone(), label))
}

/// A policy file or a huge pull request: no rule exempts it from review.
pub fn policy_needed(file_count: u64, names: &[String]) -> bool {
    file_count > 3000
        || names
            .iter()
            .any(|n| n.to_lowercase().starts_with("docs/security/"))
}

/// Every changed file is Markdown or under docs/, and there is at least one.
pub fn only_docs(names: &[String]) -> bool {
    !names.is_empty()
        && names
            .iter()
            .all(|n| n.starts_with("docs/") || n.ends_with(".md"))
}

/// The release tree that staging proved needs no review.
pub fn release_proven(path: &str) -> bool {
    matches!(path, "short" | "migrations" | "blocked")
}

/// The `validation` check of the `fideslayer` app is not CI. Kept as specified.
pub fn is_validation_check(slug: &str, name: &str) -> bool {
    slug == "fideslayer" && name == "validation"
}

/// A check conclusion or status state that counts as a failure.
pub fn is_failed_conclusion(s: &str) -> bool {
    matches!(
        s,
        "failure" | "timed_out" | "cancelled" | "action_required" | "error"
    )
}

/// A workflow run conclusion that counts as a failure.
pub fn is_failed_run(s: &str) -> bool {
    matches!(s, "failure" | "startup_failure")
}

pub fn is_non_ci_app(slug: &str) -> bool {
    NON_CI_APPS.contains(&slug)
}

/// What the task priority reads.
pub struct Signals<'a> {
    pub review: &'a str,
    pub open_threads: u64,
    pub billed_failure: bool,
    pub real_failed: bool,
    pub failed_ci: bool,
    pub has_ci: bool,
}

/// The next task. The first matching rule wins.
pub fn next_task(s: &Signals) -> &'static str {
    if s.review == "changes requested" || s.open_threads != 0 {
        "address comments"
    } else if s.billed_failure && !s.real_failed {
        "billing"
    } else if s.failed_ci {
        "fix ci"
    } else if s.has_ci {
        "wait"
    } else if matches!(
        s.review,
        "approved" | "agent approved" | "docs only" | "release proven"
    ) {
        "merge"
    } else {
        "review"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(review: &str) -> Signals<'_> {
        Signals {
            review,
            open_threads: 0,
            billed_failure: false,
            real_failed: false,
            failed_ci: false,
            has_ci: false,
        }
    }

    fn rev(state: &str, login: &str, assoc: &str, commit: &str, at: &str, body: &str) -> Review {
        Review {
            id: None,
            login: login.into(),
            assoc: assoc.into(),
            state: state.into(),
            body: body.into(),
            commit_id: commit.into(),
            submitted_at: at.into(),
        }
    }

    const CTX_MOVED: &[i64] = &[];

    fn ctx() -> Ctx<'static> {
        Ctx {
            head: "h2",
            author: "bob",
            me: "agent",
            moved: CTX_MOVED,
        }
    }

    #[test]
    fn task_address_comments_on_changes_requested() {
        assert_eq!(next_task(&sig("changes requested")), "address comments");
    }

    #[test]
    fn task_address_comments_on_open_thread() {
        let s = Signals {
            open_threads: 2,
            billed_failure: true,
            ..sig("approved")
        };
        assert_eq!(next_task(&s), "address comments");
    }

    #[test]
    fn task_billing_when_billed_and_no_real_failure() {
        let s = Signals {
            billed_failure: true,
            ..sig("no review")
        };
        assert_eq!(next_task(&s), "billing");
    }

    #[test]
    fn task_fix_ci_when_billed_but_real_failure() {
        let s = Signals {
            billed_failure: true,
            real_failed: true,
            failed_ci: true,
            ..sig("no review")
        };
        assert_eq!(next_task(&s), "fix ci");
    }

    #[test]
    fn task_fix_ci_on_failed_ci() {
        let s = Signals {
            failed_ci: true,
            has_ci: true,
            ..sig("no review")
        };
        assert_eq!(next_task(&s), "fix ci");
    }

    #[test]
    fn task_wait_when_pr_has_ci() {
        let s = Signals {
            has_ci: true,
            ..sig("approved")
        };
        assert_eq!(next_task(&s), "wait");
    }

    #[test]
    fn task_merge_for_each_passing_review() {
        for review in ["approved", "agent approved", "docs only", "release proven"] {
            assert_eq!(next_task(&sig(review)), "merge", "{review}");
        }
    }

    #[test]
    fn task_review_otherwise() {
        assert_eq!(next_task(&sig("no review")), "review");
    }

    #[test]
    fn head_verdict_no_review_without_reviews() {
        assert_eq!(head_verdict(&[], &ctx()), "no review");
    }

    #[test]
    fn head_verdict_member_approval_counts() {
        let rs = [rev(
            "APPROVED",
            "carol",
            "MEMBER",
            "h2",
            "2026-01-02T00:00:00Z",
            "",
        )];
        assert_eq!(head_verdict(&rs, &ctx()), "approved");
    }

    #[test]
    fn head_verdict_change_request_holds_until_later_approval() {
        let rs = [
            rev(
                "APPROVED",
                "carol",
                "MEMBER",
                "h2",
                "2026-01-01T00:00:00Z",
                "",
            ),
            rev(
                "CHANGES_REQUESTED",
                "carol",
                "MEMBER",
                "h2",
                "2026-01-02T00:00:00Z",
                "",
            ),
        ];
        assert_eq!(head_verdict(&rs, &ctx()), "changes requested");
    }

    #[test]
    fn head_verdict_agent_clean_verdict() {
        let body = "🤖 Agent review (separate reviewer session)\nVerdict: no critical problems";
        let rs = [rev(
            "COMMENTED",
            "agent",
            "NONE",
            "h2",
            "2026-01-02T00:00:00Z",
            body,
        )];
        assert_eq!(head_verdict(&rs, &ctx()), "agent approved");
    }

    #[test]
    fn head_verdict_agent_critical_verdict_blocks() {
        let body = "🤖 Agent review (separate reviewer session)\nverdict: Critical problems found";
        let rs = [rev(
            "COMMENTED",
            "agent",
            "NONE",
            "h2",
            "2026-01-02T00:00:00Z",
            body,
        )];
        assert_eq!(head_verdict(&rs, &ctx()), "changes requested");
    }

    #[test]
    fn prev_review_returns_latest_approval_at_earlier_commit() {
        let rs = [rev(
            "APPROVED",
            "carol",
            "OWNER",
            "h1",
            "2026-01-02T00:00:00Z",
            "",
        )];
        assert_eq!(
            prev_review(&rs, &ctx()),
            Some(("h1".to_string(), "approved"))
        );
    }

    #[test]
    fn prev_review_none_after_later_change_request() {
        let rs = [
            rev(
                "APPROVED",
                "carol",
                "OWNER",
                "h1",
                "2026-01-01T00:00:00Z",
                "",
            ),
            rev(
                "CHANGES_REQUESTED",
                "carol",
                "OWNER",
                "h1",
                "2026-01-02T00:00:00Z",
                "",
            ),
        ];
        assert_eq!(prev_review(&rs, &ctx()), None);
    }

    #[test]
    fn fresh_review_needs_review_after_retarget() {
        let rs = [rev(
            "APPROVED",
            "carol",
            "OWNER",
            "h2",
            "2026-01-01T00:00:00Z",
            "",
        )];
        assert!(fresh_review(&rs, "h2", ""));
        assert!(!fresh_review(&rs, "h2", "2026-01-02T00:00:00Z"));
    }

    #[test]
    fn policy_on_security_docs_or_huge_pr() {
        assert!(policy_needed(1, &["docs/security/x.md".to_string()]));
        assert!(policy_needed(3001, &[]));
        assert!(!policy_needed(3, &["src/a.rs".to_string()]));
    }

    #[test]
    fn docs_only_needs_markdown_or_docs_files() {
        assert!(only_docs(&[
            "README.md".to_string(),
            "docs/a.txt".to_string()
        ]));
        assert!(!only_docs(&["src/a.rs".to_string()]));
        assert!(!only_docs(&[]));
    }

    #[test]
    fn release_proven_for_three_kinds_only() {
        assert!(release_proven("short"));
        assert!(release_proven("blocked"));
        assert!(!release_proven("full"));
        assert!(!release_proven("null"));
    }

    #[test]
    fn validation_check_is_excluded_by_app_and_name() {
        assert!(is_validation_check("fideslayer", "validation"));
        assert!(!is_validation_check("github-actions", "validation"));
        assert!(!is_validation_check("fideslayer", "build"));
    }
}
