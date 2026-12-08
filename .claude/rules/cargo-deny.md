# cargo-deny

`cargo deny check` cannot run locally in Claude Code sessions: the command
guard refuses `cargo deny` (even `--version`), so a change to `deny.toml`
or to the dependency tree (`Cargo.toml`, `Cargo.lock`) is checked only by
the `deny` job in `.github/workflows/ci.yaml` (#336, PR #364).

- Do not install cargo-deny or route around the guard to run it.
- A PR touching `deny.toml`, `Cargo.toml` dependencies or `Cargo.lock`
  merges only after `gh pr checks` shows `deny` passed; pending is not a pass.
- To learn what a new crate's license needs, read its `license` field
  under `~/.cargo/registry/src/*/` and let the CI `licenses` result
  confirm the allow list.
