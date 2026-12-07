use indicatif::{ProgressBar, ProgressStyle};

const PROGRESS_THRESHOLD: u64 = 10;

#[derive(Clone, Copy)]
pub(crate) enum Progress {
    Shown,
    Hidden,
}

pub(crate) fn bar(total: u64, progress: Progress) -> ProgressBar {
    if matches!(progress, Progress::Hidden) || total < PROGRESS_THRESHOLD {
        return ProgressBar::hidden();
    }

    let bar = ProgressBar::new(total);
    bar.set_style(
        ProgressStyle::default_bar()
            .template("{spinner:.green} [{bar:40.cyan/blue}] {pos}/{len} {msg}")
            .expect("progress template is a valid constant")
            .progress_chars("=>-"),
    );
    bar
}
