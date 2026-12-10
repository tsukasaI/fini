use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use fini::{Action, Config, Exit, NormalizeSection, OutputContext, OutputMode, StdinOptions};

mod sigpipe;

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
    sigpipe::reset_sigpipe_to_default();

    let cli = Cli::parse();

    if cli.init {
        return handle_init();
    }

    // Not an error exit: an unreadable cwd only turns off cwd-relative discovery (fini.toml,
    // .editorconfig); explicit paths and --config still work, so failing here would break
    // `fini --config x file` run from a deleted directory.
    let cwd = std::env::current_dir().ok();

    let toml = match fini::load_configuration(cli.config.as_deref(), cwd.as_deref(), cli.quiet) {
        Ok(toml) => toml,
        Err(e) => {
            fini::eprint_line(format_args!(
                "Error: {}",
                fini::escape_multiline_message(&e.to_string())
            ));
            return Exit::Error.into();
        }
    };

    let overrides = cli_overrides(&cli);

    let normalize = fini::merge_normalize_config(&overrides, &toml.normalize);

    // Must stay above the --stdin return: stdin mode loads the same config.
    fini::warn_config_downgrades(&normalize, &overrides);

    if cli.stdin {
        return fini::run_stdin(
            StdinOptions {
                check: cli.check,
                quiet: cli.quiet,
                diff: cli.diff,
            },
            &normalize,
        )
        .into();
    }

    if !cli.quiet {
        fini::check_editorconfig_warnings(cwd.as_deref());
    }

    let output_mode = if cli.quiet {
        OutputMode::Quiet
    } else if cli.diff {
        OutputMode::Diff
    } else {
        OutputMode::Normal
    };

    let exclude_patterns = fini::merge_exclude_patterns(&cli.exclude, toml.exclude.as_deref());

    // Not derived from output_mode: --diff --quiet resolves to Quiet and must still not write
    // (issue #89).
    let action = if cli.check {
        Action::Check
    } else if cli.diff {
        Action::Preview
    } else {
        Action::Fix
    };

    let config = Config {
        action,
        normalize,
        exclude_patterns,
        include_hidden: cli.hidden,
    };

    let use_colors = fini::should_use_colors(cli.color, cli.no_color);
    let show_progress = !cli.quiet && !cli.no_progress && std::io::stdout().is_terminal();

    let ctx = OutputContext::new(output_mode, use_colors, cli.verbose, show_progress);

    match fini::run(&cli.paths, &config, &ctx) {
        Ok(result) => result.exit(config.action).into(),
        Err(e) => {
            // The error can embed a user-supplied --exclude pattern.
            fini::eprint_line(format_args!(
                "Error: {}",
                fini::escape_line_breaks(&e.to_string())
            ));
            Exit::Error.into()
        }
    }
}

fn handle_init() -> ExitCode {
    match fini::generate_init_file(Path::new("")) {
        Ok(path) => {
            match fini::print_line(format_args!("Created {}", fini::safe_path_display(&path))) {
                Ok(()) => Exit::Success.into(),
                Err(e) => {
                    fini::eprint_line(format_args!("Error: failed to write to stdout: {e}"));
                    Exit::Error.into()
                }
            }
        }
        Err(e) => {
            fini::eprint_line(format_args!("Error: {e}"));
            Exit::Error.into()
        }
    }
}

fn cli_overrides(cli: &Cli) -> NormalizeSection {
    // then_some, not Some(flag): an absent clap flag is false, and Some(!flag) would override
    // the TOML value.
    NormalizeSection {
        max_blank_lines: cli.max_blank_lines,
        remove_zero_width: cli.keep_zero_width.then_some(false),
        remove_leading_blanks: cli.keep_leading_blanks.then_some(false),
        fix_code_blocks: cli.fix_code_blocks.then_some(true),
        detect_todos: cli.no_detect_todos.then_some(false),
        detect_fixmes: cli.no_detect_fixmes.then_some(false),
        detect_debug: cli.no_detect_debug.then_some(false),
        strict_debug: cli.strict_debug.then_some(true),
        detect_secrets: cli.no_detect_secrets.then_some(false),
        detect_bidi: cli.no_detect_bidi.then_some(false),
        max_line_length: cli.max_line_length,
        max_file_size: cli.max_file_size,
    }
}
