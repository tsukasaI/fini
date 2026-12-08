# cargo-deny

Under the dotfiles Bash sandbox, `~/.cargo/advisory-dbs` is read-only, so a
plain `cargo deny check` fails on the advisories lock. The other three
checks run locally.

- Before pushing a change to `deny.toml`, `Cargo.toml` dependencies,
  `Cargo.lock`, or the `deny` job / `cargo-deny-action` pin in
  `.github/workflows/ci.yaml`, run `cargo deny check licenses bans sources`.
  It covers transitive crates too, so it replaces reading license fields
  by hand.
- Advisories are then checked only by CI's `deny` job (and `audit`), so
  such a PR merges only after `gh pr checks` shows `deny` passed; pending
  or no checks reported is not a pass. Found while working #336 (PR #364).
