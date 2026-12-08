use std::io::{self, IsTerminal, Write};

use crate::colors::Colors;
use crate::exit::Exit;
use crate::normalize::{FIX_KIND_IGNORE_HINT, NormalizeConfig, normalize_content};
use crate::output::{
    eprint_line, print_check_report_to, print_problems_to, warn_suppressed_security_detections,
};
use crate::read_gate::{SkipReason, read_gated};

#[derive(Debug, Default, Clone, Copy)]
pub struct StdinOptions {
    pub check: bool,
    pub quiet: bool,
    pub diff: bool,
}

pub fn run_stdin(options: StdinOptions, normalize: &NormalizeConfig) -> Exit {
    let input = match read_gated(io::stdin().lock(), normalize.max_file_size) {
        Ok(Ok(input)) => input,
        Ok(Err(SkipReason::Empty)) => String::new(),
        Ok(Err(reason)) => {
            eprint_line(format_args!("Error: stdin skipped: {reason}"));
            return Exit::Error;
        }
        Err(e) => {
            eprint_line(format_args!("Error reading stdin: {e}"));
            return Exit::Error;
        }
    };

    let result = normalize_content(&input, normalize);

    if let Err(e) = warn_suppressed_security_detections("stdin", &result.suppressed) {
        let _ = writeln!(io::stderr(), "Error: {e}");
        return Exit::Error;
    }
    if result.ignores_only_fix_kinds && !options.quiet {
        eprint_line(format_args!("{FIX_KIND_IGNORE_HINT}"));
    }

    if options.check {
        if result.has_changes() || result.has_detection_problems() {
            if !options.quiet {
                // Diagnostics go to stderr so stdout keeps its "normalized
                // content only" contract (issue #38). Best-effort: a closed
                // stderr must not mask the check failure exit code.
                let _ = print_check_report_to(
                    &mut io::stderr().lock(),
                    "stdin",
                    &input,
                    &result,
                    options.diff,
                    // Uncolored on purpose: should_use_colors checks the
                    // stdout TTY, not stderr, where this report goes.
                    &Colors::new(false),
                    normalize.remove_zero_width,
                );
            }
            return Exit::Problems;
        }
        return Exit::Success;
    }

    let mut stdout = io::stdout().lock();
    if let Err(e) = write!(stdout, "{}", result.content).and_then(|()| stdout.flush()) {
        eprint_line(format_args!("Error writing stdout: {e}"));
        return Exit::Error;
    }

    // Fix mode exits 0 on detections, so this report is their only trace. Stderr, not stdout,
    // which carries the normalized content only; best-effort like the check report. Not
    // unconditional: editor filters (`:%!fini --stdin`, Emacs shell-command-on-region) merge
    // stderr into the buffer they replace, so the report would be written into the user's file.
    if !options.quiet && io::stderr().is_terminal() && result.has_detection_problems() {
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

    Exit::Success
}
