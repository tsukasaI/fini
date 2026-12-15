use crate::atomic_write::write_atomic;
use crate::normalize::{
    FIX_KIND_IGNORE_HINT, NormalizeConfig, NormalizeResult, Problem, ProblemKind, normalize_content,
};
use crate::output;
use crate::output::OutputContext;
use crate::output::OutputMode;
use crate::progress;
use crate::read_gate::SkipReason;
use crate::read_gate::read_gated;
use crate::run_result::{Action, RunResult};
use crate::walker;

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// Chunked, not all at once: a changed file's original and normalized content are held until
// applied. Not bounded by file count alone: 256 files of max_file_size each would hold gigabytes,
// so a chunk is also split into batches of at most MAX_BATCH_BYTES of input. Not 32 MiB: on 48
// files of 10 MiB that lowered the peak by 15% at most and took up to 27% longer.
const CHUNK_SIZE: usize = 256;
const MAX_BATCH_BYTES: u64 = 64 * 1024 * 1024;

pub struct Config {
    pub action: Action,
    pub normalize: NormalizeConfig,
    pub exclude_patterns: Vec<String>,
    pub include_hidden: bool,
}

enum FileOutcome {
    Skipped {
        reason: SkipReason,
    },
    Clean {
        suppressed: Vec<Problem>,
        ignores_only_fix_kinds: bool,
    },
    NeedsReport {
        original: String,
        result: NormalizeResult,
        modified: Option<SystemTime>,
        len: u64,
    },
    Error(io::Error),
}

#[derive(Default)]
struct FixKindHintSource {
    first: Option<PathBuf>,
    count: usize,
}

impl FixKindHintSource {
    fn note(&mut self, path: &Path) {
        if self.first.is_none() {
            self.first = Some(path.to_path_buf());
        }
        self.count = self.count.saturating_add(1);
    }

    fn message(&self) -> Option<String> {
        let first = self.first.as_ref()?;
        let more = match self.count - 1 {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        Some(format!(
            "{FIX_KIND_IGNORE_HINT} (in {}{more})",
            output::safe_path_display(first)
        ))
    }
}

pub fn run(paths: &[String], config: &Config, ctx: &OutputContext) -> io::Result<RunResult> {
    use rayon::prelude::*;

    let mut result = RunResult::default();

    let walked = walker::walk_paths(
        paths,
        &config.exclude_patterns,
        config.include_hidden.into(),
    )?;
    result.excluded_arguments = walked.excluded_arguments.len();
    if ctx.verbose {
        for argument in &walked.excluded_arguments {
            output::print_skipped(argument, "excluded", ctx).map_err(stdout_write_error)?;
        }
    }

    let mut file_paths = vec![];
    for entry in walked.entries {
        match entry {
            Ok(path) => file_paths.push(path),
            Err(e) => {
                output::eprint_line(format_args!(
                    "Error walking path: {}",
                    output::escape_line_breaks(&e.to_string())
                ));
                result.errors += 1;
            }
        }
    }

    // Not gated on --quiet: a scan that silently checked nothing is a security-relevant surprise
    // (issue #92). Not `file_paths.is_empty()`: the walk also lists symlinks (reported as
    // skipped), so a target of only symlinks was not inspected either.
    let nothing_to_inspect = file_paths
        .iter()
        .all(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()));
    if nothing_to_inspect && result.errors == 0 {
        output::eprint_line(format_args!(
            "Warning: no files matched to scan (empty target, or every file was filtered by .gitignore/hidden-file rules or --exclude/config exclude patterns)"
        ));
    }

    let mut fix_kind_hint = FixKindHintSource::default();
    let bar = progress::bar(file_paths.len() as u64, ctx.show_progress);

    for chunk in file_paths.chunks(CHUNK_SIZE) {
        let sizes: Vec<u64> = chunk
            .par_iter()
            .map(|path| readable_size(path, config.normalize.max_file_size))
            .collect();

        for batch in split_by_size(chunk, &sizes, MAX_BATCH_BYTES) {
            let outcomes: Vec<(&Path, FileOutcome)> = batch
                .par_iter()
                .map(|path| {
                    let outcome = process_file(path, &config.normalize);
                    bar.inc(1);
                    (path.as_path(), outcome)
                })
                .collect();

            for (path, outcome) in &outcomes {
                apply_outcome(path, outcome, config, ctx, &mut result, &mut fix_kind_hint)?;
            }
        }
    }

    bar.finish_and_clear();

    // Advisory only, so --quiet silences it (unlike the secret-suppression
    // audit trail, which is security-relevant and always printed).
    if ctx.mode != OutputMode::Quiet
        && let Some(hint) = fix_kind_hint.message()
    {
        output::eprint_line(format_args!("{hint}"));
    }

