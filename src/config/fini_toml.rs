use serde::Deserialize;

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiniToml {
    #[serde(default)]
    pub normalize: NormalizeSection,

    #[serde(default)]
    pub exclude: Option<Vec<String>>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizeSection {
    pub max_blank_lines: Option<usize>,

    pub remove_zero_width: Option<bool>,

    pub remove_leading_blanks: Option<bool>,

    pub fix_code_blocks: Option<bool>,

    pub detect_todos: Option<bool>,

    pub detect_fixmes: Option<bool>,

    pub detect_debug: Option<bool>,

    pub strict_debug: Option<bool>,

    pub detect_secrets: Option<bool>,

    pub detect_bidi: Option<bool>,

    pub max_line_length: Option<usize>,

    pub max_file_size: Option<u64>,
}
