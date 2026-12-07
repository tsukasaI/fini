use std::ffi::OsStr;
use std::io;

const RESET: &str = "\x1b[0m";

#[derive(Clone, Copy)]
pub struct Colors {
    pub error: &'static str,
    pub warning: &'static str,
    pub success: &'static str,
    pub info: &'static str,
    enabled: bool,
}

impl Colors {
    pub fn new(enabled: bool) -> Self {
        if enabled {
            Self {
                error: "\x1b[31m",
                warning: "\x1b[33m",
                success: "\x1b[32m",
                info: "\x1b[36m",
                enabled: true,
            }
        } else {
            Self {
                error: "",
                warning: "",
                success: "",
                info: "",
                enabled: false,
            }
        }
    }

    pub fn reset(&self) -> &'static str {
        if self.enabled {
            RESET
        } else {
            ""
        }
    }
}

#[derive(Clone, Copy)]
enum ColorChoice {
    Always,
    Never,
    Auto,
}

#[must_use]
fn color_decision(choice: ColorChoice, no_color_env: Option<&OsStr>, is_tty: bool) -> bool {
    match choice {
        ColorChoice::Never => false,
        ColorChoice::Always => true,
        ColorChoice::Auto => no_color_env.is_none_or(|v| v.is_empty()) && is_tty,
    }
}

pub fn should_use_colors(force_color: bool, no_color: bool) -> bool {
    use std::io::IsTerminal;

    let choice = if no_color {
        ColorChoice::Never
    } else if force_color {
        ColorChoice::Always
    } else {
        ColorChoice::Auto
    };
    // var_os (not var) so a non-UTF-8 but still non-empty NO_COLOR value
    // still counts as "set".
    color_decision(
        choice,
        std::env::var_os("NO_COLOR").as_deref(),
        io::stdout().is_terminal(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_issue_102() {
        assert!(
            color_decision(ColorChoice::Auto, None, true),
            "unset NO_COLOR must not disable color"
        );
        assert!(
            color_decision(ColorChoice::Auto, Some(OsStr::new("")), true),
            "NO_COLOR set but empty must not disable color, per the no-color.org spec"
        );
        assert!(
            !color_decision(ColorChoice::Auto, Some(OsStr::new("1")), true),
            "NO_COLOR=1 must disable color in auto mode"
        );
        assert!(
            !color_decision(ColorChoice::Auto, Some(OsStr::new("0")), true),
            "any non-empty NO_COLOR, including 0, must disable color in auto mode"
        );

        assert!(
            color_decision(ColorChoice::Always, Some(OsStr::new("1")), false),
            "--color=always must override NO_COLOR and a non-tty stream"
        );
    }
}
