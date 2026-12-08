use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use fini::{CliNormalizeOptions, Config, Exit, OutputContext, OutputMode, StdinOptions};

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

    let toml_config =
        match fini::load_configuration(cli.config.as_deref(), cwd.as_deref(), cli.quiet) {
            Ok(config) => config,
            Err(e) => {
                fini::eprint_line(format_args!(
                    "Error: {}",
                    fini::escape_multiline_message(&e.to_string())
                ));
                return Exit::Error.into();
            }
        };

    let cli_options = build_cli_options(&cli);

    let normalize =
        fini::merge_normalize_config(&cli_options, toml_config.as_ref().map(|c| &c.normalize));

    // Must stay above the --stdin return: stdin mode loads the same config.
    fini::warn_config_downgrades(&normalize, &cli_options);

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

    let exclude_patterns = fini::merge_exclude_patterns(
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

    let use_colors = fini::should_use_colors(cli.color, cli.no_color);
    let show_progress = !cli.quiet && !cli.no_progress && std::io::stdout().is_terminal();

    let ctx = OutputContext::new(output_mode, use_colors, cli.verbose, show_progress);

    match fini::run(&cli.paths, &config, &ctx) {
        Ok(result) => result.exit(config.check_only).into(),
        Err(e) => {
            // Can embed a user-supplied --exclude pattern (issue #87).
            // Best-effort: the failure being reported may be an unwritable stderr, and eprintln!
            // would panic on it (exit 101).
            let _ = writeln!(
                io::stderr(),
                "Error: {}",
                fini::escape_line_breaks(&e.to_string())
            );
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
