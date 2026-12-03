<!--
Title: a Conventional Commit, e.g. "feat(term): support DECSCUSR".
PRs are merged with rebase: every commit lands on main as it is, so each one
should follow Conventional Commits and stand on its own. See CONTRIBUTING.md.
-->

## What and why

<!-- What changes, and why. Link the issue (Closes #123) or the milestone file. -->

## How it was tested

<!-- Commands run, Windows version, shells (pwsh, PowerShell 5.1, WSL), manual checks. -->

## Checklist

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` and `cargo deny check` pass locally
- [ ] Commits follow Conventional Commits (scope = crate name), one logical change each
- [ ] If the change can affect memory: `cargo xtask mem-bench` numbers before and after are below
- [ ] If the change is visible: `cargo xtask screenshot` captures in both themes are below
- [ ] Terminal behavior changes come with a byte-level test in `brizna-term`
- [ ] No new dependency, or it was agreed in an issue first
- [ ] Docs or the milestone file are updated where needed

## Measurements and captures

<!-- mem-bench output and screenshots, if relevant. Delete otherwise. -->
