use indicatif::{ProgressBar, ProgressStyle};

const PROGRESS_THRESHOLD: u64 = 10;

pub(crate) fn bar(total: u64, show: bool) -> ProgressBar {
    if !show || total < PROGRESS_THRESHOLD {
        return ProgressBar::hidden();
    }

    let bar = ProgressBar::new(total);
    #[expect(
        clippy::expect_used,
        reason = "the template is a compile-time constant"
    )]
    let style = ProgressStyle::default_bar()
        .template("{spinner:.green} [{bar:40.cyan/blue}] {pos}/{len} {msg}")
        .expect("progress template is a valid constant")
        .progress_chars("=>-");
    bar.set_style(style);
    bar
}
