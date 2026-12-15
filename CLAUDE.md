# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

fini is a Rust CLI tool for file normalization, designed as a finishing step for AI coding agents. It standardizes formatting (line endings, trailing whitespace, EOF newlines, zero-width characters, etc.) and detects human errors (TODOs, FIXMEs, debug code, secrets).

Build, test and lint commands are in README `## Development`. CI's `clippy` job in `.github/workflows/ci.yaml` is the authoritative lint invocation, stricter than plain `cargo clippy`.

## Architecture

**Data flow**: CLI parsing (clap) → config loading (TOML only; `.editorconfig` is read just to print warnings, it never changes settings) → config merging (CLI > TOML > defaults) → file walking (ignore crate, respects .gitignore) → parallel normalize (rayon) → sequential output/write → exit code.

Key design decisions:
- File reads and normalization run in **parallel** (rayon), but output and file writes are **sequential** for thread-safety and deterministic ordering.
- Config priority: CLI flags override TOML config, which overrides hardcoded defaults. See `config/merge.rs`.
- Binary detection uses null-byte check in first 8192 bytes (`read_gate.rs:is_binary`). Classification (empty/UTF-16 BOM/binary) reads only that prefix before the rest of the file is read.
- File writes are **atomic** (temp file + fsync + rename in the same directory, permissions preserved) and re-verify mtime/length just before writing; symlinks are skipped entirely. See `atomic_write.rs:write_atomic`.
- Secret detections are hint-only everywhere: check output prints hints, and all diff paths mask secret-matching lines (`normalize::mask_secret_lines`). Suppressed secret detections (`fini:ignore`) always leave an stderr audit trail.

### Normalization pipeline order

Fixes are applied in this sequence within `normalize_content()`:
1. Line ending normalization (CRLF/CR → LF)
2. Zero-width character removal (preserves BOM at position 0)
3. Code block remnant removal
4. Leading blank line removal
5. Consecutive blank line limiting
6. Fullwidth space conversion (U+3000 → space)
7. Trailing whitespace removal
8. EOF newline normalization

Code block remnant removal runs before the blank-line fixes so blank lines exposed by removing a fence (e.g. a fence at the top of the file, or blank lines split apart by a fence) are cleaned up in the same pass — otherwise `fini` fix output could fail an immediate `fini --check` (non-idempotent output). For the same reason, with `remove_zero_width = false` steps 3 to 5 run once more when they bring a kept U+FEFF to position 0, where it becomes a BOM.

Then detections run: TODOs, FIXMEs, debug code, secrets, line length.

Finally, if any problems exist, `fini:ignore` / `fini:ignore-next-line` directives are parsed from the normalized content and matching detection problems are filtered out (post-filter in `normalize/ignore.rs`). The filter applies to detection kinds only: `ProblemKind::ignore_id()` is `None` for fix kinds, so they are never suppressed.

## Decided policy

Settled product decisions. A review finding that matches a line here is previously decided: settle it as a `note`, not a `needs-decision` issue, unless it shows data loss. Background: `audit/convergence-decisions.md`.

- The primary integration is each repository's pre-commit hook, not a per-edit agent hook: over 30 days of Claude Code transcripts, 1.4% of Write calls and almost no Edit calls needed a fix (`audit/convergence-decisions.md`). No global git hook is offered.
- Deterministic fixes (trailing whitespace, EOF newline, line endings) are fini's core job and stay, however rarely agents produce them: a program can guarantee them, an agent cannot.
- Secret detection and diff masking are best-effort hints, not a security boundary. fini does not promise to catch every secret shape or to mask every output path; a leak of a detected secret is an ordinary bug, not a boundary violation. Use a dedicated scanner (e.g. gitleaks) for gating.
- Invisible characters: remove U+200B, U+2060 and mid-file U+FEFF; keep ZWJ, ZWNJ, LRM and RLM, also between ASCII characters (#265, #278); report bidi controls U+202A to U+202E and U+2066 to U+2069 without rewriting (#279). Marker and debug detection also match the line stripped with the same set secret masking uses, `strip_mask_ignorable` (#277, #285).
- Debug detection judges the left boundary by character: a pattern directly after a Unicode alphanumeric or `_` is not reported, so `値print(x)` (CJK before the pattern) is not a finding (#330).
- Exclude patterns: every argument inside the cwd, file or directory, is matched by its real path made relative to the cwd; a symlinked directory that resolves outside the cwd is also matched as typed; a file argument outside the cwd is matched by file name only. Names are compared both as given (typed, or in git's index) and as spelled on disk; either match excludes. A matching directory argument is skipped, and skipped arguments are counted in the summary and listed under `--verbose` (#273, #274, #275, #282, #287).
- `unsafe_code` is `deny` in `[lints.rust]`, not `forbid`, because `src/sigpipe.rs` needs one `unsafe` block: `libc::signal` resets SIGPIPE to the default so piping into `head` exits quietly instead of surfacing a broken-pipe `io::Error` (#98). That `#[expect(unsafe_code)]` is the only one.
- Print macros (`println!`, `eprintln!`, `print!`, `eprint!`) are not used in non-test code: they panic (exit 101) when the stream cannot be written (#335). `output::eprint_line` writes to `io::stderr()` and drops the error (best-effort warning, exit code unchanged); `output::print_line` returns `io::Result<()>` and `--init` maps a failure to exit 2 (#371). Output written through `io::stdout()` / `io::stderr()` handles (report writers, best-effort error lines, #322) is covered by the same rule.
- Audits run only before a release and file only medium or higher; lower findings stay in the audit report.
- Error types (`ConfigError`, `LoadConfigurationError`) hand-write `Display`, `Error::source` and `From` instead of deriving them with thiserror, to avoid a dependency for a handful of impls; new error types follow the same shape (one type per seam, a `Display` per variant, `source()` returning the wrapped cause) and Cargo.toml stays free of thiserror (#344).

## Quality bar

The `review-gate` skill settles review findings by this table instead of its provenance rows. Inside the bar may become an issue by the usual tiers; outside is a `note` (`## Not filed`) whatever its kind.

| Finding | Bar |
|---|---|
| A fix loses or corrupts file content, or writes when a flag promises no write | inside |
| A crash, a wrong exit code, or output that contradicts README | inside |
| A detected secret printed raw by an output path (ordinary bug, not a boundary violation) | inside |
| A change that makes `--check` fail on common non-secret content (config names, placeholders, i18n labels) that no Decided policy line asks fini to report | inside |
| The change contradicts a Decided policy line | inside |
| Re-asks a question a Decided policy line answers | outside |
| A secret shape the patterns do not catch | outside |
| Wording, comments, test hardening, refactors, naming | outside |

When a finding matches both an inside and an outside row, the inside row wins only for data loss (the first row); otherwise a re-ask of a Decided policy line is outside.

A PR that closes issues for a goal ends its body with `Closed: N / Filed: M`: N issues it closes, M `needs-decision` and bug issues filed from its review. The goal converges when N > M for three goals in a row.

## Testing conventions

- Unit tests live inline in each module (especially extensive in `normalize/pipeline.rs`), except `normalize/fix.rs`, whose transformations are covered only indirectly via `normalize_content()` tests in `pipeline.rs`, and `walker/exclude.rs`, covered via the `walk_paths()` tests in `walker/walk.rs`
- Integration tests in `tests/integration.rs` test the CLI binary end-to-end using `tempfile` for isolated directories
- `tests/integration.rs` is a flat list of `test_*` functions, one behavior each, with no module grouping