    output::print_summary(&result, config.action, ctx).map_err(stdout_write_error)?;

    Ok(result)
}

fn readable_size(path: &Path, max_file_size: u64) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.len() <= max_file_size => meta.len(),
        _ => 0,
    }
}

fn split_by_size<'items, T>(
    items: &'items [T],
    sizes: &[u64],
    max_batch_bytes: u64,
) -> Vec<&'items [T]> {
    let mut batches = vec![];
    let mut start = 0;
    let mut batch_bytes: u64 = 0;
    for (end, size) in sizes.iter().enumerate() {
        let overflows = batch_bytes
            .checked_add(*size)
            .is_none_or(|total| total > max_batch_bytes);
        if end > start && overflows {
            batches.extend(items.get(start..end));
            start = end;
            batch_bytes = 0;
        }
        batch_bytes = batch_bytes.saturating_add(*size);
    }
    batches.extend(items.get(start..).filter(|rest| !rest.is_empty()));
    batches
}

fn apply_outcome(
    path: &Path,
    outcome: &FileOutcome,
    config: &Config,
    ctx: &OutputContext,
    result: &mut RunResult,
    fix_kind_hint: &mut FixKindHintSource,
) -> io::Result<()> {
    match outcome {
        FileOutcome::Skipped { reason } => {
            if reason.counts_as_skipped() {
                result.skipped += 1;
            }
            if ctx.verbose {
                output::print_skipped(path, reason.label(), ctx).map_err(stdout_write_error)?;
            }
        }
        FileOutcome::Clean {
            suppressed,
            ignores_only_fix_kinds,
        } => {
            record_suppressed(path, suppressed, result)?;
            if *ignores_only_fix_kinds {
                fix_kind_hint.note(path);
            }
            if ctx.verbose {
                output::print_checked(path, ctx).map_err(stdout_write_error)?;
            }
        }
        FileOutcome::NeedsReport {
            original,
            result: normalize_result,
            modified,
            len,
        } => {
            record_suppressed(path, &normalize_result.suppressed, result)?;
            if normalize_result.ignores_only_fix_kinds {
                fix_kind_hint.note(path);
            }
            let fullwidth_count = normalize_result
                .problems
                .iter()
                .filter(|p| matches!(p.kind, ProblemKind::FullWidthSpace))
                .count();
            result.fullwidth_spaces += fullwidth_count;

            if config.action == Action::Check {
                result.files_with_problems += 1;
                output::print_check_result(path, original, normalize_result, ctx)
                    .map_err(stdout_write_error)?;
                return Ok(());
            }
            if normalize_result.has_changes() {
                if config.action == Action::Fix
                    && let Err(e) = write_atomic(path, &normalize_result.content, *modified, *len)
                {
                    output::eprint_line(format_args!(
                        "Error writing {}: {e}",
                        output::safe_path_display(path)
                    ));
                    result.errors += 1;
                    return Ok(());
                }
                // Counted even when not written (Preview): print_summary then says "would be fixed".
                result.files_fixed += 1;
            }
            output::print_fix_result(path, original, normalize_result, ctx)
                .map_err(stdout_write_error)?;
        }
        FileOutcome::Error(e) => {
            output::eprint_line(format_args!(
                "Error processing {}: {e}",
                output::safe_path_display(path)
            ));
            result.errors += 1;
        }
    }
    Ok(())
}

fn stdout_write_error(e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("failed to write to stdout: {e}"))
}

fn process_file(path: &Path, normalize_config: &NormalizeConfig) -> FileOutcome {
    // Refuse symlinks outright: reading through one and writing back would
    // rewrite a target that may live outside the walked tree (issue #35)
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return FileOutcome::Skipped {
                reason: SkipReason::Symlink,
            };
        }
        Ok(_) => {}
        Err(e) => return FileOutcome::Error(e),
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) => return FileOutcome::Error(e),
    };
    let (modified, len) = match file.metadata() {
        // modified() is unsupported on some platforms; degrade to length-only
        // comparison there rather than failing every file
        Ok(meta) => (meta.modified().ok(), meta.len()),
        Err(e) => return FileOutcome::Error(e),
    };

    // Not redundant with read_gated's bound: this skips an oversize file without reading any of
    // it (issue #103).
    if len > normalize_config.max_file_size {
        return FileOutcome::Skipped {
            reason: SkipReason::TooLarge,
        };
    }

    let content = match read_gated(&mut file, normalize_config.max_file_size) {
        Ok(Ok(content)) => content,
        Ok(Err(reason)) => return FileOutcome::Skipped { reason },
        Err(e) => return FileOutcome::Error(e),
    };

    let normalize_result = normalize_content(&content, normalize_config);

    if !normalize_result.has_changes() && !normalize_result.has_detection_problems() {
        return FileOutcome::Clean {
            suppressed: normalize_result.suppressed,
            ignores_only_fix_kinds: normalize_result.ignores_only_fix_kinds,
        };
    }

    FileOutcome::NeedsReport {
        original: content,
        result: normalize_result,
        modified,
        len,
    }
}

