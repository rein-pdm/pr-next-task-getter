# pr-next-task-getter

Prints the next task and the review state of one GitHub pull request.
It is a Rust port of the `pr-state.sh` helper used by rein `pr-handling`.

## Usage

```sh
pr-next-task-getter https://github.com/owner/repo/pull/123
pr-next-task-getter owner/repo#123
```

Output is one JSON line on stdout:

```json
{"task":"merge","review":"approved"}
```

Tasks: `address comments`, `billing`, `fix ci`, `wait`, `merge`, `review`.
Reviews: `no review`, `changes requested`, `approved`, `agent approved`,
`docs only`, `release proven`.

## Exit codes

- `0`: the JSON line was printed.
- `1`: a GitHub read failed. Nothing is printed on stdout.
- `2`: the argument is not a pull request reference. Nothing is printed on stdout.

## Requirements

- `gh`, authenticated with access to the repository.
- `jq` is not needed. JSON is parsed in Rust.
- `bash`, for the helper scripts `review-need`, `docs-only`, `minor-fix` and `release-facts`.

## Environment

| Variable | Effect |
|---|---|
| `PR_HANDLING_SCRIPTS` | Directory that holds `docs-only.sh`, `minor-fix.sh` and `release-facts.sh`. |
| `PR_COMMENTS_ROOT` | Root of the `pr-comments` program. |
| `PR_STATE_REVIEW_NEED`, `PR_STATE_DOCS_ONLY`, `PR_STATE_MINOR_FIX`, `PR_STATE_RELEASE` | Replacement scripts, for tests. |
| `PR_STATE_HAS_CI` | Replacement has-ci script path, for tests. |
| `PR_STATE_BILLING` | Fixed billing value `yes` or `no`, for tests. |
| `HAS_CI_GRACE_SECONDS` | Grace window for a fresh push. Default `600`. |
| `RUN_CODE` | Run code shown in an error message. |

## Build and test

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo install --path .
```

## License

PolyForm Shield 1.0.0. See `LICENSE`.
