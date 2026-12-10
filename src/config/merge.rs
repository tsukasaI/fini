use crate::NormalizeConfig;

use super::fini_toml::NormalizeSection;

#[must_use]
pub fn merge_normalize_config(cli: &NormalizeSection, toml: &NormalizeSection) -> NormalizeConfig {
    let defaults = NormalizeConfig::default();

    NormalizeConfig {
        max_blank_lines: cli
            .max_blank_lines
            .or(toml.max_blank_lines)
            .or(defaults.max_blank_lines),
        remove_zero_width: cli
            .remove_zero_width
            .or(toml.remove_zero_width)
            .unwrap_or(defaults.remove_zero_width),
        remove_leading_blanks: cli
            .remove_leading_blanks
            .or(toml.remove_leading_blanks)
            .unwrap_or(defaults.remove_leading_blanks),
        fix_code_blocks: cli
            .fix_code_blocks
            .or(toml.fix_code_blocks)
            .unwrap_or(defaults.fix_code_blocks),
        detect_todos: cli
            .detect_todos
            .or(toml.detect_todos)
            .unwrap_or(defaults.detect_todos),
        detect_fixmes: cli
            .detect_fixmes
            .or(toml.detect_fixmes)
            .unwrap_or(defaults.detect_fixmes),
        detect_debug: cli
            .detect_debug
            .or(toml.detect_debug)
            .unwrap_or(defaults.detect_debug),
        strict_debug: cli
            .strict_debug
            .or(toml.strict_debug)
            .unwrap_or(defaults.strict_debug),
        detect_secrets: cli
            .detect_secrets
            .or(toml.detect_secrets)
            .unwrap_or(defaults.detect_secrets),
        detect_bidi: cli
            .detect_bidi
            .or(toml.detect_bidi)
            .unwrap_or(defaults.detect_bidi),
        max_line_length: cli
            .max_line_length
            .or(toml.max_line_length)
            .or(defaults.max_line_length),
        max_file_size: cli
            .max_file_size
            .or(toml.max_file_size)
            .unwrap_or(defaults.max_file_size),
    }
}