fn record_suppressed(
    path: &Path,
    suppressed: &[Problem],
    result: &mut RunResult,
) -> io::Result<()> {
    result.suppressed += suppressed.len();
    result.suppressed_secrets +=
        output::warn_suppressed_security_detections(&output::safe_path_display(path), suppressed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_lengths(sizes: &[u64], limit: u64) -> Vec<Vec<usize>> {
        let items: Vec<usize> = (0..sizes.len()).collect();
        split_by_size(&items, sizes, limit)
            .into_iter()
            .map(<[usize]>::to_vec)
            .collect()
    }

    #[test]
    fn test_split_by_size_cuts_at_the_byte_limit() {
        assert_eq!(
            split_lengths(&[4, 4, 4, 4, 4], 10),
            vec![vec![0, 1], vec![2, 3], vec![4]],
            "a file that would push the batch past the limit must start the next batch"
        );
    }

    #[test]
    fn test_split_by_size_keeps_a_batch_exactly_at_the_limit() {
        assert_eq!(
            split_lengths(&[5, 5, 5], 10),
            vec![vec![0, 1], vec![2]],
            "a batch summing to exactly the limit is allowed"
        );
        assert_eq!(
            split_lengths(&[5, 6], 10),
            vec![vec![0], vec![1]],
            "one byte over the limit must split"
        );
    }

    #[test]
    fn test_split_by_size_isolates_an_oversized_file() {
        assert_eq!(
            split_lengths(&[1, 1, 100, 1, 1], 10),
            vec![vec![0, 1], vec![2], vec![3, 4]],
            "a file over the limit must form its own batch between the small ones"
        );
        assert_eq!(
            split_lengths(&[100, 100], 10),
            vec![vec![0], vec![1]],
            "consecutive oversized files must not share a batch"
        );
    }

    #[test]
    fn test_split_by_size_zero_sizes_never_split() {
        assert_eq!(
            split_lengths(&[0, 0, 0, 0], 10),
            vec![vec![0, 1, 2, 3]],
            "files counted as 0 bytes must stay in one batch"
        );
        assert_eq!(
            split_lengths(&[0, 0], 0),
            vec![vec![0, 1]],
            "zero-byte files fit even a zero limit"
        );
    }

    #[test]
    fn test_split_by_size_empty_input_yields_no_batches() {
        assert!(
            split_lengths(&[], 10).is_empty(),
            "no files must yield no batches, not one empty batch"
        );
    }

    #[test]
    fn test_split_by_size_saturates_near_u64_max() {
        assert_eq!(
            split_lengths(&[u64::MAX, u64::MAX, 1, u64::MAX - 1, 2], 10),
            vec![vec![0], vec![1], vec![2], vec![3], vec![4]],
            "sizes near u64::MAX must not wrap around into a shared batch"
        );
        assert_eq!(
            split_lengths(&[u64::MAX, 1], u64::MAX),
            vec![vec![0], vec![1]],
            "a saturated sum must not be treated as fitting"
        );
    }

    #[test]
    fn test_split_by_size_covers_every_item_once_in_order() {
        let sizes: Vec<u64> = (0..200).map(|i| (i * 37) % 23).collect();
        let flat: Vec<usize> = split_lengths(&sizes, 30).into_iter().flatten().collect();
        assert_eq!(
            flat,
            (0..sizes.len()).collect::<Vec<usize>>(),
            "batches must concatenate back to the input"
        );
    }

    #[test]
    fn test_fix_kind_hint_source_message() {
        let mut source = FixKindHintSource::default();
        assert_eq!(source.message(), None, "no noted file must yield no hint");

        source.note(Path::new("a.txt"));
        assert_eq!(
            source.message().unwrap(),
            format!("{FIX_KIND_IGNORE_HINT} (in a.txt)"),
            "one noted file must be named in the hint"
        );

        source.note(Path::new("b.txt"));
        source.note(Path::new("c.txt"));
        assert_eq!(
            source.message().unwrap(),
            format!("{FIX_KIND_IGNORE_HINT} (in a.txt and 2 more)"),
            "further files must collapse into an 'and N more' count"
        );
    }
}
