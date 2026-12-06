use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use fini::{
    check_editorconfig_conflicts, escape_line_breaks, escape_multiline_message, find_config_file,
    find_editorconfig, generate_init_file, load_config, merge_exclude_patterns,
    merge_normalize_config, normalize_content, parse_editorconfig, print_check_report_to,
    print_problems_to, read_gated, run, safe_path_display, should_use_colors,
    warn_suppressed_security_detections, CliNormalizeOptions, Colors, Config, FiniToml,
    OutputContext, OutputMode, SkipReason, DEFAULT_MAX_FILE_SIZE, FIX_KIND_IGNORE_HINT,
};

/// Rust sets SIGPIPE to SIG_IGN; restore the default so a closed pipe kills the process instead
/// of surfacing as an io::Error (issue #98). Must run before any threads exist.
#[cfg(unix)]
fn reset_sigpipe_to_default() {
    // SAFETY: signal() with SIG_DFL/SIG_IGN sets a disposition, not a
    // handler pointer, so there's no memory-safety precondition to violate.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
fn reset_sigpipe_to_default() {}

#[derive(Parser)]
#[command(name = "fini")]
#[command(version, about = "A lightweight file normalization CLI tool")]
struct Cli {
    /// Target files or directories
    #[arg(required_unless_present_any = ["init", "stdin"])]
    paths: Vec<String>,

    /// Read input from stdin (output to stdout)
    #[arg(long)]
    stdin: bool,

    /// Check only (no modifications), exit 1 if problems found
    #[arg(short, long)]
    check: bool,

    /// Show changes in diff format
    #[arg(short, long)]
    diff: bool,

    /// Output only the names of files that were changed or have problems
    #[arg(short, long)]
    quiet: bool,

    /// Show all processed files (including clean ones)
    #[arg(short = 'v', long)]
    verbose: bool,

    /// Force colored output
    #[arg(long)]
    color: bool,

    /// Disable colored output
    #[arg(long)]
    no_color: bool,

    /// Hide progress bar
    #[arg(long)]
    no_progress: bool,

    /// Limit consecutive blank lines to N (0 = remove all blank lines)
    #[arg(long, value_name = "N")]
    max_blank_lines: Option<usize>,

    /// Keep ZWSP, word joiner and non-leading BOM (default: remove)
    #[arg(long)]
    keep_zero_width: bool,

    /// Keep leading blank lines (default: remove)
    #[arg(long)]
    keep_leading_blanks: bool,

    /// Remove code block remnants (```lang markers)
    #[arg(long)]
    fix_code_blocks: bool,

    /// Skip TODO comment detection
    #[arg(long)]
    no_detect_todos: bool,

    /// Skip FIXME comment detection
    #[arg(long)]
    no_detect_fixmes: bool,

    /// Skip debug code detection
    #[arg(long)]
    no_detect_debug: bool,

    /// Include console.error/eprintln in debug code detection
    #[arg(long)]
    strict_debug: bool,

    /// Skip secret pattern detection
    #[arg(long)]
    no_detect_secrets: bool,

    /// Skip bidirectional control character detection
    #[arg(long)]
    no_detect_bidi: bool,

    /// Maximum line length (warn if exceeded)
    #[arg(long, value_name = "N")]
    max_line_length: Option<usize>,

    /// Maximum file size in bytes; larger files are skipped like binary
    /// files (default: 10 MiB)
    #[arg(long, value_name = "BYTES")]
    max_file_size: Option<u64>,

    /// Exclude files matching glob pattern (gitignore syntax, repeatable)
    #[arg(long, value_name = "PATTERN")]
    exclude: Vec<String>,

    /// Include hidden files (.env, .github/workflows/*.yml, etc.) in
    /// directory scans; .git/ is still excluded
    #[arg(long)]
    hidden: bool,

    /// Generate a template fini.toml configuration file
    #[arg(long)]
    init: bool,

    /// Specify config file path (overrides auto-discovery)
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

fn main() -> ExitCode {
    reset_sigpipe_to_default();

    let cli = Cli::parse();

    if cli.init {
        return handle_init();
    }

    let toml_config = match load_configuration(&cli.config, cli.quiet) {
        Ok(config) => config,
        Err(e) => {
            eprintln!("Error: {}", escape_multiline_message(&e));
            return ExitCode::from(2);
        }
    };

    let cli_options = build_cli_options(&cli);

    let normalize =
        merge_normalize_config(&cli_options, toml_config.as_ref().map(|c| &c.normalize));

    // A repo-local fini.toml can disable secret detection for the repo being scanned (issue #45):
    // allowed, but warned even under --quiet. Must stay above the --stdin return: stdin mode
    // loads the same config.
    if !normalize.detect_secrets && !cli.no_detect_secrets {
        eprintln!("Warning: config file disables secret detection (detect_secrets = false)");
    }
    if !normalize.detect_bidi && !cli.no_detect_bidi {
        eprintln!(
            "Warning: config file disables bidirectional control detection (detect_bidi = false)"
        );
    }
    if cli.max_file_size.is_none() && normalize.max_file_size < DEFAULT_MAX_FILE_SIZE {
        eprintln!(
            "Warning: config file lowers max_file_size to {} bytes; larger input is not checked",
            normalize.max_file_size
        );
    }

    if cli.stdin {
        return handle_stdin(&cli, &normalize);
    }

    if !cli.quiet {
        check_editorconfig_warnings();
    }

    let output_mode = if cli.quiet {
        OutputMode::Quiet
    } else if cli.diff {
        OutputMode::Diff
    } else {
        OutputMode::Normal
    };

    let exclude_patterns = merge_exclude_patterns(
        &cli.exclude,
        toml_config.as_ref().and_then(|c| c.exclude.as_deref()),
    );

    let config = Config {
        check_only: cli.check,
        output_mode,
        diff: cli.diff,
        normalize,
        exclude_patterns,
        include_hidden: cli.hidden,
    };

    let use_colors = should_use_colors(cli.color, cli.no_color);
    let show_progress = !cli.quiet && !cli.no_progress && std::io::stdout().is_terminal();

    let ctx = OutputContext::new(output_mode, use_colors, cli.verbose, show_progress);

    match run(&cli.paths, &config, &ctx) {
        Ok(result) => {
            if result.has_errors() {
                ExitCode::from(2)
            } else if config.check_only && result.has_problems() {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            // Can embed a user-supplied --exclude pattern (issue #87).
            // Best-effort: the failure being reported may be an unwritable stderr, and eprintln!
            // would panic on it (exit 101).
            let _ = writeln!(
                io::stderr(),
                "Error: {}",
                escape_line_breaks(&e.to_string())
            );
            ExitCode::from(2)
        }
    }
}

fn handle_init() -> ExitCode {
    match generate_init_file(Path::new("")) {
        Ok(path) => {
            println!("Created {}", safe_path_display(&path));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(2)
        }
    }
}

fn handle_stdin(cli: &Cli, normalize: &fini::NormalizeConfig) -> ExitCode {
    let input = match read_gated(io::stdin().lock(), normalize.max_file_size) {
        Ok(Ok(input)) => input,
        Ok(Err(SkipReason::Empty)) => String::new(),
        Ok(Err(reason)) => {
            eprintln!("Error: stdin skipped: {}", reason.label());
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("Error reading stdin: {e}");
            return ExitCode::from(2);
        }
    };

    let result = normalize_content(&input, normalize);

    if let Err(e) = warn_suppressed_security_detections("stdin", &result.suppressed) {
        let _ = writeln!(io::stderr(), "Error: {e}");
        return ExitCode::from(2);
    }
    if result.ignores_only_fix_kinds && !cli.quiet {
        eprintln!("{FIX_KIND_IGNORE_HINT}");
    }

    if cli.check {
        if result.has_changes() || result.has_detection_problems() {
            if !cli.quiet {
                // Diagnostics go to stderr so stdout keeps its "normalized
                // content only" contract (issue #38). Best-effort: a closed
                // stderr must not mask the check failure exit code.
                let _ = print_check_report_to(
                    &mut io::stderr().lock(),
                    "stdin",
                    &input,
                    &result,
                    cli.diff,
                    // Uncolored on purpose: should_use_colors checks the
                    // stdout TTY, not stderr, where this report goes.
                    &Colors::new(false),
                    normalize.remove_zero_width,
                );
            }
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    let mut stdout = io::stdout().lock();
    if let Err(e) = write!(stdout, "{}", result.content).and_then(|()| stdout.flush()) {
        eprintln!("Error writing stdout: {e}");
        return ExitCode::from(2);
    }

    // Fix mode exits 0 on detections, so this report is their only trace. Stderr, not stdout,
    // which carries the normalized content only; best-effort like the check report. Not
    // unconditional: editor filters (`:%!fini --stdin`, Emacs shell-command-on-region) merge
    // stderr into the buffer they replace, so the report would be written into the user's file.
    if !cli.quiet && io::stderr().is_terminal() && result.has_detection_problems() {
        let detections: Vec<_> = result
            .problems
            .iter()
            .filter(|p| p.kind.is_detection_only())
            .cloned()
            .collect();
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "Detected: stdin");
        let _ = print_problems_to(&mut stderr, &detections);
    }

    ExitCode::SUCCESS
}

fn load_configuration(
    explicit_path: &Option<PathBuf>,
    quiet: bool,
) -> Result<Option<FiniToml>, String> {
    let p = match explicit_path {
        Some(explicit) => explicit.clone(),
        None => {
            let Some(discovery) = std::env::current_dir().ok().map(|d| find_config_file(&d)) else {
                return Ok(None);
            };
            // Only discovered paths are skipped, not --config, which the user chose. Warned even
            // under --quiet, like the config warnings in main().
            for skipped in &discovery.skipped {
                eprintln!(
                    "Warning: ignoring {}: not a regular file (a symlink?); pass it with --config to use it",
                    safe_path_display(skipped)
                );
            }
            let Some(found) = discovery.found else {
                return Ok(None);
            };
            found
        }
    };

    match load_config(&p) {
        Ok(config) => {
            if !quiet {
                eprintln!("Using config: {}", safe_path_display(&p));
            }
            Ok(Some(config))
        }
        Err(e) => Err(format!("{}: {e}", safe_path_display(&p))),
    }
}

fn check_editorconfig_warnings() {
    if let Some(editorconfig_path) = std::env::current_dir()
        .ok()
        .and_then(|d| find_editorconfig(&d))
    {
        if let Ok(settings) = parse_editorconfig(&editorconfig_path) {
            for warning in check_editorconfig_conflicts(&settings) {
                // The warning quotes a value from `.editorconfig`, which the
                // scanned repository controls.
                eprintln!("Warning: {}", escape_line_breaks(&warning));
            }
        }
    }
}

fn build_cli_options(cli: &Cli) -> CliNormalizeOptions {
    // then_some(true), not Some(flag): an absent clap flag is false, and Some(false) would
    // override the TOML value.
    CliNormalizeOptions {
        max_blank_lines: cli.max_blank_lines,
        keep_zero_width: cli.keep_zero_width.then_some(true),
        keep_leading_blanks: cli.keep_leading_blanks.then_some(true),
        fix_code_blocks: cli.fix_code_blocks.then_some(true),
        no_detect_todos: cli.no_detect_todos.then_some(true),
        no_detect_fixmes: cli.no_detect_fixmes.then_some(true),
        no_detect_debug: cli.no_detect_debug.then_some(true),
        strict_debug: cli.strict_debug.then_some(true),
        no_detect_secrets: cli.no_detect_secrets.then_some(true),
        no_detect_bidi: cli.no_detect_bidi.then_some(true),
        max_line_length: cli.max_line_length,
        max_file_size: cli.max_file_size,
    }
}
