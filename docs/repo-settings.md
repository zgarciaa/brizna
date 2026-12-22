# Repository settings

The GitHub settings of `zgarciaa/brizna`, written down so they can be checked
and reapplied. Decided by the owner on 2026-12-03, when the repo was prepared
to go public (the same settings as `zgarciaa/kerux`). Commands use `gh`;
`R=zgarciaa/brizna`.

## Branches and merges

- `main` is the only long-lived branch; no `development` branch. Releases
  are tags on `main`.
- Two rulesets on the default branch, kept in
  [`.github/rulesets/`](../.github/rulesets/):
  - **`main-protect`**: no deletion, no force push, linear history. No
    bypass, not even for the owner.
  - **`main-pull-requests`**: changes go through a pull request whose
    required checks pass: `check` (Windows: fmt, clippy, tests) and `deny`
    from `CI`. No approving review is required (one maintainer cannot
    approve their own PRs); review threads must be resolved; the only merge
    method is rebase. The repository admin role (the owner) can bypass it,
    to push straight to `main` when a PR adds nothing (a `docs:` results
    commit, a fix to a broken `main`).
- Merge methods: rebase only (no merge commits, no squash), so every
  Conventional Commit of a branch lands on `main` as it is. Head branches
  are deleted after merge.

Rulesets and private vulnerability reporting need the repo public on the
Free plan; apply them right after the visibility change.

## CI

`CI` runs on pushes to `main`, on pull requests and weekly (`deny` only, for
new advisories). `check` runs on `windows-latest` (brizna is Windows-only;
the runner has the Windows SDK for `fxc.exe`, and render tests draw on
WARP). Tests marked `#[ignore]` (live shells, measurements, screenshots)
and the `mem-bench`, `screenshot`, `chrome-check` and `window-check` xtasks
do not run in CI: they need a desktop session and are run locally.

## Releases

`Release` ([release.yml](../.github/workflows/release.yml)) runs on a pushed
`v*` tag and leaves a **draft** release that the owner publishes; the steps
are in [CONTRIBUTING.md](../CONTRIBUTING.md#releases). It has three
jobs: `build`; `installer`, which installs, updates and uninstalls the built
installer on a machine of its own (`cargo xtask installer-check
--published`); and `draft`, which needs it and checks that the file is the
one tested, by SHA-256. The first two only read; `contents: write` is on
`draft`, which runs no code of the repo. None of them is a check that `main`
requires. The repo's default workflow permission stays `read`. No secret is
needed: the exe is not signed.

## Apply

```sh
R=zgarciaa/brizna

# Repo (any visibility)
gh repo edit $R \
  --description "Light, fast Windows terminal in Rust with a hard RAM budget: own grid, D3D11 renderer, ConPTY." \
  --enable-issues --enable-wiki=false --enable-projects=false --enable-discussions=false \
  --enable-merge-commit=false --enable-squash-merge=false --enable-rebase-merge \
  --delete-branch-on-merge \
  --add-topic terminal,terminal-emulator,windows,rust,direct3d,conpty
gh api -X PUT repos/$R/actions/permissions/workflow \
  -f default_workflow_permissions=read -F can_approve_pull_request_reviews=false

# After the repo is public
gh api -X POST repos/$R/rulesets --input .github/rulesets/main-protect.json
gh api -X POST repos/$R/rulesets --input .github/rulesets/main-pull-requests.json
gh api -X PUT repos/$R/private-vulnerability-reporting
gh api -X PUT repos/$R/vulnerability-alerts
```

Dependabot alerts are on; Dependabot security *updates* (automatic PRs for
Cargo dependencies) stay off, because dependency changes are discussed first
(CONTRIBUTING.md). `.github/dependabot.yml` updates GitHub Actions only.
Workflows from first-time contributors' forks need approval to run (GitHub's
default for public repos).

## Check

```sh
gh api repos/$R/rulesets --jq '.[].name'
gh repo view $R --json description,repositoryTopics
gh api repos/$R --jq '{visibility, allow_merge_commit, allow_squash_merge, allow_rebase_merge, delete_branch_on_merge}'
```

## History

The repo was created private in November 2026. Before it went public its
history was rewritten so that commits carry the GitHub noreply address
instead of a personal one, and the repo was recreated so that no copy of
the old commits stayed on GitHub. Pull requests #1–#5 (Phase 3 milestones 4
to 10, all merged) belonged to the first repo and are gone; their commits
are in `main` and their results in the milestone files.

It was recreated a second time the same day, shortly after going public,
to take notes about the owner's local setup out of the history; only its
first CI run went with it.