/// Not a field-by-field merge: a non-empty CLI --exclude list wins outright; there is no
/// per-pattern precedence.
#[must_use]
pub fn merge_exclude_patterns(
    cli_exclude: &[String],
    toml_exclude: Option<&[String]>,
) -> Vec<String> {
    if !cli_exclude.is_empty() {
        cli_exclude.to_vec()
    } else {
        toml_exclude.map(<[String]>::to_vec).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merge_defaults_only() {
        let cli = NormalizeSection::default();
        let config = merge_normalize_config(&cli, &NormalizeSection::default());

        assert_eq!(
            config.max_blank_lines, None,
            "max_blank_lines must be unlimited by default"
        );
        assert!(
            config.remove_zero_width,
            "zero-width removal must be on by default"
        );
        assert!(
            config.remove_leading_blanks,
            "leading-blank removal must be on by default"
        );
        assert!(
            !config.fix_code_blocks,
            "code block remnant removal must be off by default"
        );
    }

    #[test]
    fn test_merge_toml_overrides_defaults() {
        let cli = NormalizeSection::default();
        let toml = NormalizeSection {
            max_blank_lines: Some(2),
            remove_zero_width: Some(false),
            remove_leading_blanks: None,
            fix_code_blocks: Some(true),
            ..Default::default()
        };

        let config = merge_normalize_config(&cli, &toml);

        assert_eq!(
            config.max_blank_lines,
            Some(2),
            "toml max_blank_lines must override the default"
        );
        assert!(
            !config.remove_zero_width,
            "toml remove_zero_width = false must override the default"
        );
        assert!(
            config.remove_leading_blanks,
            "an unset toml key must keep the default"
        );
        assert!(
            config.fix_code_blocks,
            "toml fix_code_blocks = true must override the default"
        );
    }

    #[test]
    fn test_merge_cli_overrides_toml() {
        let cli = NormalizeSection {
            max_blank_lines: Some(5),
            remove_zero_width: Some(false),
            remove_leading_blanks: None,
            fix_code_blocks: Some(false),
            ..Default::default()
        };
        let toml = NormalizeSection {
            max_blank_lines: Some(2),
            remove_zero_width: Some(true),
            remove_leading_blanks: Some(false),
            fix_code_blocks: Some(true),
            ..Default::default()
        };

        let config = merge_normalize_config(&cli, &toml);

        assert_eq!(
            config.max_blank_lines,
            Some(5),
            "CLI max_blank_lines must win over toml"
        );
        assert!(
            !config.remove_zero_width,
            "CLI remove_zero_width = false must win over toml"
        );
        assert!(
            !config.remove_leading_blanks,
            "an unset CLI option must fall through to toml"
        );
        assert!(
            !config.fix_code_blocks,
            "CLI fix_code_blocks = false must win over toml"
        );
    }

    #[test]
    fn test_merge_detect_bidi() {
        let no_cli = NormalizeSection::default();
        assert!(
            merge_normalize_config(&no_cli, &NormalizeSection::default()).detect_bidi,
            "bidi detection must be on by default"
        );

        let toml_off = NormalizeSection {
            detect_bidi: Some(false),
            ..Default::default()
        };
        assert!(
            !merge_normalize_config(&no_cli, &toml_off).detect_bidi,
            "toml detect_bidi = false must disable detection"
        );

        let cli_off = NormalizeSection {
            detect_bidi: Some(false),
            ..Default::default()
        };
        let toml_on = NormalizeSection {
            detect_bidi: Some(true),
            ..Default::default()
        };
        assert!(
            !merge_normalize_config(&cli_off, &toml_on).detect_bidi,
            "CLI wins over fini.toml"
        );
    }

    #[test]
    fn test_merge_phase3_defaults() {
        let cli = NormalizeSection::default();
        let config = merge_normalize_config(&cli, &NormalizeSection::default());

        assert!(config.detect_todos, "detect_todos must default to on");
        assert!(config.detect_fixmes, "detect_fixmes must default to on");
        assert!(config.detect_debug, "debug detection must be on by default");
        assert!(
            !config.strict_debug,
            "strict debug detection must be off by default"
        );
        assert!(
            config.detect_secrets,
            "secret detection must be on by default"
        );
        assert_eq!(
            config.max_line_length, None,
            "line length must be unlimited by default"
        );
        assert_eq!(
            config.max_file_size,
            crate::normalize::DEFAULT_MAX_FILE_SIZE,
            "max_file_size must default to DEFAULT_MAX_FILE_SIZE"
        );
    }

    #[test]
    fn test_merge_phase3_toml_overrides() {
        let cli = NormalizeSection::default();
        let toml = NormalizeSection {
            detect_todos: Some(false),
            detect_debug: Some(false),
            strict_debug: Some(true),
            detect_secrets: Some(false),
            max_line_length: Some(120),
            max_file_size: Some(1024),
            ..Default::default()
        };

        let config = merge_normalize_config(&cli, &toml);

        assert!(
            !config.detect_todos,
            "toml detect_todos = false must override the default"
        );
        assert!(
            config.detect_fixmes,
            "an unset toml key must keep the default"
        );
        assert!(
            !config.detect_debug,
            "toml detect_debug = false must override the default"
        );
        assert!(
            config.strict_debug,
            "toml strict_debug = true must override the default"
        );
        assert!(
            !config.detect_secrets,
            "toml detect_secrets = false must override the default"
        );
        assert_eq!(
            config.max_line_length,
            Some(120),
            "toml max_line_length must override the default"
        );
        assert_eq!(
            config.max_file_size, 1024,
            "toml max_file_size must override the default"
        );
    }

    #[test]
    fn test_merge_phase3_cli_overrides_toml() {
        let cli = NormalizeSection {
            detect_todos: Some(false),
            detect_debug: Some(true),
            strict_debug: Some(true),
            max_line_length: Some(80),
            max_file_size: Some(512),
            ..Default::default()
        };
        let toml = NormalizeSection {
            detect_todos: Some(true),
            detect_debug: Some(false),
            strict_debug: Some(false),
            max_line_length: Some(120),
            max_file_size: Some(1024),
            ..Default::default()
        };

        let config = merge_normalize_config(&cli, &toml);

        assert!(
            !config.detect_todos,
            "CLI detect_todos = false must win over toml"
        );
        assert!(
            config.detect_debug,
            "CLI detect_debug = true must win over toml detect_debug = false"
        );
        assert!(config.strict_debug, "CLI strict_debug must win over toml");
        assert_eq!(
            config.max_line_length,
            Some(80),
            "CLI max_line_length must win over toml"
        );
        assert_eq!(
            config.max_file_size, 512,
            "CLI max_file_size must win over toml"
        );
    }

    #[test]
    fn test_merge_cli_only() {
        let cli = NormalizeSection {
            max_blank_lines: Some(1),
            remove_zero_width: Some(true),
            remove_leading_blanks: Some(true),
            fix_code_blocks: Some(true),
            ..Default::default()
        };

        let config = merge_normalize_config(&cli, &NormalizeSection::default());

        assert_eq!(
            config.max_blank_lines,
            Some(1),
            "CLI max_blank_lines must apply without a toml"
        );
        assert!(
            config.remove_zero_width,
            "CLI remove_zero_width = true must keep removal on"
        );
        assert!(
            config.remove_leading_blanks,
            "CLI remove_leading_blanks = true must keep removal on"
        );
        assert!(
            config.fix_code_blocks,
            "CLI fix_code_blocks = true must apply without a toml"
        );
    }

    #[test]
    fn test_merge_exclude_defaults_only() {
        let result = merge_exclude_patterns(&[], None);
        assert_eq!(
            result,
            Vec::<String>::new(),
            "no CLI or toml patterns must yield no excludes"
        );
    }

    #[test]
    fn test_merge_exclude_toml_overrides_defaults() {
        let toml = vec!["*.log".to_string(), "dist/".to_string()];
        let result = merge_exclude_patterns(&[], Some(&toml));
        assert_eq!(
            result, toml,
            "toml patterns must be used when the CLI gives none"
        );
    }

    #[test]
    fn test_merge_exclude_cli_overrides_toml() {
        let cli = vec!["*.tmp".to_string()];
        let toml = vec!["*.log".to_string(), "dist/".to_string()];
        let result = merge_exclude_patterns(&cli, Some(&toml));
        assert_eq!(
            result, cli,
            "CLI patterns must replace toml patterns, not extend them"
        );
    }

    #[test]
    fn test_merge_exclude_cli_only() {
        let cli = vec!["*.tmp".to_string()];
        let result = merge_exclude_patterns(&cli, None);
        assert_eq!(
            result, cli,
            "CLI patterns must be used when there is no toml"
        );
    }
}
