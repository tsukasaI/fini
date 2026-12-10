use super::context::{OutputContext, OutputMode};
use crate::run_result::{Action, RunResult};
use std::io::{self, Write};

pub(crate) fn print_summary(
    result: &RunResult,
    action: Action,
    ctx: &OutputContext,
) -> io::Result<()> {
    if ctx.mode == OutputMode::Quiet {
        return Ok(());
    }

    let colored = |color: &str, text: String| format!("{color}{text}{}", ctx.colors.reset());
    let mut parts = vec![];

    if action == Action::Check {
        if result.files_with_problems > 0 {
            parts.push(colored(
                ctx.colors.error,
                format!("{} files with problems", result.files_with_problems),
            ));
        }
    } else {
        if result.files_fixed > 0 {
            let label = if action == Action::Fix {
                "files fixed"
            } else {
                "files would be fixed"
            };
            parts.push(colored(
                ctx.colors.success,
                format!("{} {}", result.files_fixed, label),
            ));
        }
        if result.fullwidth_spaces > 0 {
            parts.push(colored(
                ctx.colors.warning,
                format!("{} warnings", result.fullwidth_spaces),
            ));
        }
    }

    if result.errors > 0 {
        parts.push(colored(
            ctx.colors.error,
            format!("{} errors", result.errors),
        ));
    }
    if result.skipped > 0 {
        parts.push(colored(
            ctx.colors.info,
            format!("{} files skipped (see --verbose)", result.skipped),
        ));
    }
    if result.excluded_arguments > 0 {
        parts.push(colored(
            ctx.colors.info,
            format!(
                "{} arguments excluded (see --verbose)",
                result.excluded_arguments
            ),
        ));
    }
    if result.suppressed > 0 {
        let secrets = if result.suppressed_secrets > 0 {
            format!(" ({} secrets)", result.suppressed_secrets)
        } else {
            String::new()
        };
        parts.push(colored(
            ctx.colors.warning,
            format!(
                "{} problems suppressed by fini:ignore{}",
                result.suppressed, secrets
            ),
        ));
    }

    if !parts.is_empty() {
        let mut stdout = io::stdout().lock();
        writeln!(stdout)?;
        writeln!(stdout, "{}", parts.join(", "))?;
    }
    Ok(())
}
